//! Window decorators. As in Syllable's appserver, the frame, title bar and
//! its buttons are drawn and hit-tested by a swappable decorator, not by
//! the programs themselves.
use super::canvas::{self, Painter, Style};
use super::theme::{
    self, CONTROL, FACE_BOTTOM, FRAME, GAP, IDLE_BOTTOM, IDLE_INK, IDLE_TOP, LINE, SHEEN, SOFT_LINE,
    TITLE,
};
use crate::graphics::{mix, Color, Rect, SMALL};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Close,
    Zoom,
    Minimize,
    Title,
    Resize,
    Content,
    Border,
    Outside,
}

pub trait Decorator: Sync {
    /// The area a program may draw in, inside `frame`.
    fn content(&self, frame: Rect) -> Rect;
    fn hit(&self, frame: Rect, x: u32, y: u32) -> Hit;
    /// `hot` is the control under the pointer, which is drawn lit.
    fn draw(
        &self,
        painter: &mut Painter<'_>,
        frame: Rect,
        title: &str,
        focused: bool,
        hot: Option<Hit>,
        style: &Style,
    );
    /// The resize grip, drawn over the content's bottom-right corner after
    /// the program has painted.
    fn grip(&self, painter: &mut Painter<'_>, frame: Rect, focused: bool);
}

/// The Syllaslop decorator: a slim frame, a title bar in the scheme's
/// colours with the title centred, softly rounded controls (close on the
/// left, minimise and zoom on the right) and a quiet, desaturated look for
/// windows in the background so the focused one reads at a glance.
pub struct Meridian;

pub static MERIDIAN: Meridian = Meridian;

fn title_bar(frame: Rect) -> Rect {
    Rect::new(
        frame.x + FRAME,
        frame.y + FRAME,
        frame.w.saturating_sub(2 * FRAME),
        TITLE,
    )
}

/// Side of the resize grip in the bottom-right corner.
const GRIP: u32 = 13;

fn grip_box(frame: Rect) -> Rect {
    Rect::new(
        frame.right().saturating_sub(GRIP + 1),
        frame.bottom().saturating_sub(GRIP + 1),
        GRIP,
        GRIP,
    )
}

fn close_box(frame: Rect) -> Rect {
    let bar = title_bar(frame);
    Rect::new(bar.x + GAP, bar.y + GAP, CONTROL, CONTROL)
}

fn zoom_box(frame: Rect) -> Rect {
    let bar = title_bar(frame);
    Rect::new(bar.right().saturating_sub(CONTROL + GAP), bar.y + GAP, CONTROL, CONTROL)
}

fn minimize_box(frame: Rect) -> Rect {
    let zoom = zoom_box(frame);
    Rect::new(zoom.x.saturating_sub(CONTROL + 2), zoom.y, CONTROL, CONTROL)
}

#[derive(Clone, Copy)]
enum Glyph {
    Close,
    Minimize,
    Zoom,
}

/// The colours of the title bar and its controls.
struct Paint {
    top: Color,
    bottom: Color,
    ink: Color,
    shadow: Option<Color>,
    edge: Color,
    face_top: Color,
    face_bottom: Color,
    glyph: Color,
}

impl Paint {
    fn new(focused: bool, style: &Style) -> Self {
        if focused {
            let (top, bottom) = (style.title_top, style.title_bottom);
            Self {
                top,
                bottom,
                ink: style.title_ink,
                shadow: style.title_shadow,
                edge: mix(bottom, LINE, 150),
                face_top: mix(top, SHEEN, 110),
                face_bottom: mix(top, bottom, 90),
                glyph: mix(bottom, LINE, 170),
            }
        } else {
            Self {
                top: IDLE_TOP,
                bottom: IDLE_BOTTOM,
                ink: IDLE_INK,
                shadow: None,
                edge: mix(IDLE_BOTTOM, LINE, 70),
                face_top: mix(IDLE_TOP, SHEEN, 80),
                face_bottom: IDLE_BOTTOM,
                glyph: IDLE_INK,
            }
        }
    }
}

fn control(painter: &mut Painter<'_>, rect: Rect, glyph: Glyph, paint: &Paint, lit: bool) {
    if lit {
        // Under the pointer: brighter face, firmer edge, full-strength glyph.
        theme::rounded(painter, rect, LINE, mix(paint.face_top, SHEEN, 160), paint.face_top);
    } else {
        theme::rounded(painter, rect, paint.edge, paint.face_top, paint.face_bottom);
    }
    let (x, y) = (rect.x as i32, rect.y as i32);
    let ink = if lit { LINE } else { paint.glyph };
    match glyph {
        Glyph::Close => {
            painter.line((x + 5, y + 5), (x + 10, y + 10), 2, ink);
            painter.line((x + 10, y + 5), (x + 5, y + 10), 2, ink);
        }
        Glyph::Minimize => painter.fill(Rect::new(rect.x + 4, rect.y + 9, 8, 2), ink),
        Glyph::Zoom => {
            painter.outline(Rect::new(rect.x + 4, rect.y + 4, 8, 8), ink);
            painter.fill(Rect::new(rect.x + 4, rect.y + 4, 8, 2), ink);
        }
    }
}

impl Decorator for Meridian {
    fn content(&self, frame: Rect) -> Rect {
        Rect::new(
            frame.x + FRAME,
            frame.y + FRAME + TITLE,
            frame.w.saturating_sub(2 * FRAME),
            frame.h.saturating_sub(2 * FRAME + TITLE),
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
        } else if grip_box(frame).contains(x, y) {
            Hit::Resize
        } else if y < frame.y + FRAME + TITLE {
            Hit::Title
        } else if self.content(frame).contains(x, y) {
            Hit::Content
        } else {
            Hit::Border
        }
    }

