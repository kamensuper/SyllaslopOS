//! Everything drawn over the 3D view: the status bar with its face,
//! numbers, keys and arms, the message line, the automap, and the title,
//! intermission and pause screens. All of it goes into the same 320 x 200
//! palette-indexed buffer the renderer fills.

use super::fixed::{cosine, mul, sine, Angle, Fixed, UNIT};
use super::gfx::{Gfx, Patch, NONE};
use super::level::{Level, NEVER_MAP, SECRET};
use super::play::{Player, Sim};
use super::render::{HEIGHT, WIDTH};

pub const BAR_Y: i32 = 168;
pub const VIEW_ROWS: usize = BAR_Y as usize;

/// Draw `patch` with its offsets, as the original's V_DrawPatch does.
pub fn patch(pixels: &mut [u8], patch: &Patch, x: i32, y: i32) {
    let x0 = x - patch.left();
    let y0 = y - patch.top();
    for column in 0..patch.width() {
        let px = x0 + column;
        if !(0..WIDTH as i32).contains(&px) {
            continue;
        }
        for (top, run) in patch.column(column) {
            for (row, &pixel) in run.iter().enumerate() {
                let py = y0 + top + row as i32;
                if (0..HEIGHT as i32).contains(&py) {
                    pixels[py as usize * WIDTH + px as usize] = pixel;
                }
            }
        }
    }
}

/// Draw the lump `name` if the WAD has it. Returns whether it did.
pub fn picture(pixels: &mut [u8], gfx: &Gfx, name: &[u8], x: i32, y: i32) -> bool {
    match gfx.picture(name) {
        Some(p) => {
            patch(pixels, &p, x, y);
            true
        }
        None => false,
    }
}

/// The width `text` takes in the status font.
pub fn text_width(gfx: &Gfx, text: &[u8]) -> i32 {
    text.iter()
        .map(|&b| gfx.glyph(b).map_or(4, |g| g.width()))
        .sum()
}

/// Text in the status bar font (STCFN), upper case only.
pub fn text(pixels: &mut [u8], gfx: &Gfx, text: &[u8], mut x: i32, y: i32) {
    for &byte in text {
        match gfx.glyph(byte) {
            Some(glyph) => {
                patch(pixels, &glyph, x, y);
                x += glyph.width();
            }
            None => x += 4,
        }
    }
}

pub fn centred(pixels: &mut [u8], gfx: &Gfx, line: &[u8], y: i32) {
    let x = (WIDTH as i32 - text_width(gfx, line)) / 2;
    text(pixels, gfx, line, x, y);
}

/// Darken a rectangle of the buffer through colormap `level`.
pub fn shade(pixels: &mut [u8], gfx: &Gfx, x: i32, y: i32, w: i32, h: i32, level: usize) {
    let map = gfx.colormap(level);
    for row in y.max(0)..(y + h).min(HEIGHT as i32) {
        for column in x.max(0)..(x + w).min(WIDTH as i32) {
            let i = row as usize * WIDTH + column as usize;
            pixels[i] = map[usize::from(pixels[i])];
        }
    }
}

fn digit_name(prefix: &[u8; 6], digit: u8) -> [u8; 8] {
    let mut name = [0u8; 8];
    name[..6].copy_from_slice(prefix);
    name[6] = b'0' + digit;
    name
}

