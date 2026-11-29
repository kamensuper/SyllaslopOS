//! Drawing for the desktop: a `Surface` the framebuffer implements, a
//! `Painter` that confines every write to the current damage, the shared
//! palette, the backdrop and the pointer.
use super::dock;
use crate::console::{Theme, Tone};
use crate::graphics::{mix, Color, Font, Framebuffer, Ink, Rect, BODY};

pub const INK: Color = Color(24, 24, 32);
pub const LIGHT: Color = Color(229, 229, 237);
pub const MUTED_DARK: Color = Color(151, 151, 171);
pub const MUTED_LIGHT: Color = Color(104, 106, 120);
pub const GHOST: Color = Color(112, 110, 134);
pub const TERM_BACK: Color = Color(14, 15, 20);
pub const FIELD: Color = Color(28, 29, 38);
pub const FACE: Color = Color(226, 227, 233);
pub const PAPER: Color = Color(246, 246, 249);
pub const TAB_FACE: Color = Color(204, 206, 216);
pub const EDGE: Color = Color(150, 152, 166);

const SKY_TOP: Color = Color(52, 72, 116);
const SKY_BOTTOM: Color = Color(16, 22, 40);
const MARK: Color = Color(98, 114, 156);
const ARROW_LINE: Color = Color(12, 12, 16);
const ARROW_FILL: Color = Color(250, 250, 252);

/// Where pixels go. The framebuffer is the real one; tests record writes.
pub trait Surface {
    fn fill_rect(&mut self, rect: Rect, color: Color);
    /// Lay text out in `rect` and write only inside `clip`.
    fn draw_text(&mut self, rect: Rect, clip: Rect, text: &[u8], font: &Font, scale: u32, ink: Ink);
    fn plot(&mut self, x: u32, y: u32, color: Color);
}

impl Surface for Framebuffer {
    fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill(rect, color);
    }

    fn draw_text(&mut self, rect: Rect, clip: Rect, text: &[u8], font: &Font, scale: u32, ink: Ink) {
        self.text_clipped(rect, clip, text, font, scale, ink);
    }

    fn plot(&mut self, x: u32, y: u32, color: Color) {
        self.pixel(x, y, color);
    }
}

/// Draws onto a surface without ever leaving `clip`.
pub struct Painter<'a> {
    surface: &'a mut dyn Surface,
    pub clip: Rect,
}

impl<'a> Painter<'a> {
    pub fn new(surface: &'a mut dyn Surface, clip: Rect) -> Self {
        Self { surface, clip }
    }

    /// A painter confined to the part of `rect` inside the current clip.
    pub fn clipped(&mut self, rect: Rect) -> Painter<'_> {
        Painter {
            surface: &mut *self.surface,
            clip: self.clip.intersect(rect),
        }
    }

    pub fn visible(&self, rect: Rect) -> bool {
        self.clip.intersects(rect)
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        let rect = rect.intersect(self.clip);
        if !rect.is_empty() {
            self.surface.fill_rect(rect, color);
        }
    }

    /// A one-pixel frame just inside `rect`.
    pub fn outline(&mut self, rect: Rect, color: Color) {
        self.fill(Rect::new(rect.x, rect.y, rect.w, 1), color);
        self.fill(Rect::new(rect.x, rect.bottom().saturating_sub(1), rect.w, 1), color);
        self.fill(Rect::new(rect.x, rect.y, 1, rect.h), color);
        self.fill(Rect::new(rect.right().saturating_sub(1), rect.y, 1, rect.h), color);
    }

    pub fn text(&mut self, rect: Rect, text: &[u8], font: &Font, scale: u32, fore: Color, back: Color) {
        if self.visible(rect) {
            self.surface
                .draw_text(rect, self.clip, text, font, scale, Ink { fore, back });
        }
    }

    pub fn plot(&mut self, x: u32, y: u32, color: Color) {
        if self.clip.contains(x, y) {
            self.surface.plot(x, y, color);
        }
    }
}

/// The theme accent for title bars and selections, and a deep variant
/// that reads on light faces.
#[derive(Clone, Copy)]
pub struct Style {
    pub accent: Color,
    pub deep: Color,
}

impl Style {
    pub fn new(theme: Theme) -> Self {
        match theme {
            Theme::Graphite => Self {
                accent: Color(193, 181, 237),
                deep: Color(84, 70, 160),
            },
            Theme::Ember => Self {
                accent: Color(239, 177, 148),
                deep: Color(168, 78, 44),
            },
            Theme::Mono => Self {
                accent: Color(214, 214, 222),
                deep: Color(44, 44, 52),
            },
        }
    }
}

pub fn on_dark(tone: Tone, style: &Style) -> Color {
    match tone {
        Tone::Text => LIGHT,
        Tone::Muted => MUTED_DARK,
        Tone::Accent => style.accent,
        Tone::Success => Color(164, 202, 177),
        Tone::Error => Color(229, 163, 170),
    }
}

pub fn on_light(tone: Tone, style: &Style) -> Color {
    match tone {
        Tone::Text => INK,
        Tone::Muted => MUTED_LIGHT,
        Tone::Accent => style.deep,
        Tone::Success => Color(36, 112, 72),
        Tone::Error => Color(170, 48, 60),
    }
}

/// The desktop behind the windows: a vertical gradient and a wordmark.
pub fn backdrop(painter: &mut Painter<'_>, screen: Rect) {
    let top = dock::HEIGHT;
    let span = screen.h.saturating_sub(top).max(1);
    let clip = painter.clip;
    for y in clip.y.max(top)..clip.bottom() {
        let level = ((y - top) * 255 / span).min(255) as u8;
        painter.fill(Rect::new(clip.x, y, clip.w, 1), mix(SKY_TOP, SKY_BOTTOM, level));
    }
    let mark = Rect::new(
        screen.w.saturating_sub(196),
        screen.h.saturating_sub(60),
        162,
        BODY.h * 2,
    );
    if painter.visible(mark) {
        let back = mix(SKY_TOP, SKY_BOTTOM, 240);
        painter.text(Rect::new(mark.x, mark.y, 90, mark.h), b"sylla", &BODY, 2, MARK, back);
        painter.text(
            Rect::new(mark.x + 90, mark.y, 72, mark.h),
            b"slop",
            &BODY,
            2,
            mix(MARK, LIGHT, 90),
            back,
        );
    }
}

/// The pointer: X is the outline, o the fill, . transparent.
const ARROW: [&[u8; 12]; 19] = [
    b"X...........",
    b"XX..........",
    b"XoX.........",
    b"XooX........",
    b"XoooX.......",
    b"XooooX......",
    b"XoooooX.....",
    b"XooooooX....",
    b"XoooooooX...",
    b"XooooooooX..",
    b"XoooooooooX.",
    b"XooooooXXXXX",
    b"XoooXooX....",
    b"XooXXooX....",
    b"XoX..XooX...",
    b"XX...XooX...",
    b"X.....XooX..",
    b"......XooX..",
    b".......XX...",
];

pub const fn cursor_rect(x: u32, y: u32) -> Rect {
    Rect::new(x, y, 12, 19)
}

pub fn cursor(painter: &mut Painter<'_>, (x, y): (u32, u32)) {
    if !painter.visible(cursor_rect(x, y)) {
        return;
    }
    for (row, line) in ARROW.iter().enumerate() {
        for (column, &cell) in line.iter().enumerate() {
            let color = match cell {
                b'X' => ARROW_LINE,
                b'o' => ARROW_FILL,
                _ => continue,
            };
            painter.plot(x + column as u32, y + row as u32, color);
        }
    }
}
