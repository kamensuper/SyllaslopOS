//! The world simulation, 35 tics a second: the player, map objects,
//! collision against lines and things, pickups, damage and sight. Monster
//! behaviour lives in `actors.rs` and line and sector specials in
//! `specials.rs`.

use super::fixed::{approx_distance, cosine, mul, point_to_angle, sine, Angle, Fixed, Rng, ANG45, ANG90, FINE, UNIT};
use super::gfx::{Gfx, NONE};
use super::info::{self, Class, Pickup, ThingType, BULLETS, CELLS, CHAINGUN, FIST, PISTOL, ROCKETS, SHELLS, SHOTGUN, THINGS, WEAPONS};
use super::level::{Level, BLOCKING, BLOCK_MONSTERS, BOTTOM, LEFT, MAX_LINES, RIGHT, TOP};
use super::render::Sprite;
use crate::arena::{Arena, Zeroable};

pub const MAX_MOBJS: usize = 2048;
pub const MAX_MOVERS: usize = 256;
pub const PLAYER_RADIUS: Fixed = 16 * UNIT;
pub const PLAYER_HEIGHT: Fixed = 56 * UNIT;
pub const VIEW_HEIGHT: Fixed = 41 * UNIT;
pub const MAX_STEP: Fixed = 24 * UNIT;
pub const MELEE_RANGE: Fixed = 64 * UNIT;
const GRAVITY: Fixed = UNIT;
const FRICTION: Fixed = 0xe800;
const MAX_MOVE: Fixed = 30 * UNIT;
const MAX_BOB: Fixed = 16 * UNIT;
/// One radian as a binary angle.
pub const RADIAN: i64 = 683_565_275;

pub const SOLID: u16 = 0x0001;
pub const SHOOTABLE: u16 = 0x0002;
pub const COUNT_KILL: u16 = 0x0004;
pub const COUNT_ITEM: u16 = 0x0008;
pub const AMBUSH: u16 = 0x0010;
pub const FLOAT: u16 = 0x0020;
pub const FUZZY: u16 = 0x0040;
pub const BRIGHT: u16 = 0x0080;
pub const SPECIAL: u16 = 0x0100;
pub const TELEPORT: u16 = 0x0200;
pub const DROPPED: u16 = 0x0400;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum State {
    Free,
    Idle,
    Chase,
    Attack,
    Pain,
    Dying,
    Dead,
    Missile,
    Exploding,
    Static,
}

#[derive(Clone, Copy)]
pub struct Mobj {
    pub state: State,
    pub kind: u16,
    pub flags: u16,
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub momx: Fixed,
    pub momy: Fixed,
    pub momz: Fixed,
    pub angle: Angle,
    pub radius: Fixed,
    pub height: Fixed,
    pub sprite: u16,
    pub frame: u8,
    pub step: u8,
    pub tics: i16,
    pub health: i32,
    pub monster: u8,
    pub reaction: i16,
    pub movedir: u8,
    pub movecount: i16,
    pub sector: u16,
    pub floorz: Fixed,
    pub ceilz: Fixed,
    pub damage: i32,
}

unsafe impl Zeroable for Mobj {}

#[derive(Clone, Copy)]
pub struct Mover {
    pub active: bool,
    pub sector: u16,
    pub ceiling: bool,
    pub door: bool,
    pub speed: Fixed,
    pub target: Fixed,
    pub back: Fixed,
    pub wait: i16,
    pub delay: i16,
    /// 0 moving to `target`, 1 waiting, 2 returning to `back`.
    pub phase: u8,
}

unsafe impl Zeroable for Mover {}

/// A switch texture to flip back when its timer runs out.
#[derive(Clone, Copy)]
pub struct Button {
    pub side: u16,
    pub part: u8,
    pub texture: u16,
    pub timer: i16,
}

unsafe impl Zeroable for Button {}

pub struct World {
    pub mobjs: [Mobj; MAX_MOBJS],
    pub movers: [Mover; MAX_MOVERS],
    pub buttons: [Button; 32],
    pub marks: [u32; MAX_LINES],
}

unsafe impl Zeroable for World {}

#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub forward: i32,
    pub strafe: i32,
    pub turn: i32,
    pub run: bool,
    pub fire: bool,
    pub use_: bool,
    pub weapon: Option<usize>,
}

#[derive(Clone, Copy, Default)]
pub struct Psprite {
    pub step: usize,
    pub tics: i32,
    pub firing: bool,
    pub flash: Option<u8>,
    pub lower: Fixed,
}

#[derive(Clone, Copy)]
pub struct Player {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub momx: Fixed,
    pub momy: Fixed,
    pub momz: Fixed,
    pub angle: Angle,
    pub viewz: Fixed,
    pub viewheight: Fixed,
    pub deltaview: Fixed,
    pub bob: Fixed,
    pub health: i32,
    pub armor: i32,
    pub armor_class: i32,
    pub ammo: [i32; 4],
    pub max_ammo: [i32; 4],
    pub weapons: [bool; 4],
    pub weapon: usize,
    pub pending: Option<usize>,
    pub psprite: Psprite,
    pub keys: [bool; 6],
    pub damage_count: i32,
    pub bonus_count: i32,
    pub kills: i32,
    pub items: i32,
    pub secrets: i32,
    pub floorz: Fixed,
    pub ceilz: Fixed,
    pub sector: u16,
    pub use_down: bool,
    pub refire: i32,
    pub message: [u8; 48],
    pub message_len: usize,
    pub message_tics: i32,
    pub invulnerable: i32,
    pub berserk: bool,
    pub invisible: i32,
    pub suit: i32,
    pub goggles: i32,
    pub allmap: bool,
    pub backpack: bool,
    pub dead: bool,
    pub extralight: i32,
    pub freeze: i32,
    pub attacker: Option<(Fixed, Fixed)>,
}

