//! clock: the desktop Clock as a ring-3 program. An anti-aliased dial,
//! the digital time, the date and zone, and three world clocks (fixed
//! offsets, no summer time). Several can run at once; each redraws when
//! the second changes. Escape or the close box ends it.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

const W: u32 = 228;
const H: u32 = 336;
const FACE: u32 = 0xedecea;
const DARK: u32 = 0x2e3436;
const SHADOW: u32 = 0x888a85;
const MUTED: u32 = 0x555753;
const LCD: u32 = 0x2e3436;
const LCD_INK: u32 = 0x8ae234;
const HAND: u32 = 0x24242c;
const RED: u32 = 0xc81e1e;
const WORLD: [(&[u8], i32); 3] = [(b"UTC", 0), (b"London", 0), (b"Tokyo", 9 * 60)];
const DAYS: [&[u8]; 7] = [b"Sun", b"Mon", b"Tue", b"Wed", b"Thu", b"Fri", b"Sat"];
const MONTHS: [&[u8]; 12] = [b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov", b"Dec"];

static mut PIX: [u32; (W * H) as usize] = [0; (W * H) as usize];

struct Civil {
    year: i64,
    month: u32,
    day: u32,
    weekday: usize,
    hour: u32,
    minute: u32,
    second: u32,
}

/// UNIX seconds plus an offset in minutes to a calendar date and time.
fn civil(unix: i64, offset: i32) -> Civil {
    let t = unix + i64::from(offset) * 60;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400) as u32;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Civil {
        year,
        month,
        day,
        weekday: (days + 4).rem_euclid(7) as usize,
        hour: secs / 3600,
        minute: secs / 60 % 60,
        second: secs % 60,
    }
}

/// A tiny byte writer for text lines.
struct Line {
    buf: [u8; 48],
    n: usize,
}

impl Line {
    fn new() -> Self {
        Self { buf: [0; 48], n: 0 }
    }
    fn put(&mut self, s: &[u8]) -> &mut Self {
        for &b in s {
            if self.n < self.buf.len() {
                self.buf[self.n] = b;
                self.n += 1;
            }
        }
        self
    }
    fn num(&mut self, v: i64, width: usize) -> &mut Self {
        let mut d = [0u8; 20];
        let mut k = 0;
        let mut m = v.unsigned_abs();
        loop {
            d[k] = b'0' + (m % 10) as u8;
            k += 1;
            m /= 10;
            if m == 0 {
                break;
            }
        }
        if v < 0 {
            self.put(b"-");
        }
        for _ in k..width {
            self.put(b"0");
        }
        while k > 0 {
            k -= 1;
            self.put(&[d[k]]);
        }
        self
    }
    fn time(&mut self, c: &Civil, hour12: bool, seconds: bool) -> &mut Self {
        if hour12 {
            let h = match c.hour % 12 {
                0 => 12,
                h => h,
            };
            self.num(i64::from(h), 1);
        } else {
            self.num(i64::from(c.hour), 2);
        }
        self.put(b":").num(i64::from(c.minute), 2);
        if seconds {
            self.put(b":").num(i64::from(c.second), 2);
        }
        if hour12 {
            self.put(if c.hour < 12 { b" AM" } else { b" PM" });
        }
        self
    }
    fn text(&self) -> &[u8] {
        &self.buf[..self.n]
    }
}

fn centred(cv: &mut syl::Canvas, y: i32, s: &[u8], color: u32, scale: u32) {
    let w = syl::Canvas::text_width(s, scale) as i32;
    cv.text((W as i32 - w) / 2, y, s, color, scale);
}

