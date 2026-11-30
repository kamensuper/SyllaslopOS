//! The Dock: a bar along the top edge with the launcher, one task button
//! per open window and a tray clock, after Syllable's Dock. The launcher
//! drops a menu with a lettered banner, as menus of that era did.
use super::apps::Program;
use super::canvas::{self, Painter, Style};
use super::theme::{self, FACE_BOTTOM, FACE_TOP, INK, LINE, MENU_FACE, SHEEN, SOFT_LINE, WELL};
use super::icons::{self, Icon};
use crate::console::{Line, Tone};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::rtc::Time;

pub const HEIGHT: u32 = 34;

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

pub fn bar(screen: Rect) -> Rect {
    let y = if super::prefs::get().dock_bottom { screen.h.saturating_sub(HEIGHT) } else { 0 };
    Rect::new(0, y, screen.w, HEIGHT)
}

/// The screen apart from the Dock: where windows and icons live.
pub fn work(screen: Rect) -> Rect {
    let h = screen.h.saturating_sub(HEIGHT);
    if super::prefs::get().dock_bottom {
        Rect::new(0, 0, screen.w, h)
    } else {
        Rect::new(0, HEIGHT, screen.w, h)
    }
}

pub fn launcher(screen: Rect) -> Rect {
    Rect::new(4, bar(screen).y + 4, LAUNCHER_W, HEIGHT - 8)
}

pub fn clock(screen: Rect) -> Rect {
    Rect::new(screen.w.saturating_sub(TRAY_W + 4), bar(screen).y + 4, TRAY_W, HEIGHT - 8)
}

/// Task button `slot` when `count` windows are open. Buttons share the
/// room between the launcher and the tray.
pub fn task(screen: Rect, slot: usize, count: usize) -> Rect {
    let start = LAUNCHER_W + 12;
    let room = clock(screen).x.saturating_sub(start + 8);
    let width = (room / count.max(1) as u32).min(TASK_MAX);
    Rect::new(start + slot as u32 * width, bar(screen).y + 4, width.saturating_sub(4), HEIGHT - 8)
}

pub fn menu(screen: Rect) -> Rect {
    let h = 8 + MENU.len() as u32 * ROW + SEPARATOR;
    let bar = bar(screen);
    let y = if bar.y > 0 { (bar.y + 2).saturating_sub(h) } else { HEIGHT - 2 };
    Rect::new(4, y, 228, h)
}

pub fn menu_item(screen: Rect, index: usize) -> Rect {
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
        painter.gradient(bar, FACE_TOP, FACE_BOTTOM);
        if bar.y == 0 {
            painter.fill(Rect::new(0, 0, bar.w, 1), SHEEN);
            painter.fill(Rect::new(0, bar.bottom() - 2, bar.w, 1), SOFT_LINE);
            painter.fill(Rect::new(0, bar.bottom() - 1, bar.w, 1), LINE);
        } else {
            painter.fill(Rect::new(0, bar.y, bar.w, 1), LINE);
            painter.fill(Rect::new(0, bar.y + 1, bar.w, 1), SHEEN);
        }

        let button = launcher(screen);
        let open = view.menu.is_some();
        let (top, bottom) = if open {
            (mix(MENU_FACE, style.select, 50), mix(FACE_BOTTOM, style.select, 80))
        } else {
            (MENU_FACE, FACE_BOTTOM)
        };
        theme::rounded(painter, button, SOFT_LINE, top, bottom);
        let back = theme::rounded_back(button, top, bottom);
        icons::draw(painter, Icon::Logo, button.x + 6, button.y + 5, 16, &back);
        painter.label(
            Rect::new(button.x + 28, button.y + 5, button.w - 32, SMALL.h),
            b"Syllaslop",
            &SMALL,
            INK,
            None,
            false,
            &back,
        );

        let count = view.tasks.iter().flatten().count();
        for (slot, &program) in view.tasks.iter().flatten().enumerate() {
            let rect = task(screen, slot, count);
            if rect.w < 24 {
                continue;
            }
            let focused = view.focused == Some(program);
            let (top, bottom, edge) = if focused {
                (MENU_FACE, WELL, SOFT_LINE)
            } else {
                (FACE_TOP, FACE_BOTTOM, mix(SOFT_LINE, FACE_BOTTOM, 110))
            };
            theme::rounded(painter, rect, edge, top, bottom);
            if focused {
                // The focused window's task carries the scheme's accent.
                painter.fill(
                    Rect::new(rect.x + 4, rect.bottom() - 3, rect.w.saturating_sub(8), 2),
                    style.select,
                );
            }
            let back = theme::rounded_back(rect, top, bottom);
            icons::draw(painter, Icon::of(program), rect.x + 5, rect.y + 5, 16, &back);
            painter.label(
                Rect::new(rect.x + 26, rect.y + 5, rect.w.saturating_sub(30), SMALL.h),
                program.title().as_bytes(),
                &SMALL,
                INK,
                None,
                false,
                &back,
            );
        }

        let tray = clock(screen);
        let (top, bottom) = (WELL, mix(WELL, SHEEN, 90));
        theme::rounded(painter, tray, SOFT_LINE, top, bottom);
        let label = match view.clock {
            Some(time) => Line::format(
                Tone::Text,
                format_args!("{:02}:{:02}{}", time.hour, time.minute, Seconds(time.second)),
            ),
            None => Line::format(Tone::Text, format_args!("--:--")),
        };
        let text = label.bytes();
        let back = theme::rounded_back(tray, top, bottom);
        painter.label(canvas::centred(tray, text, &SMALL), text, &SMALL, INK, None, false, &back);
    }

    let Some(selected) = view.menu else {
        return;
    };
    let frame = menu(screen);
    if !painter.visible(frame) {
        return;
    }
    painter.fill(frame.inset(2), MENU_FACE);
    painter.outline(frame, LINE);
    painter.edges(frame.inset(1), SHEEN, SOFT_LINE);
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
        row(painter, rect, item.icon(), item.label().as_bytes(), index == selected, style);
    }
}

