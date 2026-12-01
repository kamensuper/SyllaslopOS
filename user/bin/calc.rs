//! calc: a four-function calculator in its own window - the first ring-3
//! program with a GUI. Integer arithmetic (i64), up to 9 digits; "E" on
//! overflow or division by zero. Mouse or keyboard (digits, + - * /,
//! = or Enter, c or Escape, Backspace).
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 232;
const H: u32 = 300;
static mut PIX: [u32; (W * H) as usize] = [0; (W * H) as usize];

const BG: u32 = 0xd3d7cf;
const FACE: u32 = 0xeeeeec;
const OP_FACE: u32 = 0xdcdfd9;
const EQ_FACE: u32 = 0x3465a4;
const EDGE: u32 = 0x888a85;
const INK: u32 = 0x2e3436;
const SCREEN: u32 = 0x2e3436;
const SCREEN_INK: u32 = 0x8ae234;

const KEYS: [[u8; 4]; 4] = [*b"789/", *b"456*", *b"123-", *b"C0=+"];
const BX: u32 = 4;
const BY: u32 = 68;
const BW: u32 = 53;
const GAP: u32 = 4;

/// 5 x 7 glyphs, a row per byte, bit 4 on the left.
fn glyph(c: u8) -> [u8; 7] {
    match c {
        b'0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        b'1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        b'2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        b'3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        b'4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        b'5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        b'6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        b'7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        b'9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        b'+' => [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
        b'-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        b'*' => [0x00, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x00],
        b'/' => [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00],
        b'=' => [0x00, 0x00, 0x1f, 0x00, 0x1f, 0x00, 0x00],
        b'C' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        b'E' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        _ => [0; 7],
    }
}

fn text(px: &mut [u32], c: u8, x: u32, y: u32, scale: u32, ink: u32) {
    for (row, bits) in glyph(c).iter().enumerate() {
        for col in 0..5 {
            if bits & (0x10 >> col) != 0 {
                syl::fill(px, W, x + col * scale, y + row as u32 * scale, scale, scale, ink);
            }
        }
    }
}

struct Calc {
    acc: i64,
    cur: i64,
    op: u8,
    entering: bool,
    error: bool,
}

impl Calc {
    fn apply(&mut self) {
        let r = match self.op {
            b'+' => self.acc.checked_add(self.cur),
            b'-' => self.acc.checked_sub(self.cur),
            b'*' => self.acc.checked_mul(self.cur),
            b'/' => self.acc.checked_div(self.cur),
            _ => Some(self.cur),
        };
        match r.filter(|v| v.unsigned_abs() < 1_000_000_000) {
            Some(v) => self.acc = v,
            None => self.error = true,
        }
    }

    fn press(&mut self, k: u8) {
        if k == b'C' {
            *self = Calc { acc: 0, cur: 0, op: 0, entering: false, error: false };
            return;
        }
        if self.error {
            return;
        }
        match k {
            b'0'..=b'9' => {
                let d = i64::from(k - b'0');
                if !self.entering {
                    self.cur = 0;
                    self.entering = true;
                }
                if self.cur.unsigned_abs() < 100_000_000 {
                    self.cur = self.cur * 10 + d;
                }
            }
            8 => self.cur /= 10,
            b'+' | b'-' | b'*' | b'/' => {
                if self.entering || self.op == 0 {
                    self.apply();
                }
                self.op = k;
                self.entering = false;
                self.cur = self.acc;
            }
            b'=' => {
                self.apply();
                self.op = 0;
                self.entering = false;
                self.cur = self.acc;
            }
            _ => {}
        }
    }

    fn shown(&self) -> i64 {
        if self.entering { self.cur } else { self.acc }
    }
}

fn draw(px: &mut [u32], c: &Calc) {
    px.fill(BG);
    syl::fill(px, W, 4, 4, W - 8, 56, SCREEN);
    let mut digits = [0u8; 12];
    let mut n = 0;
    if c.error {
        digits[0] = b'E';
        n = 1;
    } else {
        let v = c.shown();
        let mut m = v.unsigned_abs();
        loop {
            digits[n] = b'0' + (m % 10) as u8;
            n += 1;
            m /= 10;
            if m == 0 {
                break;
            }
        }
        if v < 0 {
            digits[n] = b'-';
            n += 1;
        }
    }
    // Right-aligned, 4x scale: 20 px glyphs, 24 px apart.
    for i in 0..n {
        let x = W - 8 - 24 * (i as u32 + 1) + 4;
        text(px, digits[i], x, 18, 4, SCREEN_INK);
    }
    if c.op != 0 && !c.error {
        text(px, c.op, 12, 10, 2, SCREEN_INK);
    }
    for (row, keys) in KEYS.iter().enumerate() {
        for (col, &k) in keys.iter().enumerate() {
            let (x, y) = (BX + col as u32 * (BW + GAP), BY + row as u32 * (BW + GAP));
            let (face, ink) = match k {
                b'=' => (EQ_FACE, 0xffffff),
                b'0'..=b'9' => (FACE, INK),
                _ => (OP_FACE, INK),
            };
            syl::fill(px, W, x, y, BW, BW, EDGE);
            syl::fill(px, W, x + 1, y + 1, BW - 2, BW - 2, face);
            text(px, k, x + (BW - 15) / 2, y + (BW - 21) / 2, 3, ink);
        }
    }
}

fn hit(x: i32, y: i32) -> Option<u8> {
    for (row, keys) in KEYS.iter().enumerate() {
        for (col, &k) in keys.iter().enumerate() {
            let (bx, by) = ((BX + col as u32 * (BW + GAP)) as i32, (BY + row as u32 * (BW + GAP)) as i32);
            if x >= bx && y >= by && x < bx + BW as i32 && y < by + BW as i32 {
                return Some(k);
            }
        }
    }
    None
}

fn main(_: syl::Args) -> i32 {
    // SAFETY: the only reference to the pixel buffer.
    let px = unsafe { &mut *core::ptr::addr_of_mut!(PIX) };
    let win = syl::win_create(W, H, b"Calculator");
    if win < 0 {
        eprintln!("calc: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut c = Calc { acc: 0, cur: 0, op: 0, entering: false, error: false };
    let mut ev = syl::Event::default();
    loop {
        draw(px, &c);
        syl::win_blit(win, px);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        let key = match ev.kind {
            syl::EV_KEY => match ev.a as u8 {
                13 => Some(b'='),
                27 | b'c' => Some(b'C'),
                k => Some(k),
            },
            syl::EV_DOWN => hit(ev.a, ev.b),
            _ => None,
        };
        if let Some(k) = key {
            c.press(k);
        }
    }
}
