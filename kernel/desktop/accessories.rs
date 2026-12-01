//! The small programs: Calculator, Clock, Appearance and About.
use super::apps::Reply;
use super::canvas::{
    self, Painter, Style, Wallpaper, DARK, FACE, HIGHLIGHT, INK, LCD, LCD_INK, MUTED_LIGHT,
    SCHEMES, SHADOW,
};
use crate::console::{self, Line, Theme, Tone, VERSION};
use crate::graphics::{mix, Color, Font, Rect, BODY, SMALL};
use crate::input::Key;
use crate::time::DateTime;

const EXPRESSION: usize = 40;
const KEYS: [&[u8]; 20] = [
    b"C", b"(", b")", b"<-", b"7", b"8", b"9", b"/", b"4", b"5", b"6", b"*", b"1", b"2",
    b"3", b"-", b"0", b"%", b"=", b"+",
];

/// An integer calculator over the console's expression evaluator.
pub struct Calculator {
    expression: [u8; EXPRESSION],
    len: usize,
    result: Option<Result<i64, &'static str>>,
}

impl Calculator {
    pub const fn new() -> Self {
        Self {
            expression: [0; EXPRESSION],
            len: 0,
            result: None,
        }
    }

    pub fn expression(&self) -> &[u8] {
        &self.expression[..self.len]
    }

    pub fn result(&self) -> Option<Result<i64, &'static str>> {
        self.result
    }

    /// Add one byte. After a result, a digit starts afresh and an operator
    /// carries the result on.
    fn push(&mut self, byte: u8) {
        if let Some(result) = self.result.take() {
            self.len = 0;
            let carries = !(byte.is_ascii_digit() || byte == b'(');
            if let (true, Ok(value)) = (carries, result) {
                let text = Line::format(Tone::Text, format_args!("{value}"));
                for &digit in text.bytes() {
                    self.append(digit);
                }
            }
        }
        self.append(byte);
    }

    fn append(&mut self, byte: u8) {
        if self.len < EXPRESSION {
            self.expression[self.len] = byte;
            self.len += 1;
        }
    }

    fn erase(&mut self) {
        self.result = None;
        self.len = self.len.saturating_sub(1);
    }

    fn clear(&mut self) {
        self.result = None;
        self.len = 0;
    }

    fn evaluate(&mut self) {
        if self.len == 0 {
            return;
        }
        let text = core::str::from_utf8(self.expression()).unwrap_or("");
        self.result = Some(console::evaluate(text));
    }

    pub fn press(&mut self, label: &[u8]) {
        match label {
            b"C" => self.clear(),
            b"<-" => self.erase(),
            b"=" => self.evaluate(),
            [byte] => self.push(*byte),
            _ => {}
        }
    }

    pub fn key(&mut self, key: Key) -> Reply {
        match key {
            Key::Char(byte @ (b'0'..=b'9' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')')) => {
                self.push(byte)
            }
            Key::Char(b'=') | Key::Enter => self.evaluate(),
            Key::Backspace => self.erase(),
            Key::Escape | Key::Erase | Key::Copy | Key::Char(b'c' | b'C') => self.clear(),
            _ => return Reply::Ignored,
        }
        Reply::Redraw
    }
}

fn display(content: Rect) -> Rect {
    Rect::new(content.x + 10, content.y + 10, content.w.saturating_sub(20), 56)
}

fn key_rect(content: Rect, index: usize) -> Rect {
    let grid = Rect::new(
        content.x + 10,
        content.y + 76,
        content.w.saturating_sub(20),
        content.h.saturating_sub(86),
    );
    let (col, row) = ((index % 4) as u32, (index / 4) as u32);
    let w = grid.w.saturating_sub(18) / 4;
    let h = grid.h.saturating_sub(24) / 5;
    Rect::new(grid.x + col * (w + 6), grid.y + row * (h + 6), w, h)
}