/// A right-aligned number whose last digit ends at `right`, in the font
/// whose digit lumps are `prefix0`..`prefix9`.
fn number(pixels: &mut [u8], gfx: &Gfx, prefix: &[u8; 6], value: i32, right: i32, y: i32) {
    let Some(zero) = gfx.picture(&digit_name(prefix, 0)) else {
        return;
    };
    let w = zero.width();
    let mut value = value.clamp(0, 999);
    let mut x = right;
    loop {
        x -= w;
        if let Some(d) = gfx.picture(&digit_name(prefix, (value % 10) as u8)) {
            patch(pixels, &d, x, y);
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
}

pub struct Face {
    look: u8,
    timer: i32,
    last_health: i32,
    ouch: i32,
}

impl Face {
    pub const fn new() -> Self {
        Self {
            look: 1,
            timer: 0,
            last_health: 100,
            ouch: 0,
        }
    }

    /// Advance one tic: glance around now and then, wince when hurt.
    pub fn tick(&mut self, player: &Player, random: u32) {
        self.timer -= 1;
        if self.timer <= 0 {
            self.look = (random % 3) as u8;
            self.timer = 17 + (random >> 8) as i32 % 35;
        }
        if player.health < self.last_health - 20 {
            self.ouch = 35;
        }
        self.last_health = player.health;
        self.ouch = (self.ouch - 1).max(0);
    }

    fn lump(&self, player: &Player) -> [u8; 8] {
        let mut name = *b"STFST00\0";
        if player.dead || player.health <= 0 {
            return *b"STFDEAD0";
        }
        if player.invulnerable > 0 {
            return *b"STFGOD0\0";
        }
        let pain = ((100 - player.health.clamp(0, 100)) * 5 / 101) as u8;
        if self.ouch > 0 {
            name = *b"STFOUCH0";
            name[7] = b'0' + pain;
            return name;
        }
        if player.psprite.firing && player.refire > 8 {
            name = *b"STFKILL0";
            name[7] = b'0' + pain;
            return name;
        }
        name[5] = b'0' + pain;
        name[6] = b'0' + self.look;
        name
    }
}

pub fn status_bar(pixels: &mut [u8], gfx: &Gfx, player: &Player, face: &Face) {
    if !picture(pixels, gfx, b"STBAR", 0, BAR_Y) {
        shade(pixels, gfx, 0, BAR_Y, WIDTH as i32, 32, 24);
    }
    let big = b"STTNUM";
    let ammo = super::info::WEAPONS[player.weapon].ammo;
    if let Some(kind) = ammo {
        number(pixels, gfx, big, player.ammo[kind], 44, 171);
    }
    number(pixels, gfx, big, player.health, 90, 171);
    picture(pixels, gfx, b"STTPRCNT", 90, 171);
    number(pixels, gfx, big, player.armor, 221, 171);
    picture(pixels, gfx, b"STTPRCNT", 221, 171);
    if picture(pixels, gfx, b"STARMS", 104, 168) {
        // Slots 2-7; this port has fist/pistol (2), shotgun (3), chaingun (4).
        for slot in 0..6 {
            let owned = match slot {
                0 => player.weapons[1],
                1 => player.weapons[2],
                2 => player.weapons[3],
                _ => false,
            };
            let mut name = *b"STGNUM0\0";
            if owned {
                name = *b"STYSNUM0";
                name[7] = b'2' + slot as u8;
            } else {
                name[6] = b'2' + slot as u8;
            }
            let x = 111 + (slot % 3) * 12;
            let y = 172 + (slot / 3) * 10;
            picture(pixels, gfx, &name, x, y);
        }
    }
    let face_name = face.lump(player);
    if gfx.picture(b"STFB0").is_some() {
        picture(pixels, gfx, b"STFB0", 143, 169);
    }
    picture(pixels, gfx, &face_name, 143, 168);
    for colour in 0..3 {
        let key = if player.keys[colour + 3] {
            Some(colour + 3)
        } else if player.keys[colour] {
            Some(colour)
        } else {
            None
        };
        if let Some(key) = key {
            let mut name = *b"STKEYS0\0";
            name[6] = b'0' + key as u8;
            picture(pixels, gfx, &name, 239, 171 + colour as i32 * 10);
        }
    }
    for (row, &kind) in [0usize, 1, 2, 3].iter().enumerate() {
        let y = 173 + row as i32 * 6;
        small_number(pixels, gfx, player.ammo[kind], 288, y);
        small_number(pixels, gfx, player.max_ammo[kind], 314, y);
    }
}

fn small_number(pixels: &mut [u8], gfx: &Gfx, value: i32, right: i32, y: i32) {
    let name = |d: u8| {
        let mut n = *b"STYSNUM0";
        n[7] = b'0' + d;
        n
    };
    let Some(zero) = gfx.picture(&name(0)) else {
        return;
    };
    let w = zero.width();
    let mut value = value.clamp(0, 999);
    let mut x = right;
    loop {
        x -= w;
        if let Some(d) = gfx.picture(&name((value % 10) as u8)) {
            patch(pixels, &d, x, y);
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
}

/// The pickup and door messages along the top of the view.
pub fn message(pixels: &mut [u8], gfx: &Gfx, player: &Player) {
    if let Some(line) = player.message() {
        text(pixels, gfx, line, 2, 2);
    }
}

const MAP_BACK: u8 = 0;
const WALL: u8 = 176;
const STEP: u8 = 64;
const LEDGE: u8 = 231;
const PLAIN: u8 = 96;
const UNSEEN: u8 = 99;
const ARROW: u8 = 209;
const THING: u8 = 112;

/// The automap, centred on the player, north up. `zoom` is map units per
/// pixel in 16.16.
pub fn automap(pixels: &mut [u8], level: &Level, sim: &Sim, zoom: Fixed, rows: usize, cheat: bool) {
    pixels[..WIDTH * rows].fill(MAP_BACK);
    let p = &sim.player;
    let (cx, cy) = (p.x, p.y);
    let half_w = (WIDTH / 2) as i64;
    let half_h = (rows / 2) as i64;
    let to_screen = |x: Fixed, y: Fixed| -> (i64, i64) {
        let dx = i64::from(x) - i64::from(cx);
        let dy = i64::from(y) - i64::from(cy);
        (half_w + dx / i64::from(zoom.max(1)), half_h - dy / i64::from(zoom.max(1)))
    };
    let mut plot = |x: i64, y: i64, colour: u8| {
        if (0..WIDTH as i64).contains(&x) && (0..rows as i64).contains(&y) {
            pixels[y as usize * WIDTH + x as usize] = colour;
        }
    };
    let reveal = p.allmap || cheat;
    for line in level.lines() {
        if line.flags & NEVER_MAP != 0 && !cheat {
            continue;
        }
        let colour = if !line.seen {
            if !reveal {
                continue;
            }
            UNSEEN
        } else if line.sector[1] == NONE || line.flags & SECRET != 0 {
            WALL
        } else {
            let front = level.sectors()[usize::from(line.sector[0])];
            let back = level.sectors()[usize::from(line.sector[1])];
            if front.floor != back.floor {
                STEP
            } else if front.ceil != back.ceil {
                LEDGE
            } else if cheat {
                PLAIN
            } else {
                continue;
            }
        };
        let a = level.vertex(line.v1);
        let (x1, y1) = to_screen(a.x << 16, a.y << 16);
        let (x2, y2) = to_screen((a.x + line.dx) << 16, (a.y + line.dy) << 16);
        draw_line(&mut plot, x1, y1, x2, y2, colour);
    }
    if cheat {
        for mobj in &sim.world.mobjs[..sim.count] {
            if mobj.state == super::play::State::Free {
                continue;
            }
            let (x, y) = to_screen(mobj.x, mobj.y);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
                plot(x + dx, y + dy, THING);
            }
        }
    }
    // The player's arrow, 16 units each way, pointing along the view.
    let arrow: [(i32, i32, i32, i32); 4] = [(-12, 0, 16, 0), (16, 0, 8, 6), (16, 0, 8, -6), (-12, 0, -16, 5)];
    let scale = (zoom.max(UNIT / 4) / UNIT).max(1) * UNIT;
    for &(ax, ay, bx, by) in &arrow {
        let rotate = |x: i32, y: i32, angle: Angle| -> (Fixed, Fixed) {
            let (c, s) = (cosine(angle), sine(angle));
            let (x, y) = (x * scale, y * scale);
            (cx + mul(x, c) - mul(y, s), cy + mul(x, s) + mul(y, c))
        };
        let (x1, y1) = rotate(ax, ay, p.angle);
        let (x2, y2) = rotate(bx, by, p.angle);
        let (sx1, sy1) = to_screen(x1, y1);
        let (sx2, sy2) = to_screen(x2, y2);
        draw_line(&mut plot, sx1, sy1, sx2, sy2, ARROW);
    }
}

fn draw_line(plot: &mut impl FnMut(i64, i64, u8), mut x1: i64, mut y1: i64, x2: i64, y2: i64, colour: u8) {
    let limit = 4096;
    if x1.abs().max(y1.abs()).max(x2.abs()).max(y2.abs()) > limit * 4 {
        return;
    }
    let dx = (x2 - x1).abs();
    let dy = -(y2 - y1).abs();
    let sx = if x1 < x2 { 1 } else { -1 };
    let sy = if y1 < y2 { 1 } else { -1 };
    let mut err = dx + dy;
    for _ in 0..(dx - dy + 1).min(limit * 8) {
        plot(x1, y1, colour);
        if x1 == x2 && y1 == y2 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x1 += sx;
        }
        if e2 <= dx {
            err += dx;
            y1 += sy;
        }
    }
}

/// Seconds as "m:ss".
pub fn clock(seconds: u32, out: &mut [u8; 8]) -> usize {
    let minutes = (seconds / 60).min(99);
    let secs = seconds % 60;
    let mut n = 0;
    if minutes >= 10 {
        out[n] = b'0' + (minutes / 10) as u8;
        n += 1;
    }
    out[n] = b'0' + (minutes % 10) as u8;
    out[n + 1] = b':';
    out[n + 2] = b'0' + (secs / 10) as u8;
    out[n + 3] = b'0' + (secs % 10) as u8;
    n + 4
}

/// "label  value%" into `out`, returning the length.
pub fn percent_line(label: &[u8], value: i32, total: i32, out: &mut [u8; 32]) -> usize {
    let mut n = 0;
    for &b in label {
        if n < out.len() {
            out[n] = b;
            n += 1;
        }
    }
    let pct = if total <= 0 { 100 } else { (value * 100 / total).clamp(0, 999) };
    let mut digits = [0u8; 3];
    let mut count = 0;
    let mut v = pct;
    loop {
        digits[count] = b'0' + (v % 10) as u8;
        count += 1;
        v /= 10;
        if v == 0 || count == 3 {
            break;
        }
    }
    for i in (0..count).rev() {
        if n < out.len() {
            out[n] = digits[i];
            n += 1;
        }
    }
    if n < out.len() {
        out[n] = b'%';
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times_and_percentages() {
        let mut out = [0u8; 8];
        let n = clock(83, &mut out);
        assert_eq!(&out[..n], b"1:23");
        let n = clock(754, &mut out);
        assert_eq!(&out[..n], b"12:34");
        let mut line = [0u8; 32];
        let n = percent_line(b"KILLS ", 3, 4, &mut line);
        assert_eq!(&line[..n], b"KILLS 75%");
        let n = percent_line(b"SECRET ", 0, 0, &mut line);
        assert_eq!(&line[..n], b"SECRET 100%");
    }

    #[test]
    fn lines_stay_on_screen() {
        let mut buffer = [0u8; 16];
        let mut plot = |x: i64, y: i64, c: u8| {
            if (0..4).contains(&x) && (0..4).contains(&y) {
                buffer[(y * 4 + x) as usize] = c;
            }
        };
        draw_line(&mut plot, -10, 0, 10, 3, 7);
        draw_line(&mut plot, 0, 0, 3, 3, 9);
        assert_eq!(buffer[0], 9);
        assert_eq!(buffer[15], 9);
    }
}
