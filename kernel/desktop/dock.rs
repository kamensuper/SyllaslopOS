//! The Dock: a bar along the top edge with the launcher, one task button
//! per open window and a clock plugin, after Syllable's Dock.
use super::apps::Program;
use super::canvas::{Painter, Style, INK, LIGHT};
use crate::console::{Line, Tone};
use crate::graphics::{Color, Rect, SMALL};
use crate::rtc::Time;

pub const HEIGHT: u32 = 30;

const FACE: Color = Color(26, 28, 36);
const EDGE: Color = Color(64, 68, 86);
const TASK: Color = Color(44, 47, 60);
const TASK_FOCUSED: Color = Color(72, 76, 98);
const MENU_FACE: Color = Color(36, 38, 50);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Item {
    Launch(Program),
    Reboot,
    Halt,
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Self::Launch(program) => program.title(),
            Self::Reboot => "Reboot",
            Self::Halt => "Halt",
        }
    }
}

pub const MENU: [Item; 5] = [
    Item::Launch(Program::Terminal),
    Item::Launch(Program::Monitor),
    Item::Launch(Program::About),
    Item::Reboot,
    Item::Halt,
];

/// What the Dock shows. The appserver builds one per paint.
pub struct DockView {
    pub menu: Option<usize>,
    pub tasks: [Option<Program>; Program::ALL.len()],
    pub focused: Option<Program>,
    pub clock: Option<Time>,
}

pub const fn bar(screen: Rect) -> Rect {
    Rect::new(0, 0, screen.w, HEIGHT)
}

pub const fn launcher(_: Rect) -> Rect {
    Rect::new(6, 4, 104, 22)
}

pub const fn task(_: Rect, slot: usize) -> Rect {
    Rect::new(118 + slot as u32 * 150, 4, 144, 22)
}

pub const fn clock(screen: Rect) -> Rect {
    Rect::new(screen.w.saturating_sub(64), 4, 58, 22)
}

pub const fn menu(_: Rect) -> Rect {
    Rect::new(6, HEIGHT, 184, MENU.len() as u32 * 24 + 8)
}

pub const fn menu_item(_: Rect, index: usize) -> Rect {
    Rect::new(10, HEIGHT + 4 + index as u32 * 24, 176, 24)
}

pub fn draw(painter: &mut Painter<'_>, screen: Rect, style: &Style, view: &DockView) {
    let bar = bar(screen);
    if painter.visible(bar) {
        painter.fill(bar, FACE);
        painter.fill(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), EDGE);

        let button = launcher(screen);
        let (back, fore) = if view.menu.is_some() {
            (style.deep, LIGHT)
        } else {
            (style.accent, INK)
        };
        painter.fill(button, back);
        painter.text(
            Rect::new(button.x + 16, button.y + 3, button.w - 20, SMALL.h),
            b"syllaslop",
            &SMALL,
            1,
            fore,
            back,
        );

        for (slot, program) in view.tasks.iter().enumerate() {
            let Some(program) = *program else {
                continue;
            };
            let rect = task(screen, slot);
            let back = if view.focused == Some(program) {
                TASK_FOCUSED
            } else {
                TASK
            };
            painter.fill(rect, back);
            painter.outline(rect, EDGE);
            painter.text(
                Rect::new(rect.x + 10, rect.y + 3, rect.w - 14, SMALL.h),
                program.title().as_bytes(),
                &SMALL,
                1,
                LIGHT,
                back,
            );
        }

        let rect = clock(screen);
        let label = match view.clock {
            Some(time) => Line::format(
                Tone::Text,
                format_args!("{:02}:{:02}", time.hour, time.minute),
            ),
            None => Line::format(Tone::Text, format_args!("--:--")),
        };
        painter.text(
            Rect::new(rect.x + 8, rect.y + 3, rect.w - 8, SMALL.h),
            label.bytes(),
            &SMALL,
            1,
            LIGHT,
            FACE,
        );
    }

    let Some(selected) = view.menu else {
        return;
    };
    let frame = menu(screen);
    if !painter.visible(frame) {
        return;
    }
    painter.fill(frame, MENU_FACE);
    painter.outline(frame, EDGE);
    for (index, item) in MENU.iter().enumerate() {
        let rect = menu_item(screen, index);
        let (back, fore) = if index == selected {
            (style.accent, INK)
        } else {
            (MENU_FACE, LIGHT)
        };
        painter.fill(rect, back);
        painter.text(
            Rect::new(rect.x + 10, rect.y + 4, rect.w - 12, SMALL.h),
            item.label().as_bytes(),
            &SMALL,
            1,
            fore,
            back,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_parts_fit_the_narrowest_display() {
        for screen in [Rect::new(0, 0, 640, 480), Rect::new(0, 0, 800, 600)] {
            let bar = bar(screen);
            let last_task = task(screen, Program::ALL.len() - 1);
            assert!(launcher(screen).right() < task(screen, 0).x);
            assert!(bar.contains(last_task.x, last_task.y));
            assert!(last_task.right() <= clock(screen).x);
            assert_eq!(clock(screen).intersect(bar), clock(screen));
            let items = menu_item(screen, MENU.len() - 1);
            assert_eq!(items.intersect(menu(screen)), items);
        }
    }
}