pub fn calculator_click(calculator: &mut Calculator, content: Rect, x: u32, y: u32) -> Reply {
    match (0..KEYS.len()).find(|&index| key_rect(content, index).contains(x, y)) {
        Some(index) => {
            calculator.press(KEYS[index]);
            Reply::Redraw
        }
        None => Reply::Ignored,
    }
}

/// Right-aligned text, keeping the end of anything too long to fit.
fn right_text(painter: &mut Painter<'_>, area: Rect, text: &[u8], font: &Font, scale: u32, fore: Color, back: Color) {
    let cell = font.w * scale;
    let fit = (area.w / cell.max(1)) as usize;
    let tail = &text[text.len().saturating_sub(fit)..];
    let w = tail.len() as u32 * cell;
    painter.text(
        Rect::new(area.right().saturating_sub(w), area.y, w, font.h * scale),
        tail,
        font,
        scale,
        fore,
        back,
    );
}

pub fn calculator(painter: &mut Painter<'_>, area: Rect, calculator: &Calculator, style: &Style) {
    painter.fill(area, FACE);
    let screen = display(area);
    painter.fill(screen.inset(2), LCD);
    painter.bevel(screen, false);
    let inner = screen.inset(8);
    let expression = calculator.expression();
    let top = Rect::new(inner.x, inner.y, inner.w, SMALL.h);
    let bottom = Rect::new(inner.x, inner.bottom().saturating_sub(BODY.h * 2), inner.w, BODY.h * 2);
    let big = |painter: &mut Painter<'_>, text: &[u8]| {
        let scale = if text.len() as u32 * BODY.w * 2 <= inner.w { 2 } else { 1 };
        let at = Rect::new(bottom.x, bottom.bottom() - BODY.h * scale, bottom.w, BODY.h * scale);
        right_text(painter, at, text, &BODY, scale, LCD_INK, LCD);
    };
    match calculator.result() {
        Some(Ok(value)) => {
            right_text(painter, top, expression, &SMALL, 1, mix(LCD, LCD_INK, 150), LCD);
            let text = Line::format(Tone::Text, format_args!("{value}"));
            big(painter, text.bytes());
        }
        Some(Err(message)) => {
            right_text(painter, top, expression, &SMALL, 1, mix(LCD, LCD_INK, 150), LCD);
            let at = Rect::new(bottom.x, bottom.bottom() - SMALL.h, bottom.w, SMALL.h);
            right_text(painter, at, message.as_bytes(), &SMALL, 1, Color(150, 30, 30), LCD);
        }
        None => {
            right_text(painter, top, b"integer", &SMALL, 1, mix(LCD, LCD_INK, 110), LCD);
            big(painter, if expression.is_empty() { b"0" } else { expression });
        }
    }
    for (index, &label) in KEYS.iter().enumerate() {
        let rect = key_rect(area, index);
        let (face, ink) = match label {
            b"=" => (style.select, style.select_ink),
            b"C" | b"<-" => (Color(234, 214, 206), Color(150, 30, 30)),
            [b'0'..=b'9'] => (Color(242, 240, 236), INK),
            _ => (Color(206, 210, 222), INK),
        };
        painter.button(rect, label, face, ink, false);
    }
}

const SINE: [i32; 60] = [
    0, 107, 213, 316, 416, 512, 602, 685, 761, 828, 887, 935, 974, 1002, 1018, 1024, 1018, 1002,
    974, 935, 887, 828, 761, 685, 602, 512, 416, 316, 213, 107, 0, -107, -213, -316, -416, -512,
    -602, -685, -761, -828, -887, -935, -974, -1002, -1018, -1024, -1018, -1002, -974, -935,
    -887, -828, -761, -685, -602, -512, -416, -316, -213, -107,
];

/// The point `length` from (cx, cy) at `step` sixtieths of a turn
/// clockwise from twelve o'clock.
fn polar(cx: i32, cy: i32, step: u32, length: i32) -> (i32, i32) {
    let sine = SINE[(step % 60) as usize];
    let cosine = SINE[((step + 15) % 60) as usize];
    (cx + sine * length / 1024, cy - cosine * length / 1024)
}

