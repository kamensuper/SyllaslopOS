//! Drawing for the desktop. A `Surface` is where pixels go (the
//! framebuffer, or a recorder in tests) and a `Painter` confines every
//! write to the current damage. On top sit the classic grey widget kit
//! (bevels, buttons, gradients, discs, rings and lines), the window
//! schemes, the wallpapers, the Syllaslop emblem and the pointer.
use super::dock;
use super::theme;
use crate::console::{Theme, Tone};
use crate::graphics::{mix, Color, Font, Framebuffer, Ink, Rect, SMALL};

// The widget kit takes its colours from the design tokens in theme.rs, so
// programs, frames and the Dock share one palette.
pub const FACE: Color = Color(234, 230, 222);
pub const FACE_DARK: Color = Color(218, 213, 204);
pub const HIGHLIGHT: Color = Color(255, 255, 255);
pub const LIGHT_EDGE: Color = Color(246, 244, 239);
pub const SHADOW: Color = theme::SOFT_LINE;
pub const DARK: Color = theme::LINE;
pub const INK: Color = theme::INK;
pub const MUTED_LIGHT: Color = Color(98, 98, 106);
pub const PAPER: Color = Color(255, 255, 255);
pub const WHITE: Color = Color(255, 255, 255);
pub const LCD: Color = Color(198, 216, 176);
pub const LCD_INK: Color = Color(30, 44, 26);

pub const LIGHT: Color = Color(229, 229, 237);
pub const MUTED_DARK: Color = Color(151, 151, 171);
pub const GHOST: Color = Color(112, 110, 134);
pub const TERM_BACK: Color = Color(10, 12, 18);
pub const FIELD: Color = Color(28, 30, 40);

const ARROW_LINE: Color = Color(0, 0, 0);
const ARROW_FILL: Color = Color(255, 255, 255);
const RING: Color = Color(255, 204, 84);

/// Where pixels go. The framebuffer is the real one; tests record writes.
pub trait Surface {
    fn fill_rect(&mut self, rect: Rect, color: Color);
    /// Lay text out in `rect` and write only inside `clip`.
    fn draw_text(&mut self, rect: Rect, clip: Rect, text: &[u8], font: &Font, scale: u32, ink: Ink);
    fn plot(&mut self, x: u32, y: u32, color: Color);
    /// A run of pixels along row `y` from column `x`.
    fn span(&mut self, x: u32, y: u32, colors: &[Color]) {
        for (i, &color) in colors.iter().enumerate() {
            self.plot(x + i as u32, y, color);
        }
    }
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

