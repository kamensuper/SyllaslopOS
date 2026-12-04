//! DOOM, ported to Syllaslop: a from-scratch Rust engine that plays the
//! original game data (Freedoom by default). It renders the BSP with
//! textured walls, floors, skies, lighting and sprites into a 320 x 200
//! palette-indexed buffer, runs the world at 35 tics a second, and leaves
//! scaling and input to the desktop window that hosts it.
//!
//! Nothing here allocates from a heap: every table lives in an `Arena`
//! the kernel carves from free RAM at boot.

mod actors;
pub mod fixed;
mod gfx;
mod hud;
mod info;
mod level;
mod play;
mod render;
mod specials;
mod wad;

use crate::arena::Arena;
/// Minimal key set understood by DOOM's menus and weapon hotkeys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Char(u8),
}
use fixed::{cosine, mul, sine, Fixed, UNIT};
use gfx::Gfx;
use level::Level;
use play::{Input, Player, Sim};
use render::{Renderer, Sprite, View};

pub use render::{HEIGHT, WIDTH};

const MAX_SPRITES: usize = 1024;
const MAX_CATCH_UP: u64 = 4;

const SKILLS: [&str; 5] = [
    "I'M TOO YOUNG TO DIE",
    "HEY, NOT TOO ROUGH",
    "HURT ME PLENTY",
    "ULTRA-VIOLENCE",
    "NIGHTMARE!",
];

/// What the player is holding down, sampled by the host every frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Controls {
    /// +1 forward, -1 back.
    pub forward: i32,
    /// +1 right, -1 left.
    pub strafe: i32,
    /// +1 turns left (counterclockwise), -1 right.
    pub turn: i32,
    pub run: bool,
    pub fire: bool,
    pub use_: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Screen {
    Title,
    Playing,
    Intermission,
    Finale,
}

pub struct Game {
    gfx: Gfx,
    level: Level,
    sim: Sim,
    renderer: Renderer,
    sprites: &'static mut [Sprite],
    screen: Screen,
    episode: u8,
    map: u8,
    skill: usize,
    paused: bool,
    automap: bool,
    zoom: Fixed,
    reveal: bool,
    face: hud::Face,
    last_tic: Option<u64>,
    level_tics: u32,
    weapon: Option<usize>,
    typed: [u8; 8],
    dirty: bool,
    announce: bool,
    error: Option<&'static str>,
    /// The stats shown at the intermission: kills, items, secrets, totals.
    tally: [i32; 6],
    tally_time: u32,
    next: Option<(u8, u8)>,
}

