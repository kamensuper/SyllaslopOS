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
    digits[..n].reverse();
    let mut cv = syl::Canvas::new(px, W, H);
    // Right-aligned at 3x: 21 x 42 px glyphs.
    let x = (W - 10 - syl::Canvas::text_width(&digits[..n], 3)) as i32;
    cv.text(x, 11, &digits[..n], SCREEN_INK, 3);
    if c.op != 0 && !c.error {
        cv.text(10, 8, &[c.op], SCREEN_INK, 1);
    }
    for (row, keys) in KEYS.iter().enumerate() {
        for (col, &k) in keys.iter().enumerate() {
            let (x, y) = (BX + col as u32 * (BW + GAP), BY + row as u32 * (BW + GAP));
            let (face, ink) = match k {
                b'=' => (EQ_FACE, 0xffffff),
                b'0'..=b'9' => (FACE, INK),
                _ => (OP_FACE, INK),
            };
            cv.fill_rect(x as i32, y as i32, BW, BW, EDGE);
            cv.fill_rect(x as i32 + 1, y as i32 + 1, BW - 2, BW - 2, face);
            cv.text((x + (BW - 14) / 2) as i32, (y + (BW - 28) / 2) as i32, &[k], ink, 2);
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