pub fn clock(painter: &mut Painter<'_>, area: Rect, time: Option<DateTime>) {
    painter.fill(area, FACE);
    // Room under the dial: the readout, the date line and three world clocks.
    let r = (area.w.min(area.h.saturating_sub(64 + 68)) / 2).saturating_sub(8) as i32;
    let cx = (area.x + area.w / 2) as i32;
    let cy = (area.y + 12) as i32 + r + 6;
    let top = (area.y + 12) as u32;
    let span = (2 * r + 12) as u32;
    let behind = |_: u32| FACE;
    let bezel = canvas::vertical(top, span, Color(164, 164, 172), Color(46, 46, 54));
    painter.disk(cx, cy, r + 6, &bezel, &behind);
    let rim = canvas::vertical(top, span, Color(66, 66, 74), Color(222, 222, 228));
    painter.disk(cx, cy, r + 3, &rim, &bezel);
    let dial = canvas::vertical(top, span, Color(255, 255, 252), Color(224, 222, 212));
    painter.disk(cx, cy, r, &dial, &rim);
    for step in 0..60u32 {
        if step % 5 == 0 {
            let thick = if step % 15 == 0 { 3 } else { 2 };
            painter.line(polar(cx, cy, step, r - 5), polar(cx, cy, step, r * 4 / 5), thick, DARK);
        } else {
            let (x, y) = polar(cx, cy, step, r - 5);
            painter.point(x, y, SHADOW);
        }
    }
    let hand = Color(36, 36, 44);
    let red = Color(200, 30, 30);
    if let Some(time) = time {
        let hour = u32::from(time.hour % 12) * 5 + u32::from(time.minute) / 12;
        painter.line((cx, cy), polar(cx, cy, hour, r / 2), 4, hand);
        painter.line((cx, cy), polar(cx, cy, u32::from(time.minute), r * 3 / 4), 3, hand);
        let second = u32::from(time.second);
        painter.line(polar(cx, cy, second + 30, r / 6), polar(cx, cy, second, r * 7 / 8), 1, red);
    }
    painter.disk(cx, cy, 4, &|_| red, &dial);

    let hour12 = super::prefs::get().hour12;
    let mut buf = [0u8; 24];
    let mut readout = crate::time::Out::new(&mut buf);
    let _ = match time {
        Some(t) => crate::time::write_time(&mut readout, &t, hour12, true),
        None => core::fmt::Write::write_str(&mut readout, "--:--:--"),
    };
    let y = (cy + r + 14) as u32;
    let width = if hour12 { 140 } else { 108 };
    let lcd = Rect::new((area.x + area.w / 2).saturating_sub(width / 2), y, width, 26);
    painter.fill(lcd.inset(2), LCD);
    painter.bevel(lcd, false);
    let text = readout.text();
    painter.text(canvas::centred(lcd, text, &BODY), text, &BODY, 1, LCD_INK, LCD);
    // The date and the zone, e.g. "Tue 1 Dec 2026  UTC+3" (the long form
    // does not fit the window).
    let mut line_buf = [0u8; 48];
    let mut note = crate::time::Out::new(&mut line_buf);
    if let Some(t) = time {
        let _ = crate::time::write_short_date(&mut note, &t);
        let _ = core::fmt::Write::write_fmt(&mut note, format_args!(" {}", t.year));
        let _ = core::fmt::Write::write_str(&mut note, "  ");
        let _ = crate::time::write_zone(&mut note, t.offset);
    }
    let note = note.text();
    let line = Rect::new(area.x, y + 30, area.w, SMALL.h);
    painter.text(canvas::centred(line, note, &SMALL), note, &SMALL, 1, MUTED_LIGHT, FACE);

    // World clocks, at fixed offsets (no summer time).
    let Some(t) = time else { return };
    let unix = crate::time::unix_of(&t);
    let top = y + 52;
    painter.fill(Rect::new(area.x + 16, top - 4, area.w.saturating_sub(32), 1), SHADOW);
    for (i, (name, offset)) in crate::time::WORLD.iter().enumerate() {
        let there = crate::time::at(unix, *offset);
        let row = Rect::new(area.x + 24, top + i as u32 * 18, area.w.saturating_sub(48), SMALL.h);
        painter.text(row, name.as_bytes(), &SMALL, 1, DARK, FACE);
        let mut buf = [0u8; 32];
        let mut out = crate::time::Out::new(&mut buf);
        let _ = crate::time::write_time(&mut out, &there, hour12, false);
        if (there.year, there.month, there.day) != (t.year, t.month, t.day) {
            let _ = core::fmt::Write::write_str(&mut out, if crate::time::unix_of(&there) >= 0 && (there.year, there.month, there.day) > (t.year, t.month, t.day) { " +1d" } else { " -1d" });
        }
        let text = out.text();
        let w = canvas::text_width(text, &SMALL);
        painter.text(Rect::new(row.right().saturating_sub(w), row.y, w, SMALL.h), text, &SMALL, 1, DARK, FACE);
    }
}

