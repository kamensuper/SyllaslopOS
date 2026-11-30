//! The Dock: a bar along the top edge with the launcher, one task button
//! per open window and a tray clock, after Syllable's Dock. The launcher
//! drops a menu with a lettered banner, as menus of that era did.
use super::apps::Program;
use super::canvas::{self, Painter, Style, DARK, FACE, HIGHLIGHT, INK, SHADOW};
use super::icons::{self, Icon};
use crate::console::{Line, Tone};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::rtc::Time;

pub const HEIGHT: u32 = 34;

const BAR_TOP: Color = Color(242, 240, 236);
const BAR_BOTTOM: Color = Color(194, 191, 184);
const TRAY: Color = Color(204, 201, 194);
const PRESSED: Color = Color(236, 234, 230);
const LAUNCHER_W: u32 = 116;
const TRAY_W: u32 = 72;
const TASK_MAX: u32 = 168;
const ROW: u32 = 24;
const SEPARATOR: u32 = 9;
const BANNER: u32 = 24;
/// Menu entries before the separator: the programs.
const PROGRAMS: usize = 7;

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
            Self::Reboot => "Restart",
            Self::Halt => "Shut Down",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Launch(program) => Icon::of(program),
            Self::Reboot => Icon::Restart,
            Self::Halt => Icon::Shutdown,
        }
    }
}

pub const MENU: [Item; 9] = [
    Item::Launch(Program::Terminal),
    Item::Launch(Program::Monitor),
    Item::Launch(Program::Calculator),
    Item::Launch(Program::Clock),
    Item::Launch(Program::Appearance),
    Item::Launch(Program::About),
    Item::Launch(Program::Doom),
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
    Rect::new(4, 4, LAUNCHER_W, HEIGHT - 8)
}

pub const fn clock(screen: Rect) -> Rect {
    Rect::new(screen.w.saturating_sub(TRAY_W + 4), 4, TRAY_W, HEIGHT - 8)
}

/// Task button `slot` when `count` windows are open. Buttons share the
/// room between the launcher and the tray.
pub fn task(screen: Rect, slot: usize, count: usize) -> Rect {
    let start = LAUNCHER_W + 12;
    let room = clock(screen).x.saturating_sub(start + 8);
    let width = (room / count.max(1) as u32).min(TASK_MAX);
    Rect::new(start + slot as u32 * width, 4, width.saturating_sub(4), HEIGHT - 8)
}

pub const fn menu(_: Rect) -> Rect {
    Rect::new(4, HEIGHT - 2, 228, 8 + MENU.len() as u32 * ROW + SEPARATOR)
}

pub const fn menu_item(screen: Rect, index: usize) -> Rect {
    let frame = menu(screen);
    let gap = if index >= PROGRAMS { SEPARATOR } else { 0 };
    Rect::new(
        frame.x + BANNER + 4,
        frame.y + 4 + index as u32 * ROW + gap,
        frame.w - BANNER - 8,
        ROW,
    )
}