fn draw(cv: &mut syl::Canvas, unix: i64, offset: i32, hour12: bool) {
    use core::f32::consts::PI;
    cv.clear(FACE);
    let now = civil(unix, offset);
    let r = 92.0f32;
    let (cx, cy) = (W as f32 / 2.0, 12.0 + r + 6.0);
    // Bezel, rim and dial, each shaded top to bottom.
    cv.disk(cx, cy, r + 6.0, 0xa4a4ac, 0x2e2e36);
    cv.disk(cx, cy, r + 3.0, 0x42424a, 0xdedee4);
    cv.disk(cx, cy, r, 0xfffffc, 0xe0ded4);
    let at = |turn: f32, len: f32| (cx + len * syl::sin(turn * 2.0 * PI), cy - len * syl::cos(turn * 2.0 * PI));
    for step in 0..60 {
        let turn = step as f32 / 60.0;
        if step % 5 == 0 {
            let (a, b) = (at(turn, r - 6.0), at(turn, r * 0.8));
            cv.segment(a.0, a.1, b.0, b.1, if step % 15 == 0 { 3.2 } else { 2.0 }, DARK);
        } else {
            let p = at(turn, r - 6.0);
            cv.disk(p.0, p.1, 1.1, SHADOW, SHADOW);
        }
    }
    let sec = now.second as f32;
    let min = now.minute as f32 + sec / 60.0;
    let hour = (now.hour % 12) as f32 + min / 60.0;
    let h = at(hour / 12.0, r * 0.5);
    cv.segment(cx, cy, h.0, h.1, 5.0, HAND);
    let m = at(min / 60.0, r * 0.76);
    cv.segment(cx, cy, m.0, m.1, 3.4, HAND);
    let (s0, s1) = (at(sec / 60.0 + 0.5, r * 0.18), at(sec / 60.0, r * 0.88));
    cv.segment(s0.0, s0.1, s1.0, s1.1, 1.4, RED);
    cv.disk(cx, cy, 4.5, RED, 0x9a1414);

    // The digital time in an LCD.
    let mut t = Line::new();
    t.time(&now, hour12, true);
    let tw = syl::Canvas::text_width(t.text(), 2) as i32 + 20;
    let ly = (cy + r + 14.0) as i32;
    let lx = (W as i32 - tw) / 2;
    cv.fill_rect(lx - 1, ly - 1, tw as u32 + 2, 36, SHADOW);
    cv.fill_rect(lx, ly, tw as u32, 34, LCD);
    centred(cv, ly + 3, t.text(), LCD_INK, 2);

    // "Tue 1 Dec 2026  UTC+3"
    let mut d = Line::new();
    d.put(DAYS[now.weekday]).put(b" ").num(i64::from(now.day), 1).put(b" ").put(MONTHS[now.month as usize - 1]).put(b" ").num(now.year, 1).put(b"  UTC");
    if offset != 0 {
        d.put(if offset > 0 { b"+" } else { b"-" }).num(i64::from(offset.unsigned_abs() / 60), 1);
        if offset.unsigned_abs() % 60 != 0 {
            d.put(b":").num(i64::from(offset.unsigned_abs() % 60), 2);
        }
    }
    centred(cv, ly + 42, d.text(), MUTED, 1);

    // World clocks.
    let top = ly + 66;
    cv.fill_rect(16, top - 6, W - 32, 1, SHADOW);
    let local_day = (now.year, now.month, now.day);
    for (i, (name, off)) in WORLD.iter().enumerate() {
        let y = top + i as i32 * 19;
        cv.text(24, y, name, DARK, 1);
        let there = civil(unix, *off);
        let mut w = Line::new();
        w.time(&there, hour12, false);
        let day = (there.year, there.month, there.day);
        if day != local_day {
            w.put(if day > local_day { b" +1d" } else { b" -1d" });
        }
        let ww = syl::Canvas::text_width(w.text(), 1) as i32;
        cv.text(W as i32 - 24 - ww, y, w.text(), DARK, 1);
    }
}

fn main(_: syl::Args) -> i32 {
    // SAFETY: the only reference to the pixel buffer.
    let px = unsafe { &mut *core::ptr::addr_of_mut!(PIX) };
    let win = syl::win_create(W, H, b"Clock");
    if win < 0 {
        eprintln!("clock: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut cv = syl::Canvas::new(px, W, H);
    let mut shown = (i64::MIN, i32::MIN, false);
    let mut ev = syl::Event::default();
    loop {
        let state = (syl::time(), syl::tz_offset(), syl::hour12());
        if state != shown {
            draw(&mut cv, state.0, state.1, state.2);
            syl::win_blit(win, cv.px);
            shown = state;
        }
        match syl::win_event_timeout(win, &mut ev, 200) {
            0 => return 0,
            1 if ev.kind == syl::EV_KEY && ev.a == 27 => return 0,
            _ => {}
        }
    }
}