fn scheme_group(content: Rect) -> Rect {
    Rect::new(content.x + 10, content.y + 8, content.w.saturating_sub(20), 112)
}

fn wallpaper_group(content: Rect) -> Rect {
    Rect::new(content.x + 10, content.y + 128, content.w.saturating_sub(20), 252)
}

/// A wallpaper thumbnail: three to a row, 4:3, with its name beneath.
pub fn wallpaper_row(content: Rect, index: usize) -> Rect {
    let group = wallpaper_group(content);
    let (w, h) = (96, 72);
    let gap = group.w.saturating_sub(20 + 3 * w) / 2;
    let (col, line) = ((index % 3) as u32, (index / 3) as u32);
    Rect::new(group.x + 10 + col * (w + gap), group.y + 22 + line * (h + 26), w, h)
}

/// The scaling buttons under the thumbnails.
pub fn scale_button(content: Rect, index: usize) -> Rect {
    let group = wallpaper_group(content);
    let w = (group.w.saturating_sub(20 + 4 * 6)) / 5;
    Rect::new(group.x + 10 + index as u32 * (w + 6), group.bottom() - 32, w, 24)
}

fn row(group: Rect, index: usize) -> Rect {
    Rect::new(group.x + 10, group.y + 20 + index as u32 * 28, group.w.saturating_sub(20), 26)
}

pub fn scheme_row(content: Rect, index: usize) -> Rect {
    row(scheme_group(content), index)
}


/// One radio row: the button, a sunken swatch (returned for the caller to
/// fill) and the name.
fn option(painter: &mut Painter<'_>, rect: Rect, chosen: bool, name: &[u8], style: &Style) -> Rect {
    let back = if chosen { mix(FACE, style.select, 44) } else { FACE };
    if chosen {
        painter.fill(rect, back);
    }
    painter.radio(rect.x as i32 + 10, (rect.y + rect.h / 2) as i32, chosen, back);
    let swatch = Rect::new(rect.x + 26, rect.y + 4, 84, rect.h - 8);
    painter.edges(
        Rect::new(swatch.x - 1, swatch.y - 1, swatch.w + 2, swatch.h + 2),
        SHADOW,
        HIGHLIGHT,
    );
    painter.text(
        Rect::new(rect.x + 122, rect.y + (rect.h - SMALL.h) / 2, rect.w.saturating_sub(126), SMALL.h),
        name,
        &SMALL,
        1,
        INK,
        back,
    );
    swatch
}

/// Appearance's page tabs: Theme, Customize and Date & Time.
pub fn appearance_tab(content: Rect, page: u8) -> Rect {
    Rect::new(content.x + 10 + page as u32 * 100, content.y + 6, 96, 24)
}

pub fn appearance_body(content: Rect) -> Rect {
    Rect::new(content.x, content.y + 34, content.w, content.h.saturating_sub(34))
}

