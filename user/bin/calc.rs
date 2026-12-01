//! calc: the desktop Calculator as a ring-3 program. Integer arithmetic
//! (i64) over an expression: + - * / %, parentheses, unary minus,
//! precedence as in the console's `calc`. The display shows the
//! expression above its result. A digit after a result starts over; an
//! operator carries the result on. Mouse or keyboard: digits, operators,
//! ( ), = or Enter, Backspace, c or Escape clears. Several can run at once.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 236;
const H: u32 = 316;
const FACE: u32 = 0xedecea;
const LCD: u32 = 0x2e3436;
const LCD_INK: u32 = 0x8ae234;
const INK: u32 = 0x2e3436;
const EDGE: u32 = 0x888a85;
const KEYS: [&[u8]; 20] = [
    b"C", b"(", b")", b"<-", b"7", b"8", b"9", b"/", b"4", b"5", b"6", b"*", b"1", b"2", b"3", b"-", b"0", b"%", b"=", b"+",
];
const EXPRESSION: usize = 64;

static mut PIX: [u32; (W * H) as usize] = [0; (W * H) as usize];

/// Precedence climbing, as kernel/console/numbers.rs.
struct Parser<'a>(&'a [u8]);

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.0.first() == Some(&b' ') {
            self.0 = &self.0[1..];
        }
        self.0.first().copied()
    }

    fn expr(&mut self, min: u8, depth: u8) -> Result<i64, &'static str> {
        if depth >= 16 {
            return Err("nested too deeply");
        }
        let mut left = match self.peek() {
            Some(b'(') => {
                self.0 = &self.0[1..];
                let v = self.expr(0, depth + 1)?;
                if self.peek() != Some(b')') {
                    return Err("missing )");
                }
                self.0 = &self.0[1..];
                v
            }
            Some(b'-') => {
                self.0 = &self.0[1..];
                self.expr(7, depth + 1)?.checked_neg().ok_or("overflow")?
            }
            _ => self.number()?,
        };
        while let Some(op) = self.peek() {
            let priority = match op {
                b'+' | b'-' => 4,
                b'*' | b'/' | b'%' => 5,
                _ => break,
            };
            if priority < min {
                break;
            }
            self.0 = &self.0[1..];
            let right = self.expr(priority + 1, depth + 1)?;
            left = match op {
                b'+' => left.checked_add(right),
                b'-' => left.checked_sub(right),
                b'*' => left.checked_mul(right),
                b'/' | b'%' if right == 0 => return Err("division by zero"),
                b'/' => left.checked_div(right),
                _ => left.checked_rem(right),
            }
            .ok_or("overflow")?;
        }
        Ok(left)
    }

    fn number(&mut self) -> Result<i64, &'static str> {
        let mut v = 0i64;
        let mut digits = 0;
        while let Some(&d) = self.0.first().filter(|d| d.is_ascii_digit()) {
            self.0 = &self.0[1..];
            v = v.checked_mul(10).and_then(|v| v.checked_add(i64::from(d - b'0'))).ok_or("overflow")?;
            digits += 1;
        }
        if digits == 0 { Err("expected a number") } else { Ok(v) }
    }
}

fn evaluate(text: &[u8]) -> Result<i64, &'static str> {
    let mut p = Parser(text);
    let v = p.expr(0, 0)?;
    if p.peek().is_some() {
        return Err("unexpected token");
    }
    Ok(v)
}

fn decimal(v: i64, out: &mut [u8; 24]) -> usize {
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
    let mut n = 0;
    if v < 0 {
        out[0] = b'-';
        n = 1;
    }
    while k > 0 {
        k -= 1;
        out[n] = d[k];
        n += 1;
    }
    n
}

struct Calc {
    expression: [u8; EXPRESSION],
    len: usize,
    result: Option<Result<i64, &'static str>>,
}

impl Calc {
    fn append(&mut self, b: u8) {
        if self.len < EXPRESSION {
            self.expression[self.len] = b;
            self.len += 1;
        }
    }

    /// After a result, a digit starts afresh and an operator carries it on.
    fn push(&mut self, b: u8) {
        if let Some(result) = self.result.take() {
            self.len = 0;
            if let (false, Ok(v)) = (b.is_ascii_digit() || b == b'(', result) {
                let mut buf = [0u8; 24];
                let n = decimal(v, &mut buf);
                for &c in &buf[..n] {
                    self.append(c);
                }
            }
        }
        self.append(b);
    }

    fn press(&mut self, label: &[u8]) {
        match label {
            b"C" => {
                self.len = 0;
                self.result = None;
            }
            b"<-" => {
                self.result = None;
                self.len = self.len.saturating_sub(1);
            }
            b"=" if self.len > 0 => self.result = Some(evaluate(&self.expression[..self.len])),
            b"=" => {}
            [b] => self.push(*b),
            _ => {}
        }
    }
}