impl Player {
    pub fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            z: 0,
            momx: 0,
            momy: 0,
            momz: 0,
            angle: 0,
            viewz: 0,
            viewheight: VIEW_HEIGHT,
            deltaview: 0,
            bob: 0,
            health: 100,
            armor: 0,
            armor_class: 0,
            ammo: [50, 0, 0, 0],
            max_ammo: [200, 50, 50, 300],
            weapons: [true, true, false, false],
            weapon: PISTOL,
            pending: None,
            psprite: Psprite::default(),
            keys: [false; 6],
            damage_count: 0,
            bonus_count: 0,
            kills: 0,
            items: 0,
            secrets: 0,
            floorz: 0,
            ceilz: 0,
            sector: 0,
            use_down: false,
            refire: 0,
            message: [0; 48],
            message_len: 0,
            message_tics: 0,
            invulnerable: 0,
            berserk: false,
            invisible: 0,
            suit: 0,
            goggles: 0,
            allmap: false,
            backpack: false,
            dead: false,
            extralight: 0,
            freeze: 0,
            attacker: None,
        }
    }

    /// Keep weapons, ammo, armor and health for the next map; drop the
    /// rest, as the original does between levels.
    pub fn next_map(&mut self) {
        self.keys = [false; 6];
        self.invulnerable = 0;
        self.invisible = 0;
        self.suit = 0;
        self.goggles = 0;
        self.allmap = false;
        self.berserk = false;
        self.damage_count = 0;
        self.bonus_count = 0;
        self.kills = 0;
        self.items = 0;
        self.secrets = 0;
        self.psprite = Psprite::default();
        self.pending = None;
    }

    pub fn say(&mut self, text: &str) {
        let bytes = text.as_bytes();
        let len = bytes.len().min(self.message.len());
        self.message[..len].copy_from_slice(&bytes[..len]);
        self.message_len = len;
        self.message_tics = 4 * 35;
    }

    pub fn message(&self) -> Option<&[u8]> {
        (self.message_tics > 0).then(|| &self.message[..self.message_len])
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Events {
    /// The level was finished; `true` for the secret exit.
    pub exit: Option<bool>,
    /// The dead player asked to start the level again.
    pub restart: bool,
}

/// What a position check found.
#[derive(Clone, Copy)]
pub struct Probe {
    pub floor: Fixed,
    pub ceil: Fixed,
    pub dropoff: Fixed,
    pub sector: u16,
    pub specials: [u16; 8],
    pub special_count: usize,
    pub items: [u16; 8],
    pub item_count: usize,
    /// The two-sided line with a special that blocked a monster, if any.
    pub door: Option<u16>,
}

pub struct Sim {
    pub world: &'static mut World,
    pub player: Player,
    pub rng: Rng,
    pub tic: u32,
    pub count: usize,
    pub totals: [i32; 3],
    pub mark: u32,
    pub events: Events,
}

/// Movement per tic for the eight monster directions, east first,
/// counterclockwise.
pub const DIR_X: [Fixed; 8] = [UNIT, 47000, 0, -47000, -UNIT, -47000, 0, 47000];
pub const DIR_Y: [Fixed; 8] = [0, 47000, UNIT, 47000, 0, -47000, -UNIT, -47000];
pub const NO_DIR: u8 = 8;

impl Sim {
    pub fn new(arena: &mut Arena) -> Option<Self> {
        Some(Self {
            world: arena.take::<World>()?,
            player: Player::new(),
            rng: Rng::new(0x5eed_1993),
            tic: 0,
            count: 0,
            totals: [0; 3],
            mark: 0,
            events: Events::default(),
        })
    }

    /// Put the level's things in the world and the player at the start.
    pub fn spawn(&mut self, level: &mut Level, skill: u16) {
        for mobj in self.world.mobjs.iter_mut() {
            mobj.state = State::Free;
        }
        for mover in self.world.movers.iter_mut() {
            mover.active = false;
        }
        for button in self.world.buttons.iter_mut() {
            button.timer = 0;
        }
        for sector in level.sectors_mut() {
            sector.mover = 0;
        }
        self.count = 0;
        self.totals = [0; 3];
        self.events = Events::default();
        self.player.momx = 0;
        self.player.momy = 0;
        self.player.momz = 0;
        self.player.dead = false;
        self.player.viewheight = VIEW_HEIGHT;
        self.player.deltaview = 0;
        let things = level.things;
        for record in things.chunks_exact(10) {
            let field = |at: usize| i16::from_le_bytes([record[at], record[at + 1]]);
            let (x, y) = (i32::from(field(0)) * UNIT, i32::from(field(2)) * UNIT);
            let angle = ANG45.wrapping_mul((field(4).max(0) / 45) as u32);
            let number = field(6) as u16;
            let flags = field(8) as u16;
            if number == 1 {
                self.player.x = x;
                self.player.y = y;
                self.player.angle = angle;
                continue;
            }
            if flags & 0x10 != 0 || flags & skill == 0 {
                continue;
            }
            if number == 14 {
                if let Some(index) = self.alloc() {
                    let sector = level.sector_at(x, y);
                    let mobj = &mut self.world.mobjs[index];
                    *mobj = blank(x, y, angle);
                    mobj.state = State::Static;
                    mobj.flags = TELEPORT;
                    mobj.sprite = NONE;
                    mobj.sector = sector as u16;
                }
                continue;
            }
            if let Some(kind) = info::thing_type(number) {
                if let Some(index) = self.spawn_thing(level, kind, x, y, angle) {
                    if flags & 8 != 0 {
                        self.world.mobjs[index].flags |= AMBUSH;
                    }
                }
            }
        }
        for mobj in &self.world.mobjs[..self.count] {
            if mobj.state == State::Free {
                continue;
            }
            if mobj.flags & COUNT_KILL != 0 {
                self.totals[0] += 1;
            }
            if mobj.flags & COUNT_ITEM != 0 {
                self.totals[1] += 1;
            }
        }
        self.totals[2] = level.sectors().iter().filter(|s| s.special == 9).count() as i32;
        let sector = level.sector_at(self.player.x, self.player.y);
        self.player.sector = sector as u16;
        self.player.z = level.sectors()[sector].floor;
        self.player.floorz = self.player.z;
        self.player.ceilz = level.sectors()[sector].ceil;
        self.player.viewz = self.player.z + VIEW_HEIGHT;
    }

    pub fn alloc(&mut self) -> Option<usize> {
        let index = self.world.mobjs.iter().position(|m| m.state == State::Free)?;
        self.count = self.count.max(index + 1);
        Some(index)
    }

    pub fn spawn_thing(&mut self, level: &Level, kind: usize, x: Fixed, y: Fixed, angle: Angle) -> Option<usize> {
        let thing: &ThingType = &THINGS[kind];
        let index = self.alloc()?;
        let sector = level.sector_at(x, y);
        let s = level.sectors()[sector];
        let mut mobj = blank(x, y, angle);
        mobj.kind = kind as u16;
        mobj.sprite = thing.sprite as u16;
        mobj.frame = thing.frames[0];
        mobj.tics = i16::from(thing.tics);
        mobj.radius = thing.radius * UNIT;
        mobj.height = thing.height * UNIT;
        mobj.sector = sector as u16;
        mobj.floorz = s.floor;
        mobj.ceilz = s.ceil;
        mobj.z = if thing.hanging { s.ceil - mobj.height } else { s.floor };
        if thing.bright {
            mobj.flags |= BRIGHT;
        }
        mobj.state = State::Static;
        match thing.class {
            Class::Monster(m) => {
                let monster = &info::MONSTERS[usize::from(m)];
                mobj.state = State::Idle;
                mobj.monster = m;
                mobj.health = monster.health;
                mobj.flags |= SOLID | SHOOTABLE | COUNT_KILL;
                if monster.float {
                    mobj.flags |= FLOAT;
                }
                if monster.fuzzy {
                    mobj.flags |= FUZZY;
                }
                mobj.tics = 10;
                mobj.reaction = 8;
                mobj.movedir = NO_DIR;
            }
            Class::Item(pickup) => {
                mobj.flags |= SPECIAL;
                if counts_as_item(pickup) {
                    mobj.flags |= COUNT_ITEM;
                }
            }
            Class::Obstacle => mobj.flags |= SOLID,
            Class::Barrel => {
                mobj.flags |= SOLID | SHOOTABLE;
                mobj.health = 20;
            }
            Class::Decoration => {}
        }
        self.world.mobjs[index] = mobj;
        Some(index)
    }

    pub fn tick(&mut self, level: &mut Level, gfx: &Gfx, input: &Input) -> Events {
        self.tic = self.tic.wrapping_add(1);
        self.events = Events::default();
        self.player_think(level, gfx, input);
        for index in 0..self.count {
            if self.world.mobjs[index].state != State::Free {
                self.think(level, index);
            }
        }
        self.run_movers(level);
        self.run_sectors(level);
        self.run_buttons(level);
        let p = &mut self.player;
        p.message_tics = (p.message_tics - 1).max(0);
        p.damage_count = (p.damage_count - 1).max(0);
        p.bonus_count = (p.bonus_count - 1).max(0);
        p.invulnerable = (p.invulnerable - 1).max(0);
        p.invisible = (p.invisible - 1).max(0);
        p.suit = (p.suit - 1).max(0);
        p.goggles = (p.goggles - 1).max(0);
        p.freeze = (p.freeze - 1).max(0);
        self.events
    }

    fn player_think(&mut self, level: &mut Level, gfx: &Gfx, input: &Input) {
        if self.player.dead {
            let p = &mut self.player;
            if p.viewheight > 6 * UNIT {
                p.viewheight -= UNIT;
            }
            p.viewz = p.z + p.viewheight;
            p.psprite.firing = false;
            p.psprite.flash = None;
            if let Some((ax, ay)) = p.attacker {
                // Turn to face whoever did it.
                let goal = point_to_angle(i64::from(ax - p.x), i64::from(ay - p.y));
                let delta = goal.wrapping_sub(p.angle) as i32;
                p.angle = p.angle.wrapping_add((delta / 8) as u32);
            }
            let pressed = input.use_ || input.fire;
            if pressed && !p.use_down && self.tic > 0 && p.viewheight <= 6 * UNIT {
                self.events.restart = true;
            }
            p.use_down = pressed;
            return;
        }
        let on_ground = self.player.z <= self.player.floorz;
        if self.player.freeze == 0 {
            let turn = if input.run { 1280 } else { 640 } << 16;
            self.player.angle = self.player.angle.wrapping_add((input.turn * turn) as u32);
            if on_ground {
                let forward = input.forward * if input.run { 0x32 } else { 0x19 };
                let strafe = input.strafe * if input.run { 0x28 } else { 0x18 };
                let angle = self.player.angle;
                self.thrust(angle, forward * 2048);
                self.thrust(angle.wrapping_sub(ANG90), strafe * 2048);
            }
        }
        self.player_move(level, gfx);
        // Gravity and landing.
        let p = &mut self.player;
        if p.z > p.floorz {
            p.momz -= GRAVITY;
        }
        p.z += p.momz;
        if p.z <= p.floorz {
            if p.momz < -8 * UNIT {
                p.deltaview = p.momz >> 3;
            }
            p.z = p.floorz;
            p.momz = 0;
        }
        if p.z + PLAYER_HEIGHT > p.ceilz {
            p.z = (p.ceilz - PLAYER_HEIGHT).max(p.floorz);
        }
        // View bobbing and the smooth step up.
        p.bob = (mul(p.momx, p.momx) + mul(p.momy, p.momy)) >> 2;
        p.bob = p.bob.min(MAX_BOB);
        let phase = ((FINE as u32 / 20) * self.tic) % FINE as u32;
        let bob = mul(p.bob / 2, sine(phase << 19));
        p.viewheight += p.deltaview;
        if p.viewheight > VIEW_HEIGHT {
            p.viewheight = VIEW_HEIGHT;
            p.deltaview = 0;
        }
        if p.viewheight < VIEW_HEIGHT / 2 {
            p.viewheight = VIEW_HEIGHT / 2;
            if p.deltaview <= 0 {
                p.deltaview = 1;
            }
        }
        if p.deltaview != 0 {
            p.deltaview += UNIT / 4;
            if p.deltaview == 0 {
                p.deltaview = 1;
            }
        }
        p.viewz = (p.z + p.viewheight + bob).min(p.ceilz - 4 * UNIT);
        self.weapon_think(level, input);
        let pressed = input.use_;
        if pressed && !self.player.use_down {
            self.use_lines(level, gfx);
        }
        self.player.use_down = pressed;
        self.player_sector(level);
    }

    fn thrust(&mut self, angle: Angle, amount: Fixed) {
        self.player.momx += mul(amount, cosine(angle));
        self.player.momy += mul(amount, sine(angle));
    }

    fn player_move(&mut self, level: &mut Level, gfx: &Gfx) {
        let p = self.player;
        let (mx, my) = (p.momx.clamp(-MAX_MOVE, MAX_MOVE), p.momy.clamp(-MAX_MOVE, MAX_MOVE));
        let steps = if mx.abs() > MAX_MOVE / 2 || my.abs() > MAX_MOVE / 2 { 2 } else { 1 };
        for _ in 0..steps {
            let (x, y) = (self.player.x, self.player.y);
            let (dx, dy) = (mx / steps, my / steps);
            if !self.player_try(level, gfx, x + dx, y + dy) {
                // Slide along whatever was hit.
                let slid_x = dx != 0 && self.player_try(level, gfx, x + dx, y);
                let slid_y = !slid_x && dy != 0 && self.player_try(level, gfx, x, y + dy);
                if !slid_x {
                    self.player.momx = 0;
                }
                if !slid_y {
                    self.player.momy = 0;
                }
                if !slid_x && !slid_y {
                    break;
                }
            }
        }
        // Stay on the current floor even when not moving (lifts).
        if let Some(probe) = self.check(level, None, self.player.x, self.player.y, PLAYER_RADIUS, PLAYER_HEIGHT, self.player.z, false) {
            self.player.floorz = probe.floor;
            self.player.ceilz = probe.ceil;
        } else {
            let s = level.sectors()[level.sector_at(self.player.x, self.player.y)];
            self.player.floorz = s.floor;
            self.player.ceilz = s.ceil;
        }
        let p = &mut self.player;
        if p.z <= p.floorz {
            p.momx = mul(p.momx, FRICTION);
            p.momy = mul(p.momy, FRICTION);
            if p.momx.abs() < 0x1000 && p.momy.abs() < 0x1000 {
                p.momx = 0;
                p.momy = 0;
            }
        }
    }

    fn player_try(&mut self, level: &mut Level, gfx: &Gfx, x: Fixed, y: Fixed) -> bool {
        let p = self.player;
        let Some(probe) = self.check(level, None, x, y, PLAYER_RADIUS, PLAYER_HEIGHT, p.z, false) else {
            return false;
        };
        if probe.ceil - probe.floor < PLAYER_HEIGHT
            || probe.ceil - p.z < PLAYER_HEIGHT
            || probe.floor - p.z > MAX_STEP
        {
            return false;
        }
        let (ox, oy) = (p.x, p.y);
        self.player.x = x;
        self.player.y = y;
        self.player.floorz = probe.floor;
        self.player.ceilz = probe.ceil;
        self.player.sector = probe.sector;
        if probe.floor > self.player.z {
            // Step up smoothly.
            self.player.viewheight -= probe.floor - self.player.z;
            self.player.deltaview = (VIEW_HEIGHT - self.player.viewheight) >> 3;
            self.player.z = probe.floor;
        }
        for &line in &probe.specials[..probe.special_count] {
            let l = level.lines()[usize::from(line)];
            let before = level.line_side(&l, ox, oy);
            if before != level.line_side(&l, x, y) {
                self.cross_line(level, gfx, usize::from(line), before == 0);
            }
        }
        for &item in &probe.items[..probe.item_count] {
            self.touch(usize::from(item));
        }
        true
    }

    /// Where a thing of this size could stand at (x, y): the floor and
    /// ceiling it would have, or `None` if a wall or solid thing is in the
    /// way. `mover` is the moving map object, `None` for the player.
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        &mut self,
        level: &Level,
        mover: Option<usize>,
        x: Fixed,
        y: Fixed,
        radius: Fixed,
        height: Fixed,
        z: Fixed,
        missile: bool,
    ) -> Option<Probe> {
        let sector = level.sector_at(x, y);
        let s = level.sectors()[sector];
        let mut probe = Probe {
            floor: s.floor,
            ceil: s.ceil,
            dropoff: s.floor,
            sector: sector as u16,
            specials: [0; 8],
            special_count: 0,
            items: [0; 8],
            item_count: 0,
            door: None,
        };
        // Things.
        let monster = mover.is_some();
        if monster && !missile {
            let p = &self.player;
            if !p.dead && (p.x - x).abs() < radius + PLAYER_RADIUS && (p.y - y).abs() < radius + PLAYER_RADIUS {
                return None;
            }
        }
        if !missile {
            for (index, other) in self.world.mobjs[..self.count].iter().enumerate() {
                if Some(index) == mover || other.state == State::Free || other.flags & (SOLID | SPECIAL) == 0 {
                    continue;
                }
                let reach = radius + other.radius;
                if (other.x - x).abs() >= reach || (other.y - y).abs() >= reach {
                    continue;
                }
                if other.flags & SPECIAL != 0 {
                    if !monster && probe.item_count < probe.items.len() {
                        probe.items[probe.item_count] = index as u16;
                        probe.item_count += 1;
                    }
                    continue;
                }
                if monster {
                    // Do not get stuck in a thing we already overlap.
                    if let Some(me) = mover {
                        let m = &self.world.mobjs[me];
                        if (other.x - m.x).abs() < reach && (other.y - m.y).abs() < reach {
                            continue;
                        }
                    }
                }
                return None;
            }
        }
        // Lines.
        let bbox = [y + radius, y - radius, x - radius, x + radius];
        let (bx0, by0) = level.block_of(bbox[LEFT], bbox[BOTTOM]);
        let (bx1, by1) = level.block_of(bbox[RIGHT], bbox[TOP]);
        self.mark = self.mark.wrapping_add(1);
        let mark = self.mark;
        let marks = &mut self.world.marks;
        let mut blocked = false;
        'cells: for bx in bx0..=bx1 {
            for by in by0..=by1 {
                let ok = level.block_lines(bx, by, |index| {
                    if marks[index] == mark {
                        return true;
                    }
                    marks[index] = mark;
                    let line = &level.lines()[index];
                    if bbox[RIGHT] <= line.bbox[LEFT] * UNIT
                        || bbox[LEFT] >= line.bbox[RIGHT] * UNIT
                        || bbox[TOP] <= line.bbox[BOTTOM] * UNIT
                        || bbox[BOTTOM] >= line.bbox[TOP] * UNIT
                    {
                        return true;
                    }
                    if level.box_side(line, bbox) != -1 {
                        return true;
                    }
                    let Some((top, bottom, low)) = level.opening(line) else {
                        return false;
                    };
                    if !missile && (line.flags & BLOCKING != 0 || (monster && line.flags & BLOCK_MONSTERS != 0)) {
                        return false;
                    }
                    if missile && (top < z + height || bottom > z) {
                        return false;
                    }
                    if top - bottom < height && line.special != 0 && probe.door.is_none() {
                        probe.door = Some(index as u16);
                    }
                    probe.ceil = probe.ceil.min(top);
                    probe.floor = probe.floor.max(bottom);
                    probe.dropoff = probe.dropoff.min(low);
                    if line.special != 0 && probe.special_count < probe.specials.len() {
                        probe.specials[probe.special_count] = index as u16;
                        probe.special_count += 1;
                    }
                    true
                });
                if !ok {
                    blocked = true;
                    break 'cells;
                }
            }
        }
        if blocked {
            None
        } else {
            Some(probe)
        }
    }

    /// Pick up item `index` if the player can use it.
    fn touch(&mut self, index: usize) {
        let mobj = self.world.mobjs[index];
        if mobj.state == State::Free || self.player.dead {
            return;
        }
        let Class::Item(pickup) = THINGS[usize::from(mobj.kind)].class else {
            return;
        };
        if (mobj.z - self.player.z).abs() > 32 * UNIT && (mobj.z - (self.player.z + PLAYER_HEIGHT)).abs() > 32 * UNIT {
            return;
        }
        if !self.give(pickup, mobj.flags & DROPPED != 0) {
            return;
        }
        if mobj.flags & COUNT_ITEM != 0 {
            self.player.items += 1;
        }
        self.world.mobjs[index].state = State::Free;
        self.player.bonus_count += 6;
    }

    fn give_ammo(&mut self, kind: usize, amount: i32) -> bool {
        let p = &mut self.player;
        if p.ammo[kind] >= p.max_ammo[kind] {
            return false;
        }
        let had = p.ammo[kind];
        p.ammo[kind] = (had + amount).min(p.max_ammo[kind]);
        // Out of ammo with the fist or pistol up: switch to something better.
        if had == 0 {
            if kind == SHELLS && p.weapons[SHOTGUN] && p.weapon <= PISTOL {
                p.pending = Some(SHOTGUN);
            } else if kind == BULLETS && p.weapon == FIST {
                p.pending = Some(if p.weapons[CHAINGUN] { CHAINGUN } else { PISTOL });
            }
        }
        true
    }

    fn give_weapon(&mut self, weapon: usize, ammo: i32, dropped: bool) -> bool {
        let ammo_kind = WEAPONS[weapon].ammo.unwrap_or(BULLETS);
        let gave_ammo = self.give_ammo(ammo_kind, if dropped { ammo / 2 } else { ammo });
        if self.player.weapons[weapon] {
            return gave_ammo;
        }
        self.player.weapons[weapon] = true;
        self.player.pending = Some(weapon);
        true
    }

    fn give(&mut self, pickup: Pickup, dropped: bool) -> bool {
        let p = &mut self.player;
        let message = match pickup {
            Pickup::Clip => {
                if !self.give_ammo(BULLETS, if dropped { 5 } else { 10 }) {
                    return false;
                }
                "Picked up a clip."
            }
            Pickup::AmmoBox => {
                if !self.give_ammo(BULLETS, 50) {
                    return false;
                }
                "Picked up a box of bullets."
            }
            Pickup::Shells => {
                if !self.give_ammo(SHELLS, 4) {
                    return false;
                }
                "Picked up 4 shotgun shells."
            }
            Pickup::ShellBox => {
                if !self.give_ammo(SHELLS, 20) {
                    return false;
                }
                "Picked up a box of shells."
            }
            Pickup::Rocket => {
                if !self.give_ammo(ROCKETS, 1) {
                    return false;
                }
                "Picked up a rocket."
            }
            Pickup::RocketBox => {
                if !self.give_ammo(ROCKETS, 5) {
                    return false;
                }
                "Picked up a box of rockets."
            }
            Pickup::Cell => {
                if !self.give_ammo(CELLS, 20) {
                    return false;
                }
                "Picked up an energy cell."
            }
            Pickup::CellPack => {
                if !self.give_ammo(CELLS, 100) {
                    return false;
                }
                "Picked up an energy cell pack."
            }
            Pickup::Stimpack | Pickup::Medikit => {
                if p.health >= 100 {
                    return false;
                }
                let low = p.health < 25;
                p.health = (p.health + if pickup == Pickup::Stimpack { 10 } else { 25 }).min(100);
                match (pickup, low) {
                    (Pickup::Stimpack, _) => "Picked up a stimpack.",
                    (_, true) => "Picked up a medikit you REALLY needed!",
                    _ => "Picked up a medikit.",
                }
            }
            Pickup::HealthBonus => {
                p.health = (p.health + 1).min(200);
                "Picked up a health bonus."
            }
            Pickup::ArmorBonus => {
                p.armor = (p.armor + 1).min(200);
                if p.armor_class == 0 {
                    p.armor_class = 1;
                }
                "Picked up an armor bonus."
            }
            Pickup::GreenArmor => {
                if p.armor >= 100 {
                    return false;
                }
                p.armor = 100;
                p.armor_class = 1;
                "Picked up the armor."
            }
            Pickup::BlueArmor => {
                if p.armor >= 200 {
                    return false;
                }
                p.armor = 200;
                p.armor_class = 2;
                "Picked up the mega armor!"
            }
            Pickup::Soulsphere => {
                p.health = (p.health + 100).min(200);
                "Supercharge!"
            }
            Pickup::Megasphere => {
                p.health = 200;
                p.armor = 200;
                p.armor_class = 2;
                "Megasphere!"
            }
            Pickup::Shotgun => {
                if !self.give_weapon(SHOTGUN, 8, dropped) {
                    return false;
                }
                "You got the shotgun!"
            }
            Pickup::Chaingun => {
                if !self.give_weapon(CHAINGUN, 20, dropped) {
                    return false;
                }
                "You got the chaingun!"
            }
            Pickup::Launcher => {
                self.give_ammo(ROCKETS, 2);
                "Rocket launcher (rockets only here)."
            }
            Pickup::Plasma | Pickup::Bfg => {
                self.give_ammo(CELLS, 40);
                "An energy weapon (cells only here)."
            }
            Pickup::Chainsaw => {
                p.berserk = true;
                "A chainsaw! Your fists will do."
            }
            Pickup::SuperShotgun => {
                if !self.give_weapon(SHOTGUN, 8, dropped) {
                    return false;
                }
                "You got a shotgun!"
            }
            Pickup::Backpack => {
                if !p.backpack {
                    p.backpack = true;
                    for max in p.max_ammo.iter_mut() {
                        *max *= 2;
                    }
                }
                for (kind, amount) in [(BULLETS, 10), (SHELLS, 4), (ROCKETS, 1), (CELLS, 20)] {
                    self.give_ammo(kind, amount);
                }
                "Picked up a backpack full of ammo!"
            }
            Pickup::Key(n) => {
                if p.keys[usize::from(n)] {
                    return false;
                }
                p.keys[usize::from(n)] = true;
                [
                    "Picked up a blue keycard.",
                    "Picked up a yellow keycard.",
                    "Picked up a red keycard.",
                    "Picked up a blue skull key.",
                    "Picked up a yellow skull key.",
                    "Picked up a red skull key.",
                ][usize::from(n % 6)]
            }
            Pickup::Invulnerability => {
                p.invulnerable = 30 * 35;
                "Invulnerability!"
            }
            Pickup::Berserk => {
                p.berserk = true;
                p.health = p.health.max(100);
                p.pending = Some(FIST);
                "Berserk!"
            }
            Pickup::Invisibility => {
                p.invisible = 60 * 35;
                "Partial invisibility"
            }
            Pickup::Suit => {
                p.suit = 60 * 35;
                "Radiation shielding suit"
            }
            Pickup::Map => {
                p.allmap = true;
                "Computer area map"
            }
            Pickup::Goggles => {
                p.goggles = 120 * 35;
                "Light amplification visor"
            }
        };
        self.player.say(message);
        true
    }

    /// Hurt the player.
    pub fn hurt_player(&mut self, amount: i32, from: Option<(Fixed, Fixed)>) {
        let p = &mut self.player;
        if p.dead || p.invulnerable > 0 || amount <= 0 {
            return;
        }
        let mut amount = amount;
        if p.armor_class > 0 {
            let mut saved = if p.armor_class == 1 { amount / 3 } else { amount / 2 };
            if p.armor <= saved {
                saved = p.armor;
                p.armor_class = 0;
            }
            p.armor -= saved;
            amount -= saved;
        }
        p.health -= amount;
        p.damage_count = (p.damage_count + amount).min(100);
        p.attacker = from;
        if p.health <= 0 {
            p.health = 0;
            p.dead = true;
            p.say("You died. Press Space to try again.");
            p.message_tics = i32::MAX / 2;
        }
    }

    /// Whether a straight line between two points at the given heights
    /// passes through every opening it crosses.
    pub fn sight(&mut self, level: &Level, from: (Fixed, Fixed, Fixed), to: (Fixed, Fixed, Fixed)) -> bool {
        let (s1, s2) = (level.sector_at(from.0, from.1), level.sector_at(to.0, to.1));
        if !level.may_see(s1, s2) {
            return false;
        }
        let mut clear = true;
        self.trace(level, from.0, from.1, to.0, to.1, |level, index, t| {
            let Some((top, bottom, _)) = level.opening(&level.lines()[index]) else {
                clear = false;
                return false;
            };
            let z = i64::from(from.2) + ((i64::from(to.2) - i64::from(from.2)) * t >> 16);
            if top <= bottom || z < i64::from(bottom) || z > i64::from(top) {
                clear = false;
                return false;
            }
            true
        });
        clear
    }

    /// Visit the lines crossed by the segment from (x1, y1) to (x2, y2),
    /// nearest first, with the fraction along the segment (16.16) where
    /// each is crossed, until `visit` returns false.
    pub fn trace(
        &mut self,
        level: &Level,
        x1: Fixed,
        y1: Fixed,
        x2: Fixed,
        y2: Fixed,
        mut visit: impl FnMut(&Level, usize, i64) -> bool,
    ) {
        let mut hits = [(0u16, 0i64); 64];
        let mut count = 0;
        self.mark = self.mark.wrapping_add(1);
        let mark = self.mark;
        let marks = &mut self.world.marks;
        let (px, py) = (i64::from(x1) >> 12, i64::from(y1) >> 12);
        let (rx, ry) = ((i64::from(x2) >> 12) - px, (i64::from(y2) >> 12) - py);
        let mut test = |index: usize| {
            if marks[index] == mark {
                return true;
            }
            marks[index] = mark;
            let line = &level.lines()[index];
            let a = level.vertex(line.v1);
            let (qx, qy) = (i64::from(a.x) << 4, i64::from(a.y) << 4);
            let (sx, sy) = (i64::from(line.dx) << 4, i64::from(line.dy) << 4);
            let denominator = rx * sy - ry * sx;
            if denominator == 0 {
                return true;
            }
            let (ex, ey) = (qx - px, qy - py);
            let t = ex * sy - ey * sx;
            let u = ex * ry - ey * rx;
            let inside = |n: i64| {
                if denominator > 0 {
                    (0..=denominator).contains(&n)
                } else {
                    (denominator..=0).contains(&n)
                }
            };
            if inside(t) && inside(u) && count < hits.len() {
                hits[count] = (index as u16, (t << 16) / denominator);
                count += 1;
            }
            true
        };
        let steps = (approx_distance(x2 - x1, y2 - y1) / (32 * UNIT)).max(1);
        let mut last = (i32::MIN, i32::MIN);
        for step in 0..=steps {
            let x = x1 + ((i64::from(x2 - x1) * i64::from(step) / i64::from(steps)) as Fixed);
            let y = y1 + ((i64::from(y2 - y1) * i64::from(step) / i64::from(steps)) as Fixed);
            let cell = level.block_of(x, y);
            if cell == last {
                continue;
            }
            if last.0 != i32::MIN && cell.0 != last.0 && cell.1 != last.1 {
                level.block_lines(cell.0, last.1, &mut test);
                level.block_lines(last.0, cell.1, &mut test);
            }
            level.block_lines(cell.0, cell.1, &mut test);
            last = cell;
        }
        let hits = &mut hits[..count];
        hits.sort_unstable_by_key(|&(_, t)| t);
        for &(index, t) in hits.iter() {
            if !visit(level, usize::from(index), t) {
                return;
            }
        }
    }

    /// Where a shot from the player at `angle` meets a wall, if within range.
    pub fn wall_hit(&mut self, level: &Level, angle: Angle, range: Fixed, z: Fixed) -> Option<(Fixed, Fixed)> {
        let (x1, y1) = (self.player.x, self.player.y);
        let x2 = x1 + mul(range, cosine(angle));
        let y2 = y1 + mul(range, sine(angle));
        let mut hit = None;
        self.trace(level, x1, y1, x2, y2, |level, index, t| {
            let blocked = match level.opening(&level.lines()[index]) {
                Some((top, bottom, _)) => top <= bottom || z < bottom || z > top,
                None => true,
            };
            if blocked {
                // Stop just short of the wall.
                let t = (t - 0x0400).max(0);
                hit = Some((
                    x1 + ((i64::from(x2 - x1) * t) >> 16) as Fixed,
                    y1 + ((i64::from(y2 - y1) * t) >> 16) as Fixed,
                ));
                return false;
            }
            true
        });
        hit
    }

    /// The sprites to draw this frame.
    pub fn sprites(&self, level: &Level, out: &mut [Sprite]) -> usize {
        let mut count = 0;
        for mobj in &self.world.mobjs[..self.count] {
            if mobj.state == State::Free || mobj.sprite == NONE || count == out.len() {
                continue;
            }
            let light = level.sectors().get(usize::from(mobj.sector)).map_or(160, |s| s.light);
            out[count] = Sprite {
                x: mobj.x,
                y: mobj.y,
                z: mobj.z,
                angle: mobj.angle,
                sprite: mobj.sprite,
                frame: mobj.frame,
                bright: mobj.flags & BRIGHT != 0,
                fuzzy: mobj.flags & FUZZY != 0,
                light,
            };
            count += 1;
        }
        count
    }

    pub fn weapon_ready(&self) -> bool {
        let p = &self.player;
        match WEAPONS[p.weapon].ammo {
            Some(kind) => p.ammo[kind] > 0,
            None => true,
        }
    }

    fn weapon_think(&mut self, level: &mut Level, input: &Input) {
        if let Some(choice) = input.weapon {
            let choice = if choice == FIST && self.player.weapon == FIST { FIST } else { choice };
            if choice < WEAPONS.len() && self.player.weapons[choice] && choice != self.player.weapon {
                self.player.pending = Some(choice);
            }
        }
        self.player.extralight = 0;
        let ps = self.player.psprite;
        if !ps.firing {
            if let Some(next) = self.player.pending {
                // Lower the old weapon, swap, raise the new one.
                self.player.psprite.lower += 12 * UNIT;
                if self.player.psprite.lower >= 96 * UNIT {
                    self.player.weapon = next;
                    self.player.pending = None;
                }
                return;
            }
            if self.player.psprite.lower > 0 {
                self.player.psprite.lower = (self.player.psprite.lower - 12 * UNIT).max(0);
                return;
            }
            if !self.weapon_ready() {
                // Out of ammo: fall back to the best armed weapon.
                let p = &self.player;
                let fallback = if p.weapons[CHAINGUN] && p.ammo[BULLETS] > 0 {
                    CHAINGUN
                } else if p.weapons[SHOTGUN] && p.ammo[SHELLS] > 0 {
                    SHOTGUN
                } else if p.ammo[BULLETS] > 0 {
                    PISTOL
                } else {
                    FIST
                };
                if fallback != p.weapon {
                    self.player.pending = Some(fallback);
                }
                return;
            }
            if input.fire {
                self.player.psprite = Psprite {
                    step: 0,
                    tics: 0,
                    firing: true,
                    flash: None,
                    lower: 0,
                };
                self.enter_step(level, 0);
            } else {
                self.player.refire = 0;
            }
            return;
        }
        self.player.psprite.tics -= 1;
        if self.player.psprite.tics > 0 {
            if self.player.psprite.flash.is_some() {
                self.player.extralight = 1;
            }
            return;
        }
        let steps = WEAPONS[self.player.weapon].steps;
        let next = self.player.psprite.step + 1;
        if next >= steps.len() {
            if input.fire && self.weapon_ready() && self.player.pending.is_none() {
                self.player.refire += 1;
                self.enter_step(level, 0);
            } else {
                self.player.refire = 0;
                self.player.psprite.firing = false;
                self.player.psprite.flash = None;
            }
            return;
        }
        self.enter_step(level, next);
    }

    fn enter_step(&mut self, level: &mut Level, index: usize) {
        let weapon = &WEAPONS[self.player.weapon];
        let step = weapon.steps[index];
        self.player.psprite.step = index;
        self.player.psprite.tics = i32::from(step.tics);
        self.player.psprite.flash = step.flash;
        if step.flash.is_some() {
            self.player.extralight = 2;
        }
        if step.fire {
            self.fire_weapon(level);
        }
    }

    fn fire_weapon(&mut self, level: &mut Level) {
        let weapon_index = self.player.weapon;
        let weapon = &WEAPONS[weapon_index];
        if let Some(kind) = weapon.ammo {
            if self.player.ammo[kind] <= 0 {
                return;
            }
            self.player.ammo[kind] -= 1;
            self.alert(level);
        }
        let eye = self.player.z + PLAYER_HEIGHT / 2 + 8 * UNIT;
        if weapon_index == FIST {
            let mut damage = (self.rng.below(10) as i32 + 1) * 2;
            if self.player.berserk {
                damage *= 10;
            }
            let angle = self.player.angle;
            self.line_attack(level, angle, MELEE_RANGE, damage, eye, false);
            return;
        }
        for pellet in 0..weapon.pellets {
            let accurate = weapon.pellets == 1 && self.player.refire == 0 && pellet == 0;
            let spread = if accurate {
                0
            } else {
                let r = i64::from(self.rng.byte() - self.rng.byte());
                ((r * i64::from(weapon.spread)) / 255) as i32
            };
            let angle = self.player.angle.wrapping_add(spread as u32);
            let damage = 5 * (self.rng.below(3) as i32 + 1);
            self.line_attack(level, angle, 2048 * UNIT, damage, eye, true);
        }
    }

    /// A hitscan attack from the player: hurts the nearest shootable thing
    /// the shot passes through, or leaves a puff on the wall.
    fn line_attack(&mut self, level: &mut Level, angle: Angle, range: Fixed, damage: i32, eye: Fixed, puff: bool) {
        let (px, py) = (self.player.x, self.player.y);
        let mut best: Option<(usize, Fixed)> = None;
        for index in 0..self.count {
            let m = self.world.mobjs[index];
            if m.state == State::Free || m.flags & SHOOTABLE == 0 || m.health <= 0 {
                continue;
            }
            let (dx, dy) = (m.x - px, m.y - py);
            let distance = approx_distance(dx, dy);
            if distance > range + m.radius || distance == 0 {
                continue;
            }
            if best.is_some_and(|(_, d)| d <= distance) {
                continue;
            }
            let direction = point_to_angle(i64::from(dx), i64::from(dy));
            let error = i64::from((direction.wrapping_sub(angle) as i32).unsigned_abs());
            let tolerance = i64::from(m.radius) * RADIAN / i64::from(distance) + RADIAN / 160;
            if error > tolerance {
                continue;
            }
            if !self.sight(level, (px, py, eye), (m.x, m.y, m.z + m.height / 2)) {
                continue;
            }
            best = Some((index, distance));
        }
        match best {
            Some((index, _)) => {
                let m = self.world.mobjs[index];
                if m.flags & FLOAT == 0 && THINGS[usize::from(m.kind)].class != Class::Barrel {
                    let offset = (m.radius / 2).max(UNIT);
                    let bx = m.x - mul(offset, cosine(angle));
                    let by = m.y - mul(offset, sine(angle));
                    self.spawn_effect(level, info::S::BLUD, b"CBA", 8, bx, by, eye.min(m.z + m.height - 8 * UNIT), false);
                } else {
                    let (bx, by) = (m.x - mul(m.radius, cosine(angle)), m.y - mul(m.radius, sine(angle)));
                    self.spawn_effect(level, info::S::PUFF, b"ABCD", 4, bx, by, eye, true);
                }
                self.damage(level, index, damage, true);
            }
            None if puff => {
                if let Some((x, y)) = self.wall_hit(level, angle, range, eye) {
                    self.spawn_effect(level, info::S::PUFF, b"ABCD", 4, x, y, eye, true);
                }
            }
            None => {}
        }
    }

    /// A short-lived animation: a puff, blood, teleport fog.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_effect(&mut self, level: &Level, sprite: info::S, frames: &'static [u8], tics: i16, x: Fixed, y: Fixed, z: Fixed, bright: bool) {
        let Some(index) = self.alloc() else {
            return;
        };
        let sector = level.sector_at(x, y);
        let mut mobj = blank(x, y, 0);
        mobj.state = State::Exploding;
        mobj.sprite = sprite as u16;
        mobj.frame = frames[0];
        mobj.tics = tics;
        mobj.reaction = tics;
        mobj.sector = sector as u16;
        mobj.z = z;
        mobj.kind = effect_code(frames);
        if bright {
            mobj.flags |= BRIGHT;
        }
        self.world.mobjs[index] = mobj;
    }

    fn player_sector(&mut self, level: &mut Level) {
        let sector = level.sector_at(self.player.x, self.player.y);
        self.player.sector = sector as u16;
        let s = level.sectors()[sector];
        if s.special == 9 {
            level.sectors_mut()[sector].special = 0;
            self.player.secrets += 1;
            self.player.say("You found a secret area!");
        }
        if self.player.z > s.floor || self.player.suit > 0 || self.tic % 32 != 0 {
            return;
        }
        let amount = match s.special {
            5 => 10,
            7 => 5,
            4 | 16 => 20,
            11 => {
                if self.player.health <= 10 {
                    self.events.exit = Some(false);
                }
                20
            }
            _ => 0,
        };
        if amount > 0 {
            self.hurt_player(amount, None);
        }
    }
}

