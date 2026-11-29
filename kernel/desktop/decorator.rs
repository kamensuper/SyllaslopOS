//! Window decorators. As in Syllable's appserver, the frame, title bar and
//! its buttons are drawn and hit-tested by a swappable decorator, not by
//! the programs themselves.
use super::canvas::{self, Painter, Style, DARK, FACE, HIGHLIGHT, SHADOW, WHITE};
use crate::graphics::{mix, Color, Rect, SMALL};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Close,
    Zoom,
    Minimize,
    Title,
    Content,
    Border,
    Outside,
}

pub trait Decorator: Sync {
    /// The area a program may draw in, inside `frame`.
    fn content(&self, frame: Rect) -> Rect;
    fn hit(&self, frame: Rect, x: u32, y: u32) -> Hit;
    fn draw(&self, painter: &mut Painter<'_>, frame: Rect, title: &str, focused: bool, style: &Style);
}

/// After Syllable's default decorator: a gradient title bar across the
/// frame, the close button on the left, minimise and zoom on the right,
/// and a bevelled grey border.
pub struct Classic;

pub static CLASSIC: Classic = Classic;

const BORDER: u32 = 4;
const TITLE: u32 = 22;
const BUTTON: u32 = 16;
const IDLE_TOP: Color = Color(216, 213, 207);
const IDLE_BOTTOM: Color = Color(176, 173, 167);
const IDLE_INK: Color = Color(86, 86, 90);

fn title_bar(frame: Rect) -> Rect {
    Rect::new(
        frame.x + BORDER,
        frame.y + BORDER,
        frame.w.saturating_sub(2 * BORDER),
        TITLE,
    )
}

fn close_box(frame: Rect) -> Rect {
    let bar = title_bar(frame);
    Rect::new(bar.x + 3, bar.y + 3, BUTTON, BUTTON)
}

fn zoom_box(frame: Rect) -> Rect {
    let bar = title_bar(frame);
    Rect::new(bar.right().saturating_sub(BUTTON + 3), bar.y + 3, BUTTON, BUTTON)
}

fn minimize_box(frame: Rect) -> Rect {
    let zoom = zoom_box(frame);
    Rect::new(zoom.x.saturating_sub(BUTTON + 3), zoom.y, BUTTON, BUTTON)
}

#[derive(Clone, Copy)]
enum Glyph {
    Close,
    Minimize,
    Zoom,
}

fn button(painter: &mut Painter<'_>, rect: Rect, glyph: Glyph, top: Color, bottom: Color, ink: Color) {
    painter.outline(rect, mix(bottom, DARK, 140));
    let inner = rect.inset(1);
    painter.gradient(inner, mix(top, WHITE, 110), mix(bottom, top, 60));
    painter.edges(inner, mix(top, WHITE, 170), mix(bottom, DARK, 60));
    let (x, y) = (rect.x as i32, rect.y as i32);
    match glyph {
        Glyph::Close => {
            painter.line((x + 4, y + 4), (x + 10, y + 10), 2, ink);
            painter.line((x + 10, y + 4), (x + 4, y + 10), 2, ink);
        }
        Glyph::Minimize => painter.fill(Rect::new(rect.x + 4, rect.y + 10, 8, 2), ink),
        Glyph::Zoom => {
            painter.outline(Rect::new(rect.x + 4, rect.y + 4, 8, 8), ink);
            painter.fill(Rect::new(rect.x + 4, rect.y + 4, 8, 2), ink);
        }
    }
}

impl Decorator for Classic {
    fn content(&self, frame: Rect) -> Rect {
        Rect::new(
            frame.x + BORDER,
            frame.y + BORDER + TITLE,
            frame.w.saturating_sub(2 * BORDER),
            frame.h.saturating_sub(2 * BORDER + TITLE),
        )
    }

    fn hit(&self, frame: Rect, x: u32, y: u32) -> Hit {
        if !frame.contains(x, y) {
            Hit::Outside
        } else if close_box(frame).contains(x, y) {
            Hit::Close
        } else if zoom_box(frame).contains(x, y) {
            Hit::Zoom
        } else if minimize_box(frame).contains(x, y) {
            Hit::Minimize
        } else if y < frame.y + BORDER + TITLE {
            Hit::Title
        } else if self.content(frame).contains(x, y) {
            Hit::Content
        } else {
            Hit::Border
        }
    }

    fn draw(&self, painter: &mut Painter<'_>, frame: Rect, title: &str, focused: bool, style: &Style) {
        painter.outline(frame, DARK);
        painter.edges(frame.inset(1), HIGHLIGHT, SHADOW);
        painter.border(frame.inset(2), BORDER - 2, FACE);
        let bar = title_bar(frame);
        let (top, bottom, ink, shadow) = if focused {
            (style.title_top, style.title_bottom, style.title_ink, style.title_shadow)
        } else {
            (IDLE_TOP, IDLE_BOTTOM, IDLE_INK, None)
        };
        painter.gradient(bar, top, bottom);
        painter.fill(Rect::new(bar.x, bar.y, bar.w, 1), mix(top, WHITE, 120));
        painter.fill(
            Rect::new(bar.x, bar.bottom().saturating_sub(1), bar.w, 1),
            mix(bottom, DARK, 100),
        );
        let close = close_box(frame);
        let minimize = minimize_box(frame);
        for (rect, glyph) in [
            (close, Glyph::Close),
            (minimize, Glyph::Minimize),
            (zoom_box(frame), Glyph::Zoom),
        ] {
            button(painter, rect, glyph, top, bottom, ink);
        }
        let back = |y: u32| canvas::shade(bar, top, bottom, y);
        let text_x = close.right() + 7;
        painter.label(
            Rect::new(text_x, bar.y + 3, minimize.x.saturating_sub(text_x + 6), SMALL.h),
            title.as_bytes(),
            &SMALL,
            ink,
            shadow,
            false,
            &back,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_follow_the_frame_layout() {
        let frame = Rect::new(100, 100, 300, 200);
        let content = CLASSIC.content(frame);
        assert_eq!(content, Rect::new(104, 126, 292, 170));
        assert_eq!(CLASSIC.hit(frame, 110, 110), Hit::Close);
        assert_eq!(CLASSIC.hit(frame, 366, 115), Hit::Minimize);
        assert_eq!(CLASSIC.hit(frame, 385, 115), Hit::Zoom);
        assert_eq!(CLASSIC.hit(frame, 250, 110), Hit::Title);
        assert_eq!(CLASSIC.hit(frame, 250, 200), Hit::Content);
        assert_eq!(CLASSIC.hit(frame, 101, 200), Hit::Border);
        assert_eq!(CLASSIC.hit(frame, 99, 200), Hit::Outside);
        assert_eq!(CLASSIC.hit(frame, 250, 298), Hit::Border);
    }
}