fn key_rect(i: usize) -> (i32, i32, u32, u32) {
    let (gx, gy, gw, gh) = (10, 76, W - 20, H - 86);
    let (col, row) = ((i % 4) as u32, (i / 4) as u32);
    let w = (gw - 18) / 4;
    let h = (gh - 24) / 5;
    ((gx + col * (w + 6)) as i32, (gy + row * (h + 6)) as i32, w, h)
}

/// Right-aligned, keeping the end of anything too long.
fn right(cv: &mut syl::Canvas, x_end: i32, y: i32, max_w: u32, s: &[u8], color: u32, scale: u32) {
    let cell = syl::FONT_W * scale;
    let fit = (max_w / cell) as usize;
    let tail = &s[s.len().saturating_sub(fit)..];
    let w = syl::Canvas::text_width(tail, scale) as i32;
    cv.text(x_end - w, y, tail, color, scale);
}

fn draw(cv: &mut syl::Canvas, c: &Calc) {
    cv.clear(FACE);
    // The display: expression above, result (or the entry) below.
    cv.fill_rect(10, 10, W - 20, 56, EDGE);
    cv.fill_rect(11, 11, W - 22, 54, LCD);
    let (x_end, inner) = (W as i32 - 18, W - 36);
    let dim = syl::mix(LCD, LCD_INK, 0.6);
    let expression = &c.expression[..c.len];
    let big = |cv: &mut syl::Canvas, s: &[u8], color: u32| {
        let scale = if syl::Canvas::text_width(s, 2) <= inner { 2 } else { 1 };
        right(cv, x_end, 58 - (syl::FONT_H * scale) as i32, inner, s, color, scale);
    };
    match c.result {
        Some(Ok(v)) => {
            right(cv, x_end, 16, inner, expression, dim, 1);
            let mut buf = [0u8; 24];
            let n = decimal(v, &mut buf);
            big(cv, &buf[..n], LCD_INK);
        }
        Some(Err(message)) => {
            right(cv, x_end, 16, inner, expression, dim, 1);
            right(cv, x_end, 42, inner, message.as_bytes(), 0xef2929, 1);
        }
        None => {
            right(cv, x_end, 16, inner, b"integer", syl::mix(LCD, LCD_INK, 0.43), 1);
            big(cv, if expression.is_empty() { b"0" } else { expression }, LCD_INK);
        }
    }
    for (i, &label) in KEYS.iter().enumerate() {
        let (x, y, w, h) = key_rect(i);
        let (top, bottom, ink) = match label {
            b"=" => (0x5a8ad0, 0x3465a4, 0xffffff),
            b"C" | b"<-" => (0xf4e4de, 0xe2cabf, 0x962020),
            [b'0'..=b'9'] => (0xfbfaf8, 0xebe9e4, INK),
            _ => (0xe2e5ee, 0xcdd2de, INK),
        };
        cv.fill_rect(x, y, w, h, EDGE);
        for row in 1..h - 1 {
            let t = row as f32 / h as f32;
            cv.fill_rect(x + 1, y + row as i32, w - 2, 1, syl::mix(top, bottom, t));
        }
        let scale = 2;
        let tw = syl::Canvas::text_width(label, scale) as i32;
        let th = (syl::FONT_H * scale) as i32;
        cv.text(x + (w as i32 - tw) / 2, y + (h as i32 - th) / 2, label, ink, scale);
    }
}

fn hit(x: i32, y: i32) -> Option<usize> {
    (0..KEYS.len()).find(|&i| {
        let (kx, ky, w, h) = key_rect(i);
        x >= kx && y >= ky && x < kx + w as i32 && y < ky + h as i32
    })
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
    let mut cv = syl::Canvas::new(px, W, H);
    let mut c = Calc { expression: [0; EXPRESSION], len: 0, result: None };
    let mut ev = syl::Event::default();
    loop {
        draw(&mut cv, &c);
        syl::win_blit(win, cv.px);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        match ev.kind {
            syl::EV_KEY => match ev.a as u8 {
                k @ (b'0'..=b'9' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')') => c.push(k),
                b'=' | 13 => c.press(b"="),
                8 => c.press(b"<-"),
                27 | b'c' | b'C' => c.press(b"C"),
                _ => {}
            },
            syl::EV_DOWN if ev.c == 1 => {
                if let Some(i) = hit(ev.a, ev.b) {
                    c.press(KEYS[i]);
                }
            }
            _ => {}
        }
    }
}
