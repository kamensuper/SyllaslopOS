//! The Syllaslop design system: colour roles, metrics and the few shared
//! shapes that the window decorator, the Dock and the menus draw with, so
//! that one change here restyles all of them.
use super::canvas::{self, Painter};
use crate::graphics::{mix, Color, Rect};

/// Raised surfaces: bars, frames and buttons, lit from above.
pub const FACE_TOP: Color = Color(247, 245, 240);
pub const FACE_BOTTOM: Color = Color(224, 220, 212);
/// Menus and the focused task: a step brighter than the bar.
pub const MENU_FACE: Color = Color(250, 249, 246);
/// Sunken wells such as the tray.
pub const WELL: Color = Color(230, 226, 218);
/// The outer line around frames and menus.
pub const LINE: Color = Color(50, 48, 54);
/// Inner edges and quiet outlines.
pub const SOFT_LINE: Color = Color(156, 150, 140);
/// The top sheen of raised shapes.
pub const SHEEN: Color = Color(255, 255, 255);
/// Body text on light faces.
pub const INK: Color = Color(28, 28, 34);

/// The title bar of a window that does not have the focus.
pub const IDLE_TOP: Color = Color(236, 233, 227);
pub const IDLE_BOTTOM: Color = Color(214, 210, 202);
pub const IDLE_INK: Color = Color(122, 118, 112);

/// Width of a window frame around the title bar and content.
pub const FRAME: u32 = 3;
/// Height of a window title bar.
pub const TITLE: u32 = 22;
/// Side of a title bar control.
pub const CONTROL: u32 = 16;
/// Space between a control and the edge of its bar.
pub const GAP: u32 = 3;

/// A softly rounded box: a vertical gradient from `top` to `bottom`, a
/// one-pixel `edge` with its corners cut, and a sheen along the top. The
/// corner pixels are left alone, so whatever is behind shows through.
pub fn rounded(painter: &mut Painter<'_>, rect: Rect, edge: Color, top: Color, bottom: Color) {
    if rect.w < 4 || rect.h < 4 {
        painter.fill(rect, edge);
        return;
    }
    painter.gradient(rect.inset(1), top, bottom);
    painter.fill(Rect::new(rect.x + 1, rect.y, rect.w - 2, 1), edge);
    painter.fill(Rect::new(rect.x + 1, rect.bottom() - 1, rect.w - 2, 1), edge);
    painter.fill(Rect::new(rect.x, rect.y + 1, 1, rect.h - 2), edge);
    painter.fill(Rect::new(rect.right() - 1, rect.y + 1, 1, rect.h - 2), edge);
    painter.fill(Rect::new(rect.x + 1, rect.y + 1, rect.w - 2, 1), mix(top, SHEEN, 140));
}

/// The colour behind row `y` inside a `rounded` box, for text and icons.
pub fn rounded_back(rect: Rect, top: Color, bottom: Color) -> impl Fn(u32) -> Color {
    let inner = rect.inset(1);
    move |y| canvas::shade(inner, top, bottom, y)
}