pub fn appearance_tabs(painter: &mut Painter<'_>, content: Rect, page: u8, style: &Style) {
    painter.fill(Rect::new(content.x, content.y, content.w, 34), FACE);
    painter.fill(Rect::new(content.x, content.y + 33, content.w, 1), SHADOW);
    for (i, label) in [&b"Theme"[..], b"Customize", b"Date & Time"].iter().enumerate() {
        let on = page as usize == i;
        let face = if on { style.select } else { FACE };
        let ink = if on { style.select_ink } else { INK };
        painter.button(appearance_tab(content, i as u8), label, face, ink, on);
    }
}

pub fn appearance(painter: &mut Painter<'_>, area: Rect, theme: Theme, wallpaper: Wallpaper, style: &Style) {
    painter.fill(area, FACE);
    painter.group(scheme_group(area), b"Window scheme");
    for (index, &scheme) in SCHEMES.iter().enumerate() {
        let look = Style::new(scheme);
        let swatch = option(painter, scheme_row(area, index), scheme == theme, Style::name(scheme).as_bytes(), style);
        painter.gradient(swatch, look.title_top, look.title_bottom);
        let back = |y: u32| canvas::shade(swatch, look.title_top, look.title_bottom, y);
        painter.label(
            Rect::new(swatch.x + 6, swatch.y + 1, swatch.w - 8, SMALL.h),
            b"Title",
            &SMALL,
            look.title_ink,
            look.title_shadow,
            true,
            &back,
        );
    }
    painter.group(wallpaper_group(area), b"Desktop background");
    let prefs = super::prefs::get();
    for (index, &choice) in Wallpaper::ALL.iter().enumerate() {
        let thumb = wallpaper_row(area, index);
        let chosen = choice == wallpaper && !prefs.custom_wall;
        let ring = Rect::new(thumb.x - 3, thumb.y - 3, thumb.w + 6, thumb.h + 6);
        if chosen {
            painter.border(ring, 2, style.select);
        }
        painter.edges(Rect::new(thumb.x - 1, thumb.y - 1, thumb.w + 2, thumb.h + 2), SHADOW, HIGHLIGHT);
        let mut line = [Color(0, 0, 0); 160];
        let n = (thumb.w as usize).min(line.len());
        for dy in 0..thumb.h {
            if let Some(photo) = choice.photo() {
                let sy = dy * photo.height() / thumb.h;
                for (dx, px) in line[..n].iter_mut().enumerate() {
                    *px = photo.pixel(dx as u32 * photo.width() / thumb.w, sy);
                }
            } else {
                let c = choice.base((dy * 255 / thumb.h.saturating_sub(1).max(1)) as u8);
                line[..n].iter_mut().for_each(|px| *px = c);
            }
            painter.pixels(thumb.x, thumb.y + dy, &line[..n]);
        }
        let name = choice.name().as_bytes();
        let caption = Rect::new(thumb.x - 4, thumb.bottom() + 4, thumb.w + 8, SMALL.h);
        let ink = if chosen { INK } else { MUTED_LIGHT };
        painter.text(canvas::centred(caption, name, &SMALL), name, &SMALL, 1, ink, FACE);
    }
    for (index, scale) in super::photo::Scale::ALL.iter().enumerate() {
        let on = prefs.scale as usize == index;
        let face = if on { style.select } else { FACE };
        let ink = if on { style.select_ink } else { INK };
        painter.button(scale_button(area, index), scale.name().as_bytes(), face, ink, on);
    }
    let tip = b"Tip: Terminal's theme command works too.";
    painter.text(
        Rect::new(area.x + 12, area.y + 388, area.w.saturating_sub(24), SMALL.h),
        tip,
        &SMALL,
        1,
        MUTED_LIGHT,
        FACE,
    );
}

pub fn ok_button(content: Rect) -> Rect {
    Rect::new(
        content.right().saturating_sub(96),
        content.bottom().saturating_sub(38),
        84,
        28,
    )
}