    fn draw(
        &self,
        painter: &mut Painter<'_>,
        frame: Rect,
        title: &str,
        focused: bool,
        hot: Option<Hit>,
        style: &Style,
    ) {
        painter.outline(frame, LINE);
        painter.edges(frame.inset(1), SHEEN, SOFT_LINE);
        painter.border(frame.inset(2), FRAME - 2, FACE_BOTTOM);
        let bar = title_bar(frame);
        let paint = Paint::new(focused, style);
        painter.gradient(bar, paint.top, paint.bottom);
        painter.fill(Rect::new(bar.x, bar.y, bar.w, 1), mix(paint.top, SHEEN, 120));
        painter.fill(
            Rect::new(bar.x, bar.bottom().saturating_sub(1), bar.w, 1),
            mix(paint.bottom, LINE, 110),
        );
        let close = close_box(frame);
        let minimize = minimize_box(frame);
        for (rect, glyph, hit) in [
            (close, Glyph::Close, Hit::Close),
            (minimize, Glyph::Minimize, Hit::Minimize),
            (zoom_box(frame), Glyph::Zoom, Hit::Zoom),
        ] {
            control(painter, rect, glyph, &paint, hot == Some(hit));
        }
        let (top, bottom) = (paint.top, paint.bottom);
        let back = |y: u32| canvas::shade(bar, top, bottom, y);
        let left = close.right() + 6;
        let area = Rect::new(left, bar.y, minimize.x.saturating_sub(left + 6), bar.h);
        let text = canvas::centred(area, title.as_bytes(), &SMALL);
        painter.label(text, title.as_bytes(), &SMALL, paint.ink, paint.shadow, false, &back);
    }

    fn grip(&self, painter: &mut Painter<'_>, frame: Rect, focused: bool) {
        let rect = grip_box(frame);
        if !painter.visible(rect) {
            return;
        }
        // Six raised dots in a triangle, as engraved into the corner.
        let dot = if focused { mix(SOFT_LINE, LINE, 90) } else { SOFT_LINE };
        for row in 0..3u32 {
            for column in 0..=row {
                let x = rect.right() - 4 - 4 * column;
                let y = rect.bottom() - 4 - 4 * (2 - row);
                painter.fill(Rect::new(x, y, 2, 2), dot);
                painter.plot(x + 2, y + 2, SHEEN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_follow_the_frame_layout() {
        let frame = Rect::new(100, 100, 300, 200);
        let content = MERIDIAN.content(frame);
        assert_eq!(content, Rect::new(103, 125, 294, 172));
        assert_eq!(MERIDIAN.hit(frame, 110, 110), Hit::Close);
        assert_eq!(MERIDIAN.hit(frame, 366, 115), Hit::Minimize);
        assert_eq!(MERIDIAN.hit(frame, 385, 115), Hit::Zoom);
        assert_eq!(MERIDIAN.hit(frame, 250, 110), Hit::Title);
        assert_eq!(MERIDIAN.hit(frame, 250, 200), Hit::Content);
        assert_eq!(MERIDIAN.hit(frame, 101, 200), Hit::Border);
        assert_eq!(MERIDIAN.hit(frame, 99, 200), Hit::Outside);
        assert_eq!(MERIDIAN.hit(frame, 250, 298), Hit::Border);
        assert_eq!(MERIDIAN.hit(frame, 395, 295), Hit::Resize);
        assert_eq!(MERIDIAN.hit(frame, 380, 280), Hit::Content);
    }
}