/// Effects keep their frame list as a code in `kind`, so `think` can
/// animate them without a table entry.
fn effect_code(frames: &'static [u8]) -> u16 {
    EFFECTS.iter().position(|&f| f == frames).map_or(0, |i| i as u16)
}

pub const EFFECTS: [&[u8]; 6] = [b"ABCD", b"CBA", b"ABCDEFGHIJ", b"CDE", b"ABCDE", b"BCD"];

pub fn blank(x: Fixed, y: Fixed, angle: Angle) -> Mobj {
    Mobj {
        state: State::Static,
        kind: 0,
        flags: 0,
        x,
        y,
        z: 0,
        momx: 0,
        momy: 0,
        momz: 0,
        angle,
        radius: 20 * UNIT,
        height: 16 * UNIT,
        sprite: 0,
        frame: b'A',
        step: 0,
        tics: 0,
        health: 0,
        monster: 0,
        reaction: 0,
        movedir: NO_DIR,
        movecount: 0,
        sector: 0,
        floorz: 0,
        ceilz: 0,
        damage: 0,
    }
}

fn counts_as_item(pickup: Pickup) -> bool {
    matches!(
        pickup,
        Pickup::HealthBonus
            | Pickup::ArmorBonus
            | Pickup::Soulsphere
            | Pickup::Megasphere
            | Pickup::Invulnerability
            | Pickup::Berserk
            | Pickup::Invisibility
            | Pickup::Suit
            | Pickup::Map
            | Pickup::Goggles
    )
}