pub fn about(painter: &mut Painter<'_>, area: Rect, style: &Style) {
    painter.fill(area, FACE);
    let behind = |_: u32| FACE;
    canvas::emblem(painter, (area.x + 56) as i32, (area.y + 50) as i32, 26, &behind);
    for dx in 0..2 {
        painter.text(
            Rect::new(area.x + 112 + dx, area.y + 14, 9 * BODY.w * 2, BODY.h * 2),
            b"Syllaslop",
            &BODY,
            2,
            INK,
            FACE,
        );
    }
    painter.text(
        Rect::new(area.x + 114, area.y + 54, 200, SMALL.h),
        b"Desktop Edition",
        &SMALL,
        1,
        style.deep,
        FACE,
    );
    painter.separator(area.x + 12, area.y + 86, area.w.saturating_sub(24));
    let version = Line::format(Tone::Text, format_args!("Syllaslop Desktop with slc {VERSION}"));
    let lines: [&[u8]; 5] = [
        version.bytes(),
        b"A windowed desktop for SyllaslopOS, after",
        b"Syllable, AtheOS and BeOS. Written in Rust,",
        b"with no heap: every buffer has a fixed size.",
        b"Glyphs derived from DejaVu Sans Mono.",
    ];
    for (number, text) in lines.iter().enumerate() {
        painter.text(
            Rect::new(area.x + 20, area.y + 98 + number as u32 * 20, area.w.saturating_sub(40), SMALL.h),
            text,
            &SMALL,
            1,
            if number == 0 { INK } else { MUTED_LIGHT },
            FACE,
        );
    }
    painter.button(ok_button(area), b"OK", FACE, INK, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calculator_reuses_the_console_evaluator() {
        let mut calc = Calculator::new();
        for label in [b"7".as_slice(), b"*", b"6", b"="] {
            calc.press(label);
        }
        assert_eq!(calc.result(), Some(Ok(42)));
        calc.press(b"+");
        calc.press(b"8");
        calc.press(b"=");
        assert_eq!(calc.result(), Some(Ok(50)));
        calc.press(b"9");
        assert_eq!(calc.expression(), b"9");
        assert_eq!(calc.key(Key::Char(b'/')), Reply::Redraw);
        calc.key(Key::Char(b'0'));
        calc.key(Key::Enter);
        assert_eq!(calc.result(), Some(Err("division by zero")));
        calc.key(Key::Escape);
        assert!(calc.expression().is_empty() && calc.result().is_none());
        assert_eq!(calc.key(Key::Char(b'x')), Reply::Ignored);
    }

    #[test]
    fn calculator_keys_tile_the_window_and_take_clicks() {
        let content = Rect::new(0, 0, 228, 286);
        for index in 0..KEYS.len() {
            let rect = key_rect(content, index);
            assert!(!rect.is_empty());
            assert_eq!(rect.intersect(content), rect);
            if index + 1 < KEYS.len() {
                assert!(!rect.intersects(key_rect(content, index + 1)));
            }
        }
        let seven = key_rect(content, 4);
        let mut calc = Calculator::new();
        assert_eq!(calculator_click(&mut calc, content, seven.x + 2, seven.y + 2), Reply::Redraw);
        assert_eq!(calc.expression(), b"7");
    }

    #[test]
    fn clock_hands_point_around_the_dial() {
        assert_eq!(polar(0, 0, 0, 100), (0, -100));
        assert_eq!(polar(0, 0, 15, 100), (100, 0));
        assert_eq!(polar(0, 0, 30, 100), (0, 100));
        assert_eq!(polar(0, 0, 45, 100), (-100, 0));
    }

    #[test]
    fn appearance_rows_fit_their_groups() {
        let content = Rect::new(0, 0, 372, 286);
        for index in 0..3 {
            let scheme = scheme_row(content, index);
            let wallpaper = wallpaper_row(content, index);
            assert_eq!(scheme.intersect(scheme_group(content)), scheme);
            assert_eq!(wallpaper.intersect(wallpaper_group(content)), wallpaper);
        }
        assert!(ok_button(content).right() <= content.right());
    }
}