    fn span(&mut self, x: u32, y: u32, colors: &[Color]) {
        self.row(x, y, colors);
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

    /// A run of pixels starting at (x, y), cut to the clip.
    pub fn pixels(&mut self, x: u32, y: u32, colors: &[Color]) {
        let clip = self.clip;
        if y < clip.y || y >= clip.bottom() {
            return;
        }
        let start = x.max(clip.x);
        let end = (x + colors.len() as u32).min(clip.right());
        if start < end {
            let skip = (start - x) as usize;
            self.surface
                .span(start, y, &colors[skip..skip + (end - start) as usize]);
        }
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

    /// One-pixel edges: `light` on the top and left, `dark` on the bottom
    /// and right.
    pub fn edges(&mut self, rect: Rect, light: Color, dark: Color) {
        if rect.w < 2 || rect.h < 2 {
            return;
        }
        let right = rect.right() - 1;
        let bottom = rect.bottom() - 1;
        self.fill(Rect::new(rect.x, rect.y, rect.w - 1, 1), light);
        self.fill(Rect::new(rect.x, rect.y, 1, rect.h - 1), light);
        self.fill(Rect::new(rect.x, bottom, rect.w, 1), dark);
        self.fill(Rect::new(right, rect.y, 1, rect.h), dark);
    }

    /// The classic two-pixel bevel, raised or sunken, just inside `rect`.
    pub fn bevel(&mut self, rect: Rect, raised: bool) {
        if raised {
            self.edges(rect, HIGHLIGHT, DARK);
            self.edges(rect.inset(1), LIGHT_EDGE, SHADOW);
        } else {
            self.edges(rect, SHADOW, HIGHLIGHT);
            self.edges(rect.inset(1), DARK, LIGHT_EDGE);
        }
    }

    /// An etched groove around `rect`, as group boxes use.
    pub fn etch(&mut self, rect: Rect) {
        let w = rect.w.saturating_sub(1);
        let h = rect.h.saturating_sub(1);
        self.outline(Rect::new(rect.x, rect.y, w, h), SHADOW);
        self.outline(Rect::new(rect.x + 1, rect.y + 1, w, h), HIGHLIGHT);
    }

    /// An etched horizontal rule.
    pub fn separator(&mut self, x: u32, y: u32, w: u32) {
        self.fill(Rect::new(x, y, w, 1), SHADOW);
        self.fill(Rect::new(x, y + 1, w, 1), HIGHLIGHT);
    }

    /// Fill the band between `rect` and `rect.inset(width)`.
    pub fn border(&mut self, rect: Rect, width: u32, color: Color) {
        let inner = rect.inset(width);
        if inner.is_empty() {
            self.fill(rect, color);
            return;
        }
        self.fill(Rect::new(rect.x, rect.y, rect.w, inner.y - rect.y), color);
        self.fill(
            Rect::new(rect.x, inner.bottom(), rect.w, rect.bottom() - inner.bottom()),
            color,
        );
        self.fill(Rect::new(rect.x, inner.y, inner.x - rect.x, inner.h), color);
        self.fill(
            Rect::new(inner.right(), inner.y, rect.right() - inner.right(), inner.h),
            color,
        );
    }

    /// A vertical gradient from `top` to `bottom` across `rect`.
    pub fn gradient(&mut self, rect: Rect, top: Color, bottom: Color) {
        let area = rect.intersect(self.clip);
        for y in area.y..area.bottom() {
            self.surface
                .fill_rect(Rect::new(area.x, y, area.w, 1), shade(rect, top, bottom, y));
        }
    }

    pub fn text(&mut self, rect: Rect, text: &[u8], font: &Font, scale: u32, fore: Color, back: Color) {
        if scale == 1 && font.h == SMALL.h && font.w == SMALL.w {
            if self.visible(rect) {
                super::sans::REGULAR.draw_in(self, rect, text, fore, &|_| back);
            }
            return;
        }
        self.text_fixed(rect, text, font, scale, fore, back);
    }

    /// Monospace text, for views laid out in character columns.
    pub fn text_fixed(&mut self, rect: Rect, text: &[u8], font: &Font, scale: u32, fore: Color, back: Color) {
        if self.visible(rect) {
            self.surface
                .draw_text(rect, self.clip, text, font, scale, Ink { fore, back });
        }
    }

    /// Text over a background that changes from row to row, such as a
    /// gradient: each scanline is drawn against its own colour, so the
    /// anti-aliased edges blend into what is really behind them.
    pub fn text_on(
        &mut self,
        rect: Rect,
        text: &[u8],
        font: &Font,
        scale: u32,
        fore: Color,
        back: &dyn Fn(u32) -> Color,
    ) {
        let area = rect.intersect(self.clip);
        for y in area.y..area.bottom() {
            let row = Rect::new(area.x, y, area.w, 1);
            self.surface.draw_text(
                rect,
                row,
                text,
                font,
                scale,
                Ink {
                    fore,
                    back: back(y),
                },
            );
        }
    }

    /// A one-line label with an optional drop shadow and a bold weight
    /// (the text drawn twice, one pixel apart).
    #[allow(clippy::too_many_arguments)]
    pub fn label(
        &mut self,
        rect: Rect,
        text: &[u8],
        font: &Font,
        fore: Color,
        shadow: Option<Color>,
        bold: bool,
        back: &dyn Fn(u32) -> Color,
    ) {
        if font.h == SMALL.h && font.w == SMALL.w {
            if !self.visible(Rect::new(rect.x, rect.y, rect.w + 1, rect.h + 1)) {
                return;
            }
            let face = if bold { super::sans::BOLD } else { super::sans::REGULAR };
            if let Some(shadow) = shadow {
                face.draw_in(self, Rect::new(rect.x + 1, rect.y + 1, rect.w, rect.h), text, shadow, back);
            }
            face.draw_in(self, rect, text, fore, back);
            return;
        }
        let weight = if bold { 2 } else { 1 };
        if let Some(shadow) = shadow {
            for dx in 0..weight {
                let at = Rect::new(rect.x + 1 + dx, rect.y + 1, rect.w, rect.h);
                self.text_on(at, text, font, 1, shadow, back);
            }
        }
        for dx in 0..weight {
            let at = Rect::new(rect.x + dx, rect.y, rect.w, rect.h);
            self.text_on(at, text, font, 1, fore, back);
        }
    }

    /// A push button with a centred label: a softly rounded, top-lit
    /// shape that sinks (gradient reversed, label nudged) when `down`.
    pub fn button(&mut self, rect: Rect, label: &[u8], face: Color, ink: Color, down: bool) {
        let (top, bottom) = if down {
            (mix(face, DARK, 30), mix(face, HIGHLIGHT, 60))
        } else {
            (mix(face, HIGHLIGHT, 150), mix(face, DARK, 18))
        };
        theme::rounded(self, rect, mix(face, DARK, 150), top, bottom);
        let mut text = centred(rect, label, &SMALL);
        if down {
            text.x += 1;
            text.y += 1;
        }
        let back = theme::rounded_back(rect, top, bottom);
        self.label(text, label, &SMALL, ink, None, false, &back);
    }

    /// A radio button centred on (cx, cy).
    pub fn radio(&mut self, cx: i32, cy: i32, on: bool, back: Color) {
        self.disk(cx, cy, 7, &|_| SHADOW, &|_| back);
        self.disk(cx, cy, 6, &|_| WHITE, &|_| SHADOW);
        if on {
            self.disk(cx, cy, 3, &|_| INK, &|_| WHITE);
        }
    }

    /// An etched group box with its title set into the top edge.
    pub fn group(&mut self, rect: Rect, title: &[u8]) {
        let half = SMALL.h / 2;
        self.etch(Rect::new(rect.x, rect.y + half, rect.w, rect.h.saturating_sub(half)));
        let label = Rect::new(rect.x + 10, rect.y, text_width(title, &SMALL) + 8, SMALL.h);
        self.fill(label, FACE);
        self.text(
            Rect::new(label.x + 4, label.y, label.w - 4, SMALL.h),
            title,
            &SMALL,
            1,
            INK,
            FACE,
        );
    }

    pub fn plot(&mut self, x: u32, y: u32, color: Color) {
        if self.clip.contains(x, y) {
            self.surface.plot(x, y, color);
        }
    }

    pub fn point(&mut self, x: i32, y: i32, color: Color) {
        if x >= 0 && y >= 0 {
            self.plot(x as u32, y as u32, color);
        }
    }

    fn span(&mut self, from: i32, to: i32, y: i32, color: Color) {
        if y < 0 || to < 0 || to < from {
            return;
        }
        let start = from.max(0) as u32;
        self.fill(Rect::new(start, y as u32, to as u32 + 1 - start, 1), color);
    }

    fn row_visible(&self, y: i32) -> bool {
        y >= self.clip.y as i32 && y < self.clip.bottom() as i32
    }

    /// A filled circle with softened edges. `fill` gives the colour of each
    /// row and `back` what lies behind it, for the edge blend.
    pub fn disk(
        &mut self,
        cx: i32,
        cy: i32,
        r: i32,
        fill: &dyn Fn(u32) -> Color,
        back: &dyn Fn(u32) -> Color,
    ) {
        if r <= 0 || !self.visible(around(cx, cy, r + 1, r + 1)) {
            return;
        }
        let squared = i64::from(r) * i64::from(r) + i64::from(r);
        for dy in -r..=r {
            let y = cy + dy;
            if !self.row_visible(y) {
                continue;
            }
            let inside = squared - i64::from(dy) * i64::from(dy);
            if inside < 0 {
                continue;
            }
            let half = isqrt(inside as u64) as i32;
            let color = fill(y as u32);
            self.span(cx - half, cx + half, y, color);
            let spare = inside - i64::from(half) * i64::from(half);
            let level = (spare * 255 / (2 * i64::from(half) + 1)).clamp(0, 255) as u8;
            let edge = mix(back(y as u32), color, level);
            self.point(cx - half - 1, y, edge);
            self.point(cx + half + 1, y, edge);
        }
    }

    /// An elliptical band between radii (rx, ry) and (rx - thick,
    /// ry - thick), drawn only on the rows `from..=to` around the centre.
    #[allow(clippy::too_many_arguments)]
    pub fn ring(
        &mut self,
        cx: i32,
        cy: i32,
        rx: i32,
        ry: i32,
        thick: i32,
        from: i32,
        to: i32,
        color: Color,
    ) {
        if rx <= 0 || ry <= 0 || !self.visible(around(cx, cy, rx, ry)) {
            return;
        }
        let (ix, iy) = (rx - thick, ry - thick);
        for dy in from.max(-ry)..=to.min(ry) {
            let y = cy + dy;
            if !self.row_visible(y) {
                continue;
            }
            let outer = half_width(rx, ry, dy);
            if ix > 0 && iy > 0 && dy.abs() < iy {
                let inner = half_width(ix, iy, dy);
                self.span(cx - outer, cx - inner - 1, y, color);
                self.span(cx + inner + 1, cx + outer, y, color);
            } else {
                self.span(cx - outer, cx + outer, y, color);
            }
        }
    }

    /// A straight line `thick` pixels wide.
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), thick: i32, color: Color) {
        let (mut x, mut y) = from;
        let dx = (to.0 - x).abs();
        let dy = -(to.1 - y).abs();
        let sx = if x < to.0 { 1 } else { -1 };
        let sy = if y < to.1 { 1 } else { -1 };
        let mut err = dx + dy;
        let lead = (thick - 1) / 2;
        let size = thick.max(1) as u32;
        for _ in 0..=(dx - dy) {
            if x - lead >= 0 && y - lead >= 0 {
                self.fill(
                    Rect::new((x - lead) as u32, (y - lead) as u32, size, size),
                    color,
                );
            }
            if (x, y) == to {
                break;
            }
            let doubled = 2 * err;
            if doubled >= dy {
                err += dy;
                x += sx;
            }
            if doubled <= dx {
                err += dx;
                y += sy;
            }
        }
    }
}