/// The desktop's right-click menu: the programs worth opening from the
/// desktop itself.
pub const CONTEXT: [Program; 6] = [
    Program::Files,
    Program::Browser,
    Program::Terminal,
    Program::Monitor,
    Program::Appearance,
    Program::About,
];

const CONTEXT_W: u32 = 184;

/// Where the context menu opens for a right click at (x, y): below and to
/// the right of the pointer, pushed back inside the screen and below the
/// Dock.
pub fn context_frame(screen: Rect, x: u32, y: u32) -> Rect {
    let h = 8 + CONTEXT.len() as u32 * ROW;
    let x = x.min(screen.w.saturating_sub(CONTEXT_W));
    let work = work(screen);
    let y = y.max(work.y).min(work.bottom().saturating_sub(h));
    Rect::new(x, y, CONTEXT_W, h)
}

pub const fn context_item(frame: Rect, index: usize) -> Rect {
    Rect::new(frame.x + 4, frame.y + 4 + index as u32 * ROW, frame.w - 8, ROW)
}

/// One menu row: an icon and a label, lit when `chosen`.
fn row(painter: &mut Painter<'_>, rect: Rect, icon: Icon, label: &[u8], chosen: bool, style: &Style) {
    let (top, bottom) = (mix(style.select, SHEEN, 40), style.select);
    if chosen {
        theme::rounded(painter, rect, mix(style.select, LINE, 70), top, bottom);
    }
    let lit = theme::rounded_back(rect, top, bottom);
    let plain = |_: u32| MENU_FACE;
    let back: &dyn Fn(u32) -> Color = if chosen { &lit } else { &plain };
    let ink = if chosen { style.select_ink } else { INK };
    icons::draw(painter, icon, rect.x + 4, rect.y + 4, 16, back);
    painter.label(
        Rect::new(rect.x + 28, rect.y + 4, rect.w.saturating_sub(32), SMALL.h),
        label,
        &SMALL,
        ink,
        None,
        false,
        back,
    );
}

pub fn draw_context(painter: &mut Painter<'_>, frame: Rect, selected: Option<usize>, style: &Style) {
    if !painter.visible(frame) {
        return;
    }
    painter.fill(frame.inset(2), MENU_FACE);
    painter.outline(frame, LINE);
    painter.edges(frame.inset(1), SHEEN, SOFT_LINE);
    for (index, &program) in CONTEXT.iter().enumerate() {
        let rect = context_item(frame, index);
        row(painter, rect, Icon::of(program), program.title().as_bytes(), selected == Some(index), style);
    }
}

/// ":ss" when the clock shows seconds.
struct Seconds(u8);

impl core::fmt::Display for Seconds {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if super::prefs::get().seconds {
            write!(f, ":{:02}", self.0)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_context_menu_stays_on_screen() {
        let screen = Rect::new(0, 0, 640, 480);
        for (x, y) in [(0, 0), (639, 479), (320, 10)] {
            let frame = context_frame(screen, x, y);
            assert_eq!(frame.intersect(screen), frame);
            assert!(frame.y >= HEIGHT);
        }
    }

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
