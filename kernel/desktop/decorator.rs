//! Window decorators. As in Syllable's appserver, the frame, title tab and
//! close box are drawn and hit-tested by a swappable decorator, not by the
//! programs themselves.
use super::canvas::{Painter, Style, INK};
use crate::graphics::{mix, Color, Rect, SMALL};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Close,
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

/// A bevelled tab with the close box on the left, after AtheOS and BeOS.
pub struct Classic;

pub static CLASSIC: Classic = Classic;

const TAB: u32 = 24;
const EDGE: u32 = 2;
const OUTLINE: Color = Color(18, 20, 28);
const BORDER: Color = Color(184, 186, 198);
const IDLE: Color = Color(152, 154, 166);
const IDLE_INK: Color = Color(48, 50, 60);
const WHITE: Color = Color(255, 255, 255);

fn close_box(frame: Rect) -> Rect {
    Rect::new(frame.x + 6, frame.y + 5, 14, 14)
}

impl Decorator for Classic {
    fn content(&self, frame: Rect) -> Rect {
        Rect::new(
            frame.x + EDGE,
            frame.y + TAB,
            frame.w.saturating_sub(2 * EDGE),
            frame.h.saturating_sub(TAB + EDGE),
        )
    }

    fn hit(&self, frame: Rect, x: u32, y: u32) -> Hit {
        if !frame.contains(x, y) {
            Hit::Outside
        } else if close_box(frame).contains(x, y) {
            Hit::Close
        } else if y < frame.y + TAB {
            Hit::Title
        } else if self.content(frame).contains(x, y) {
            Hit::Content
        } else {
            Hit::Border
        }
    }

    fn draw(&self, painter: &mut Painter<'_>, frame: Rect, title: &str, focused: bool, style: &Style) {
        let (face, ink) = if focused {
            (style.accent, INK)
        } else {
            (IDLE, IDLE_INK)
        };
        painter.fill(Rect::new(frame.x, frame.y, frame.w, TAB), face);
        painter.fill(Rect::new(frame.x, frame.y, frame.w, 1), mix(face, WHITE, 140));
        let body = frame.bottom().saturating_sub(frame.y + TAB);
        painter.fill(Rect::new(frame.x, frame.y + TAB, EDGE, body), BORDER);
        painter.fill(
            Rect::new(frame.right().saturating_sub(EDGE), frame.y + TAB, EDGE, body),
            BORDER,
        );
        painter.fill(
            Rect::new(frame.x, frame.bottom().saturating_sub(EDGE), frame.w, EDGE),
            BORDER,
        );
        painter.outline(frame, OUTLINE);
        let close = close_box(frame);
        painter.fill(close, mix(face, WHITE, 110));
        painter.outline(close, mix(face, OUTLINE, 150));
        let text_x = close.right() + 8;
        painter.text(
            Rect::new(
                text_x,
                frame.y + 4,
                frame.right().saturating_sub(text_x + 8),
                SMALL.h,
            ),
            title.as_bytes(),
            &SMALL,
            1,
            ink,
            face,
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
        assert_eq!(content, Rect::new(102, 124, 296, 174));
        assert_eq!(CLASSIC.hit(frame, 110, 110), Hit::Close);
        assert_eq!(CLASSIC.hit(frame, 250, 110), Hit::Title);
        assert_eq!(CLASSIC.hit(frame, 250, 200), Hit::Content);
        assert_eq!(CLASSIC.hit(frame, 100, 200), Hit::Border);
        assert_eq!(CLASSIC.hit(frame, 99, 200), Hit::Outside);
        assert_eq!(CLASSIC.hit(frame, 250, 299), Hit::Border);
    }
}
