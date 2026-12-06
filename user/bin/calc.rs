//! calc: the desktop Calculator as a ring-3 program. Integer arithmetic
//! (i64) over an expression: + - * / %, parentheses, unary minus,
//! precedence as in the console's `calc`. The display shows the
//! expression above its result. A digit after a result starts over; an
//! operator carries the result on. Mouse or keyboard: digits, operators,
//! ( ), = or Enter, Backspace, c or Escape clears. Several can run at once.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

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

fn key_rect(i: usize, cw: u32, ch: u32) -> (i32, i32, u32, u32) {
    let lcd_h = (ch / 5).clamp(56, 110);
    let (gx, gy, gw, gh) = (10, lcd_h + 20, cw.saturating_sub(20).max(80), ch.saturating_sub(lcd_h + 30).max(80));
    let (col, row) = ((i % 4) as u32, (i / 4) as u32);
    let w = (gw.saturating_sub(18)) / 4;
    let h = (gh.saturating_sub(24)) / 5;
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

fn draw(cv: &mut syl::Canvas, cw: u32, ch: u32, c: &Calc) {
    cv.clear(FACE);
    let lcd_h = (ch / 5).clamp(56, 110);
    // The display: expression above, result (or the entry) below.
    cv.fill_rect(10, 10, cw.saturating_sub(20), lcd_h, EDGE);
    cv.fill_rect(11, 11, cw.saturating_sub(22), lcd_h.saturating_sub(2), LCD);
    let (x_end, inner) = (cw as i32 - 18, cw.saturating_sub(36).max(32));
    let dim = syl::mix(LCD, LCD_INK, 0.6);
    let expression = &c.expression[..c.len];
    let max_scale = if lcd_h >= 84 { 3 } else { 2 };
    let big = |cv: &mut syl::Canvas, s: &[u8], color: u32| {
        let mut scale = max_scale;
        while scale > 1 && syl::Canvas::text_width(s, scale) > inner {
            scale -= 1;
        }
        right(cv, x_end, (10 + lcd_h) as i32 - 8 - (syl::FONT_H * scale) as i32, inner, s, color, scale);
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
        let (x, y, w, h) = key_rect(i, cw, ch);
        let (top, bottom, ink) = match label {
            b"=" => (0x5a8ad0, 0x3465a4, 0xffffff),
            b"C" | b"<-" => (0xf4e4de, 0xe2cabf, 0x962020),
            [b'0'..=b'9'] => (0xfbfaf8, 0xebe9e4, INK),
            _ => (0xe2e5ee, 0xcdd2de, INK),
        };
        cv.fill_rect(x, y, w, h, EDGE);
        for row in 1..h.saturating_sub(1) {
            let t = row as f32 / h as f32;
            cv.fill_rect(x + 1, y + row as i32, w.saturating_sub(2), 1, syl::mix(top, bottom, t));
        }
        let scale = if h >= 72 && w >= 90 { 3 } else { 2 };
        let tw = syl::Canvas::text_width(label, scale) as i32;
        let th = (syl::FONT_H * scale) as i32;
        cv.text(x + (w as i32 - tw) / 2, y + (h as i32 - th) / 2, label, ink, scale);
    }
}

fn hit(x: i32, y: i32, cw: u32, ch: u32) -> Option<usize> {
    (0..KEYS.len()).find(|&i| {
        let (kx, ky, w, h) = key_rect(i, cw, ch);
        x >= kx && y >= ky && x < kx + w as i32 && y < ky + h as i32
    })
}

fn main(_: syl::Args) -> i32 {
    let base = (syl::brk(0) + 15) & !15;
    let mut w = W;
    let mut h = H;
    let mut cap = (w * h) as u64;
    if syl::brk(base + cap * 4) < base + cap * 4 {
        eprintln!("calc: out of memory");
        return 1;
    }
    let win = syl::win_create(w, h, b"Calculator");
    if win < 0 {
        eprintln!("calc: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut c = Calc { expression: [0; EXPRESSION], len: 0, result: None };
    let mut ev = syl::Event::default();
    loop {
        let len = (w * h) as usize;
        // SAFETY: `base` has at least `cap * 4 >= len * 4` bytes from `brk`.
        let px = unsafe { core::slice::from_raw_parts_mut(base as *mut u32, len) };
        {
            let mut cv = syl::Canvas::new(px, w, h);
            draw(&mut cv, w, h, &c);
        }
        syl::win_blit_size(win, px, w, h);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        match ev.kind {
            syl::EV_RESIZE => {
                let nw = (ev.a.max(160) as u32).min(1024);
                let nh = (ev.b.max(180) as u32).min(768);
                let need = u64::from(nw) * u64::from(nh);
                if need <= cap || syl::brk(base + need * 4) >= base + need * 4 {
                    cap = cap.max(need);
                    w = nw;
                    h = nh;
                }
            }
            syl::EV_KEY => match ev.a as u8 {
                k @ (b'0'..=b'9' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')') => c.push(k),
                b'=' | 13 => c.press(b"="),
                8 => c.press(b"<-"),
                27 | b'c' | b'C' => c.press(b"C"),
                _ => {}
            },
            syl::EV_DOWN if ev.c == 1 => {
                if let Some(i) = hit(ev.a, ev.b, w, h) {
                    c.press(KEYS[i]);
                }
            }
            _ => {}
        }
    }
}