/// The colour of row `y` in a vertical gradient across `rect`.
pub fn shade(rect: Rect, top: Color, bottom: Color, y: u32) -> Color {
    let span = rect.h.saturating_sub(1).max(1);
    let level = (y.saturating_sub(rect.y).min(span) * 255 / span) as u8;
    mix(top, bottom, level)
}

/// A row colour function for a vertical gradient `height` rows tall.
pub fn vertical(top: u32, height: u32, from: Color, to: Color) -> impl Fn(u32) -> Color {
    move |y| shade(Rect::new(0, top, 1, height), from, to, y)
}

/// Where `text` sits when centred in `area`.
pub fn centred(area: Rect, text: &[u8], font: &Font) -> Rect {
    let w = (text_width(text, font) + 1).min(area.w);
    Rect::new(
        area.x + (area.w - w) / 2,
        area.y + area.h.saturating_sub(font.h) / 2,
        w,
        font.h,
    )
}

/// How wide `text` is in `font` (the interface face for SMALL).
pub fn text_width(text: &[u8], font: &Font) -> u32 {
    if font.h == SMALL.h && font.w == SMALL.w {
        super::sans::REGULAR.width(text)
    } else {
        text.len() as u32 * font.w
    }
}

fn around(cx: i32, cy: i32, rx: i32, ry: i32) -> Rect {
    let x0 = (cx - rx).max(0);
    let y0 = (cy - ry).max(0);
    let x1 = (cx + rx + 1).max(x0);
    let y1 = (cy + ry + 1).max(y0);
    Rect::new(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
}

fn half_width(rx: i32, ry: i32, dy: i32) -> i32 {
    let (rx, ry, dy) = (i64::from(rx), i64::from(ry), i64::from(dy));
    let inside = (ry * ry - dy * dy).max(0) * rx * rx / (ry * ry).max(1);
    isqrt(inside as u64) as i32
}

pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Colours derived from the console theme: the window scheme.
#[derive(Clone, Copy)]
pub struct Style {
    /// Accent text on dark backgrounds (the Terminal).
    pub accent: Color,
    /// Accent text on light faces.
    pub deep: Color,
    pub title_top: Color,
    pub title_bottom: Color,
    pub title_ink: Color,
    pub title_shadow: Option<Color>,
    /// Menu, icon and list selections.
    pub select: Color,
    pub select_ink: Color,
}

/// The window schemes, one per console theme.
pub const SCHEMES: [Theme; 3] = [Theme::Graphite, Theme::Ember, Theme::Mono];

impl Style {
    pub fn new(theme: Theme) -> Self {
        match theme {
            Theme::Graphite => Self {
                accent: Color(160, 196, 255),
                deep: Color(28, 72, 160),
                title_top: Color(110, 156, 230),
                title_bottom: Color(28, 62, 148),
                title_ink: WHITE,
                title_shadow: Some(Color(10, 22, 62)),
                select: Color(46, 92, 178),
                select_ink: WHITE,
            },
            Theme::Ember => Self {
                accent: Color(255, 196, 120),
                deep: Color(150, 80, 10),
                title_top: Color(255, 230, 126),
                title_bottom: Color(238, 172, 36),
                title_ink: Color(30, 24, 10),
                title_shadow: Some(Color(255, 246, 204)),
                select: Color(214, 128, 24),
                select_ink: WHITE,
            },
            Theme::Mono => Self {
                accent: Color(214, 214, 222),
                deep: Color(44, 44, 52),
                title_top: Color(152, 154, 164),
                title_bottom: Color(68, 70, 80),
                title_ink: WHITE,
                title_shadow: Some(Color(24, 24, 28)),
                select: Color(84, 86, 98),
                select_ink: WHITE,
            },
        }
    }

    pub fn name(theme: Theme) -> &'static str {
        match theme {
            Theme::Graphite => "Syllable Blue",
            Theme::Ember => "BeOS Amber",
            Theme::Mono => "Photon Grey",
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
        Tone::Command => LIGHT,
    }
}

pub fn on_light(tone: Tone, style: &Style) -> Color {
    match tone {
        Tone::Text => INK,
        Tone::Muted => MUTED_LIGHT,
        Tone::Accent => style.deep,
        Tone::Success => Color(36, 112, 72),
        Tone::Error => Color(170, 48, 60),
        Tone::Command => INK,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wallpaper {
    Ocean,
    Dusk,
    Teal,
    Orion,
    Tatra,
    Boundary,
    /// A picture chosen in the Image Viewer (not in ALL).
    Picture,
}

impl Wallpaper {
    pub const ALL: [Self; 6] = [Self::Ocean, Self::Dusk, Self::Teal, Self::Orion, Self::Tatra, Self::Boundary];

    /// The photograph behind a photographic wallpaper.
    pub fn photo(self) -> Option<super::photo::Photo> {
        match self {
            Self::Orion => Some(super::photo::ORION),
            Self::Tatra => Some(super::photo::TATRA),
            Self::Boundary => Some(super::photo::BOUNDARY),
            Self::Picture => super::viewer::wallpaper(),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ocean => "Deep Ocean",
            Self::Dusk => "Dusk",
            Self::Teal => "Classic Teal",
            Self::Orion => "Orion Nebula",
            Self::Tatra => "High Tatras",
            Self::Boundary => "Boundary Waters",
            Self::Picture => "Your picture",
        }
    }

    /// The colour `level` of the way down (0 at the top, 255 at the bottom).
    pub fn sample(self, level: u8) -> Color {
        let prefs = super::prefs::get();
        if prefs.custom_wall {
            return prefs.wall(level);
        }
        self.base(level)
    }

    /// The built-in look, ignoring any custom background.
    pub fn base(self, level: u8) -> Color {
        let (a, b, c) = match self {
            Self::Ocean => (Color(124, 152, 172), Color(68, 102, 132), Color(30, 48, 74)),
            Self::Dusk => (Color(30, 28, 82), Color(164, 82, 118), Color(250, 178, 104)),
            Self::Teal => return Color(0, 128, 128),
            _ => {
                let Some(photo) = self.photo() else { return Color(24, 24, 32) };
                let y = level as u32 * (photo.height() - 1) / 255;
                return mix(photo.pixel(photo.width() / 3, y), photo.pixel(photo.width() * 2 / 3, y), 128);
            }
        };
        if level < 128 {
            mix(a, b, level * 2)
        } else {
            mix(b, c, (level - 128) * 2)
        }
    }

    pub fn at(self, screen: Rect, y: u32) -> Color {
        let prefs = super::prefs::get();
        if let (Some(photo), false) = (self.photo(), prefs.custom_wall) {
            let map = photo.mapping(screen, super::photo::Scale::of(prefs.scale));
            return photo.row_tone(&map, screen, y);
        }
        let span = screen.h.saturating_sub(1).max(1);
        self.sample((y.min(span) * 255 / span) as u8)
    }
}

/// The desktop behind the windows: the wallpaper alone. It carries no
/// wordmark or emblem, so the desktop icons and windows are the only
/// things that ask for attention.
pub fn backdrop(painter: &mut Painter<'_>, screen: Rect, wallpaper: Wallpaper) {
    let clip = painter.clip;
    let work = dock::work(screen);
    let prefs = super::prefs::get();
    if let (Some(photo), false) = (wallpaper.photo(), prefs.custom_wall) {
        photo.paint(painter, screen, super::photo::Scale::of(prefs.scale), work.y, work.bottom());
        return;
    }
    for y in clip.y.max(work.y)..clip.bottom().min(work.bottom()) {
        painter.fill(Rect::new(clip.x, y, clip.w, 1), wallpaper.at(screen, y));
    }
}

/// The Syllaslop emblem: a glossy blue planet in a golden ring, whose far
/// side passes behind the planet and near side in front.
pub fn emblem(painter: &mut Painter<'_>, cx: i32, cy: i32, r: i32, back: &dyn Fn(u32) -> Color) {
    let rx = r * 17 / 10;
    let ry = (r * 2 / 5).max(2);
    let thick = (r / 8).max(1);
    painter.ring(cx, cy, rx, ry, thick, -ry, -1, mix(RING, Color(90, 60, 10), 70));
    let top = cy - r;
    let span = (2 * r).max(1);
    let sphere = |y: u32| {
        let level = ((y as i32 - top).clamp(0, span) * 255 / span) as u32;
        if level < 110 {
            mix(Color(184, 224, 255), Color(64, 132, 222), (level * 255 / 110) as u8)
        } else {
            mix(Color(64, 132, 222), Color(12, 36, 104), ((level - 110) * 255 / 145) as u8)
        }
    };
    painter.disk(cx, cy, r, &sphere, back);
    let hr = (r / 3).max(1);
    let (hx, hy) = (cx - r / 3, cy - r / 2);
    let shine = |y: u32| {
        let level = ((y as i32 - (hy - hr)).clamp(0, 2 * hr) * 230 / (2 * hr).max(1)) as u8;
        mix(mix(WHITE, sphere(y), 60), sphere(y), level)
    };
    painter.disk(hx, hy, hr, &shine, &sphere);
    painter.ring(cx, cy, rx, ry, thick, 0, ry, RING);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_roots_and_gradients_are_exact_at_the_ends() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(15), 3);
        assert_eq!(isqrt(16), 4);
        assert_eq!(isqrt(u32::MAX as u64), 65535);
        let rect = Rect::new(0, 10, 4, 11);
        assert_eq!(shade(rect, INK, WHITE, 10), INK);
        assert_eq!(shade(rect, INK, WHITE, 20), WHITE);
        assert_eq!(shade(rect, INK, WHITE, 99), WHITE);
        assert_eq!(Wallpaper::Teal.sample(200), Color(0, 128, 128));
        let w = text_width(b"abcd", &SMALL) + 1;
        assert!(w < 4 * SMALL.w, "the interface face is proportional");
        assert_eq!(centred(Rect::new(0, 0, 100, 20), b"abcd", &SMALL), Rect::new((100 - w) / 2, 2, w, 16));
    }
}