impl Game {
    /// Load the WAD's graphics and size every table. The data must stay
    /// mapped for the kernel's lifetime.
    pub fn new(data: &'static [u8], arena: &mut Arena) -> Result<Self, &'static str> {
        let wad = wad::Wad::parse(data).ok_or("the file is not a WAD")?;
        if wad.find(b"E1M1").is_none() {
            return Err("the WAD has no E1M1; use a DOOM 1 style IWAD");
        }
        let gfx = Gfx::load(wad, arena)?;
        let level = Level::new(arena)?;
        let sim = Sim::new(arena).ok_or("not enough memory for the world")?;
        let renderer = Renderer::new(arena).ok_or("not enough memory for the renderer")?;
        let sprites = arena
            .slice::<Sprite>(MAX_SPRITES)
            .ok_or("not enough memory for sprites")?;
        let mut game = Self {
            gfx,
            level,
            sim,
            renderer,
            sprites,
            screen: Screen::Title,
            episode: 1,
            map: 1,
            skill: 2,
            paused: false,
            automap: false,
            zoom: 3 * UNIT,
            reveal: false,
            face: hud::Face::new(),
            last_tic: None,
            level_tics: 0,
            weapon: None,
            typed: [0; 8],
            dirty: true,
            announce: false,
            error: None,
            tally: [0; 6],
            tally_time: 0,
            next: None,
        };
        game.draw();
        Ok(game)
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// The current map's name, such as `E1M1`.
    pub fn map_name(&self) -> [u8; 4] {
        [b'E', b'0' + self.episode, b'M', b'0' + self.map]
    }

    /// A map that just started, once, for the host to report.
    pub fn take_announcement(&mut self) -> Option<[u8; 4]> {
        core::mem::take(&mut self.announce).then(|| self.map_name())
    }

    /// The 320 x 200 frame, one palette index per pixel.
    pub fn pixels(&self) -> &[u8] {
        &self.renderer.pixels[..WIDTH * HEIGHT]
    }

    /// The 256 RGB triples to show the frame with, tinted red when hurt,
    /// gold on a pickup and green in a radiation suit.
    pub fn palette(&self) -> &'static [u8] {
        if self.screen != Screen::Playing {
            return self.gfx.palette(0);
        }
        let p = &self.sim.player;
        let index = if p.damage_count > 0 {
            1 + ((p.damage_count + 7) >> 3).min(7) as usize
        } else if p.bonus_count > 0 {
            9 + ((p.bonus_count + 7) >> 3).min(3) as usize
        } else if p.suit > 4 * 32 || p.suit & 8 != 0 {
            13
        } else {
            0
        };
        self.gfx.palette(index)
    }

    /// Run the tics due by `now_ms` and redraw. Returns whether the frame
    /// changed. An unfocused game stands still.
    pub fn advance(&mut self, now_ms: u64, controls: Controls, focused: bool) -> bool {
        let now = now_ms * 35 / 1000;
        let last = *self.last_tic.get_or_insert(now);
        let due = now.saturating_sub(last);
        if due > 0 {
            self.last_tic = Some(now);
        }
        let running = self.screen == Screen::Playing && !self.paused && focused;
        if running && due > 0 {
            for _ in 0..due.min(MAX_CATCH_UP) {
                self.tic(controls);
                if self.screen != Screen::Playing {
                    break;
                }
            }
            self.dirty = true;
        }
        if self.dirty {
            self.draw();
            self.dirty = false;
            return true;
        }
        false
    }

    fn tic(&mut self, controls: Controls) {
        let input = Input {
            forward: controls.forward.signum(),
            strafe: controls.strafe.signum(),
            turn: controls.turn.signum(),
            run: controls.run,
            fire: controls.fire,
            use_: controls.use_,
            weapon: self.weapon.take(),
        };
        let events = self.sim.tick(&mut self.level, &self.gfx, &input);
        self.level_tics += 1;
        let random = self.sim.tic.wrapping_mul(2_654_435_761);
        self.face.tick(&self.sim.player, random);
        if events.restart {
            let (episode, map) = (self.episode, self.map);
            self.start(episode, map, true);
        } else if let Some(secret) = events.exit {
            self.finish(secret);
        }
    }

    /// A key press. Movement comes from `Controls`; this handles the rest.
    pub fn key(&mut self, key: Key) {
        self.dirty = true;
        match self.screen {
            Screen::Title => match key {
                Key::Left => self.skill = (self.skill + SKILLS.len() - 1) % SKILLS.len(),
                Key::Right => self.skill = (self.skill + 1) % SKILLS.len(),
                Key::Up | Key::Down => {
                    let step = if key == Key::Up { 3 } else { 1 };
                    for _ in 0..4 {
                        self.episode = (self.episode - 1 + step) % 4 + 1;
                        if self.exists(self.episode, 1) {
                            break;
                        }
                    }
                }
                Key::Enter | Key::Char(b' ') => {
                    let episode = self.episode;
                    self.start(episode, 1, true);
                }
                _ => self.dirty = false,
            },
            Screen::Playing => match key {
                Key::Escape | Key::Char(b'p') => self.paused = !self.paused,
                Key::Tab => self.automap = !self.automap,
                Key::Char(b'=') | Key::Char(b'+') => self.zoom = (self.zoom * 2 / 3).max(UNIT / 4),
                Key::Char(b'-') => self.zoom = (self.zoom * 3 / 2).min(64 * UNIT),
                Key::Char(digit @ b'1'..=b'4') => self.weapon = Some(usize::from(digit - b'1')),
                Key::Char(byte) => self.cheat(byte),
                _ => self.dirty = false,
            },
            Screen::Intermission => {
                if matches!(key, Key::Enter | Key::Char(b' ') | Key::Escape) {
                    match self.next {
                        Some((episode, map)) => self.start(episode, map, false),
                        None => self.screen = Screen::Finale,
                    }
                } else {
                    self.dirty = false;
                }
            }
            Screen::Finale => {
                if matches!(key, Key::Enter | Key::Char(b' ') | Key::Escape) {
                    self.screen = Screen::Title;
                } else {
                    self.dirty = false;
                }
            }
        }
    }

    /// The classic codes: IDKFA arms the player, IDDT reveals the map.
    fn cheat(&mut self, byte: u8) {
        self.typed.copy_within(1.., 0);
        self.typed[7] = byte.to_ascii_lowercase();
        let ends = |code: &[u8]| self.typed.ends_with(code);
        if ends(b"idkfa") {
            let p = &mut self.sim.player;
            p.weapons = [true; 4];
            p.ammo = p.max_ammo;
            p.keys = [true; 6];
            p.armor = 200;
            p.armor_class = 2;
            p.say("Very happy ammo added");
        } else if ends(b"iddt") {
            self.reveal = !self.reveal;
            self.sim.player.say("Map revealed");
        } else if ends(b"idbeholdv") || ends(b"iddqd") {
            let p = &mut self.sim.player;
            p.health = 100;
            p.invulnerable = 30 * 35;
            p.say("Degreelessness mode");
        } else {
            self.dirty = false;
        }
    }

    fn exists(&self, episode: u8, map: u8) -> bool {
        self.gfx
            .wad()
            .find(&[b'E', b'0' + episode, b'M', b'0' + map])
            .is_some()
    }

    fn start(&mut self, episode: u8, map: u8, fresh: bool) {
        let name = [b'E', b'0' + episode, b'M', b'0' + map];
        let wad = *self.gfx.wad();
        if let Err(error) = self.level.load(&wad, &self.gfx, &name) {
            self.error = Some(error);
            self.screen = Screen::Title;
            return;
        }
        self.error = None;
        self.episode = episode;
        self.map = map;
        if fresh {
            self.sim.player = Player::new();
        } else {
            self.sim.player.next_map();
        }
        let bits = match self.skill {
            0 | 1 => 1,
            2 => 2,
            _ => 4,
        };
        self.sim.spawn(&mut self.level, bits);
        self.level_tics = 0;
        self.screen = Screen::Playing;
        self.paused = false;
        self.automap = false;
        self.face = hud::Face::new();
        self.announce = true;
        self.dirty = true;
    }

    fn finish(&mut self, secret: bool) {
        let p = &self.sim.player;
        self.tally = [
            p.kills,
            p.items,
            p.secrets,
            self.sim.totals[0],
            self.sim.totals[1],
            self.sim.totals[2],
        ];
        self.tally_time = self.level_tics / 35;
        let (episode, map) = (self.episode, self.map);
        let next = if secret && map != 9 {
            Some((episode, 9))
        } else if map == 9 {
            Some((episode, [4, 6, 7, 3][usize::from(episode - 1) % 4]))
        } else if map == 8 {
            None
        } else {
            Some((episode, map + 1))
        };
        self.next = next.filter(|&(e, m)| self.exists(e, m));
        self.screen = Screen::Intermission;
    }

    fn draw(&mut self) {
        match self.screen {
            Screen::Title => self.draw_title(),
            Screen::Playing => self.draw_play(),
            Screen::Intermission => self.draw_intermission(),
            Screen::Finale => self.draw_finale(),
        }
    }

    fn draw_title(&mut self) {
        let pixels = &mut *self.renderer.pixels;
        pixels.fill(0);
        if !hud::picture(pixels, &self.gfx, b"TITLEPIC", 0, 0) {
            hud::centred(pixels, &self.gfx, b"DOOM", 80);
        }
        hud::shade(pixels, &self.gfx, 0, 150, WIDTH as i32, 50, 20);
        let mut line = [0u8; 40];
        let mut n = 0;
        for &b in b"EPISODE " {
            line[n] = b;
            n += 1;
        }
        line[n] = b'0' + self.episode;
        n += 1;
        hud::centred(pixels, &self.gfx, &line[..n], 154);
        let mut skill = [0u8; 40];
        let mut n = 0;
        for &b in b"< ".iter().chain(SKILLS[self.skill].as_bytes()).chain(b" >") {
            skill[n] = b;
            n += 1;
        }
        hud::centred(pixels, &self.gfx, &skill[..n], 166);
        let hint: &[u8] = match self.error {
            Some(error) => error.as_bytes(),
            None => b"PRESS ENTER TO PLAY",
        };
        hud::centred(pixels, &self.gfx, hint, 184);
    }

    fn draw_play(&mut self) {
        let p = self.sim.player;
        let rows = hud::VIEW_ROWS;
        let pixels_len = WIDTH * HEIGHT;
        if self.automap {
            hud::automap(&mut self.renderer.pixels[..pixels_len], &self.level, &self.sim, self.zoom, rows, self.reveal);
            let name = self.map_name();
            hud::text(&mut self.renderer.pixels[..], &self.gfx, &name, 2, rows as i32 - 10);
        } else {
            let fixed_map = if p.invulnerable > 4 * 32 || p.invulnerable & 8 != 0 {
                Some(32)
            } else if p.goggles > 4 * 32 || p.goggles & 8 != 0 {
                Some(0)
            } else {
                None
            };
            let view = View {
                x: p.x,
                y: p.y,
                z: p.viewz,
                angle: p.angle,
                height: rows,
                extralight: p.extralight,
                fixed_map,
            };
            let count = self.sim.sprites(&self.level, self.sprites);
            self.renderer
                .render(&mut self.level, &mut self.gfx, &view, &self.sprites[..count]);
            if !p.dead {
                self.draw_weapon(&p);
            }
        }
        let pixels = &mut *self.renderer.pixels;
        hud::status_bar(pixels, &self.gfx, &p, &self.face);
        hud::message(pixels, &self.gfx, &p);
        if self.paused {
            if !hud::picture(pixels, &self.gfx, b"M_PAUSE", 126, 4) {
                hud::centred(pixels, &self.gfx, b"PAUSED", 20);
            }
        }
        if p.dead {
            hud::centred(pixels, &self.gfx, b"PRESS SPACE TO TRY AGAIN", 70);
        }
    }

    fn draw_weapon(&mut self, p: &Player) {
        let weapon = &info::WEAPONS[p.weapon];
        let ps = p.psprite;
        let (frame, mut sx, mut sy) = if ps.firing {
            (weapon.steps[ps.step.min(weapon.steps.len() - 1)].frame, 1, 32)
        } else {
            let phase = (self.sim.tic.wrapping_mul(128) & 8191) << 19;
            let bx = mul(p.bob, cosine(phase)) >> 16;
            let by = mul(p.bob, sine(phase & 0x7fff_ffff)) >> 16;
            (weapon.ready, 1 + bx, 32 + by)
        };
        sy += ps.lower >> 16;
        sx = sx.clamp(-64, 64);
        let sector = self.level.sectors()[usize::from(p.sector)];
        self.renderer
            .weapon(&self.gfx, weapon.sprite as u16, frame, sx, sy, sector.light, false);
        if let Some(flash) = ps.flash {
            self.renderer
                .weapon(&self.gfx, weapon.flash as u16, flash, sx, sy, sector.light, true);
        }
    }

    fn draw_intermission(&mut self) {
        let name = self.map_name();
        let pixels = &mut *self.renderer.pixels;
        pixels.fill(0);
        let mut back = *b"WIMAP0\0\0";
        back[5] = b'0' + (self.episode - 1).min(2);
        if !hud::picture(pixels, &self.gfx, &back, 0, 0) {
            hud::picture(pixels, &self.gfx, b"INTERPIC", 0, 0);
        }
        hud::shade(pixels, &self.gfx, 40, 30, 240, 140, 22);
        let mut title = [0u8; 16];
        title[..4].copy_from_slice(&name);
        title[4..13].copy_from_slice(b" FINISHED");
        hud::centred(pixels, &self.gfx, &title[..13], 40);
        let labels: [&[u8]; 3] = [b"KILLS   ", b"ITEMS   ", b"SECRETS "];
        for (row, label) in labels.iter().enumerate() {
            let mut line = [0u8; 32];
            let n = hud::percent_line(label, self.tally[row], self.tally[row + 3], &mut line);
            hud::centred(pixels, &self.gfx, &line[..n], 70 + row as i32 * 16);
        }
        let mut line = [0u8; 16];
        line[..8].copy_from_slice(b"TIME    ");
        let mut clock = [0u8; 8];
        let n = hud::clock(self.tally_time, &mut clock);
        line[8..8 + n].copy_from_slice(&clock[..n]);
        hud::centred(pixels, &self.gfx, &line[..8 + n], 118);
        let hint: &[u8] = match self.next {
            Some(_) => b"PRESS ENTER FOR THE NEXT MAP",
            None => b"PRESS ENTER",
        };
        hud::centred(pixels, &self.gfx, hint, 150);
    }

    fn draw_finale(&mut self) {
        let pixels = &mut *self.renderer.pixels;
        pixels.fill(0);
        let flat = self.gfx.flat(b"FLOOR4_8");
        if let Some(texels) = self.gfx.flat_pixels(flat) {
            for (i, pixel) in pixels.iter_mut().enumerate() {
                let (x, y) = (i % WIDTH, i / WIDTH);
                *pixel = texels[(y & 63) * 64 + (x & 63)];
            }
        }
        let lines: [&[u8]; 5] = [
            b"EPISODE COMPLETE",
            b"",
            b"THE GATEWAY HOLDS FOR NOW,",
            b"BUT SOMETHING STIRS BELOW.",
            b"PRESS ENTER",
        ];
        for (row, line) in lines.iter().enumerate() {
            hud::centred(pixels, &self.gfx, line, 60 + row as i32 * 14);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the real game data when `SYLLASLOP_WAD` names a WAD file:
    /// load, start E1M1, walk and fire for a few seconds, open a door and
    /// render every frame, so the engine's arithmetic runs under overflow
    /// checks on real maps.
    #[test]
    fn plays_the_real_wad_when_available() {
        let Ok(path) = std::env::var("SYLLASLOP_WAD") else {
            return;
        };
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let data: &'static [u8] = Vec::leak(bytes);
        let mut arena = Arena::leak(96 << 20);
        let mut game = Game::new(data, &mut arena).expect("load the WAD");
        assert_eq!(game.screen(), Screen::Title);
        game.key(Key::Enter);
        assert_eq!(game.screen(), Screen::Playing);
        assert_eq!(game.take_announcement(), Some(*b"E1M1"));
        let mut now = 0;
        let mut drawn = 0;
        for step in 0..1200u64 {
            now += 29;
            let controls = Controls {
                forward: if step % 300 < 200 { 1 } else { -1 },
                turn: if step % 90 < 20 { 1 } else { 0 },
                strafe: if step % 200 < 30 { 1 } else { 0 },
                run: step % 2 == 0,
                fire: step % 50 < 10,
                use_: step % 40 == 0,
            };
            if step == 600 {
                game.key(Key::Tab);
            }
            if step == 700 {
                game.key(Key::Tab);
                for &b in b"idkfa" {
                    game.key(Key::Char(b));
                }
                game.key(Key::Char(b'3'));
            }
            if game.advance(now, controls, true) {
                drawn += 1;
            }
            if game.screen() != Screen::Playing {
                game.key(Key::Enter);
            }
        }
        assert!(drawn > 900, "{drawn} frames");
        assert!(game.pixels().iter().any(|&p| p != 0));
        assert_eq!(game.palette().len() >= 768, true);
        // Every map in the WAD loads and renders from its start.
        for episode in 1..=4u8 {
            for map in 1..=9u8 {
                if !game.exists(episode, map) {
                    continue;
                }
                game.start(episode, map, true);
                assert_eq!(game.screen(), Screen::Playing, "E{episode}M{map}");
                for _ in 0..3 {
                    now += 100;
                    game.advance(now, Controls::default(), true);
                }
            }
        }
    }
}