pub fn draw(painter: &mut Painter<'_>, screen: Rect, style: &Style, view: &DockView) {
    let bar = bar(screen);
    if painter.visible(bar) {
        painter.gradient(bar, BAR_TOP, BAR_BOTTOM);
        painter.fill(Rect::new(0, 0, bar.w, 1), HIGHLIGHT);
        painter.fill(Rect::new(0, bar.bottom() - 2, bar.w, 1), SHADOW);
        painter.fill(Rect::new(0, bar.bottom() - 1, bar.w, 1), DARK);

        let button = launcher(screen);
        let open = view.menu.is_some();
        let face = if open { mix(FACE, style.select, 48) } else { FACE };
        painter.fill(button.inset(2), face);
        painter.bevel(button, !open);
        let shift = u32::from(open);
        let back = |_: u32| face;
        icons::draw(painter, Icon::Logo, button.x + 6 + shift, button.y + 5 + shift, 16, &back);
        painter.label(
            Rect::new(button.x + 28 + shift, button.y + 5 + shift, button.w - 32, SMALL.h),
            b"Syllaslop",
            &SMALL,
            INK,
            None,
            true,
            &back,
        );

        let count = view.tasks.iter().flatten().count();
        for (slot, &program) in view.tasks.iter().flatten().enumerate() {
            let rect = task(screen, slot, count);
            if rect.w < 24 {
                continue;
            }
            let focused = view.focused == Some(program);
            let face = if focused { PRESSED } else { FACE };
            painter.fill(rect.inset(2), face);
            painter.bevel(rect, !focused);
            let shift = u32::from(focused);
            let back = |_: u32| face;
            icons::draw(painter, Icon::of(program), rect.x + 5 + shift, rect.y + 5 + shift, 16, &back);
            painter.label(
                Rect::new(rect.x + 26 + shift, rect.y + 5 + shift, rect.w.saturating_sub(30), SMALL.h),
                program.title().as_bytes(),
                &SMALL,
                INK,
                None,
                false,
                &back,
            );
        }

        let tray = clock(screen);
        painter.fill(tray.inset(1), TRAY);
        painter.edges(tray, SHADOW, HIGHLIGHT);
        let label = match view.clock {
            Some(time) => Line::format(
                Tone::Text,
                format_args!("{:02}:{:02}", time.hour, time.minute),
            ),
            None => Line::format(Tone::Text, format_args!("--:--")),
        };
        let text = label.bytes();
        painter.text(canvas::centred(tray, text, &SMALL), text, &SMALL, 1, INK, TRAY);
    }

    let Some(selected) = view.menu else {
        return;
    };
    let frame = menu(screen);
    if !painter.visible(frame) {
        return;
    }
    painter.fill(frame.inset(2), FACE);
    painter.outline(frame, DARK);
    painter.edges(frame.inset(1), HIGHLIGHT, SHADOW);
    let banner = Rect::new(frame.x + 2, frame.y + 2, BANNER, frame.h - 4);
    painter.gradient(banner, style.title_bottom, style.title_top);
    let back = |y: u32| canvas::shade(banner, style.title_bottom, style.title_top, y);
    for (index, letter) in b"SYLLASLOP".iter().enumerate() {
        let y = banner.y + 6 + index as u32 * 19;
        if y + SMALL.h + 26 > banner.bottom() {
            break;
        }
        painter.label(
            Rect::new(banner.x + (BANNER - SMALL.w) / 2 - 1, y, SMALL.w + 2, SMALL.h),
            core::slice::from_ref(letter),
            &SMALL,
            style.title_ink,
            style.title_shadow,
            true,
            &back,
        );
    }
    icons::draw(painter, Icon::Logo, banner.x + 4, banner.bottom() - 21, 16, &back);

    for (index, item) in MENU.iter().enumerate() {
        let rect = menu_item(screen, index);
        if index == PROGRAMS {
            painter.separator(rect.x, rect.y - SEPARATOR / 2 - 1, rect.w);
        }
        let chosen = index == selected;
        let (face, ink) = if chosen {
            (style.select, style.select_ink)
        } else {
            (FACE, INK)
        };
        if chosen {
            painter.fill(rect, face);
        }
        let back = |_: u32| face;
        icons::draw(painter, item.icon(), rect.x + 4, rect.y + 4, 16, &back);
        painter.text(
            Rect::new(rect.x + 28, rect.y + 4, rect.w - 32, SMALL.h),
            item.label().as_bytes(),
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
    fn dock_parts_fit_the_narrowest_display() {
        for screen in [
            Rect::new(0, 0, 640, 480),
            Rect::new(0, 0, 800, 600),
            Rect::new(0, 0, 1024, 768),
        ] {
            let bar = bar(screen);
            let count = Program::ALL.len();
            let first = task(screen, 0, count);
            let last = task(screen, count - 1, count);
            assert!(launcher(screen).right() < first.x);
            assert!(last.right() <= clock(screen).x);
            assert!(last.w >= 24);
            assert_eq!(clock(screen).intersect(bar), clock(screen));
            let items = menu_item(screen, MENU.len() - 1);
            assert_eq!(items.intersect(menu(screen)), items);
            assert!(menu(screen).bottom() <= screen.h);
        }
        assert_eq!(MENU[5], Item::Launch(Program::About));
    }
}
