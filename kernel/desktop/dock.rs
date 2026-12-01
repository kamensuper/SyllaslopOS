//! The Dock: a bar along the top edge with the launcher, one task button
//! per open window and a tray clock, after Syllable's Dock. The launcher
//! drops a menu with a lettered banner, as menus of that era did.
use super::apps::Program;
use super::canvas::{self, Painter, Style};
use super::theme::{self, FACE_BOTTOM, FACE_TOP, INK, LINE, MENU_FACE, SHEEN, SOFT_LINE, WELL};
use super::icons::{self, Icon};
use crate::console::{Line, Tone};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::time::DateTime;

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

pub const MENU: [Item; 12] = [
    Item::Launch(Program::Terminal),
    Item::Launch(Program::Monitor),
    Item::Launch(Program::Calculator),
    Item::Launch(Program::Clock),
    Item::Launch(Program::Appearance),
    Item::Launch(Program::About),
    Item::Launch(Program::Doom),
    Item::Launch(Program::Browser),
    Item::Launch(Program::Files),
    Item::Launch(Program::Editor),
    Item::Reboot,
    Item::Halt,
];

/// What the Dock shows. The appserver builds one per paint.
pub struct DockView {
    pub menu: Option<usize>,
    /// Open windows in Dock order (a program can appear more than once).
    pub tasks: [Option<Program>; 24],
    pub focused: Option<Program>,
    pub clock: Option<DateTime>,
    /// What shows through the glass.
    pub wallpaper: canvas::Wallpaper,
    /// The task tile under the pointer, which shows its full title.
    pub hover: Option<usize>,
    /// The pointer rests on the clock: show the long date and zone.
    pub clock_hover: bool,
}

/// The smoke the Dock's glass is tinted with, and how strongly.
const SMOKE: Color = Color(16, 18, 28);
const TINT: u8 = 178;
/// Text and glyphs on the glass.
const GLASS_INK: Color = Color(236, 236, 242);
const GLASS_DIM: Color = Color(170, 172, 186);

/// The glass at (x, y): the wallpaper behind it, smoked, with a sheen on
/// the half facing the light. Windows never pass under the Dock, so the
/// wallpaper is all that can be behind it.
fn glass(screen: Rect, bar: Rect, wallpaper: canvas::Wallpaper, x: u32, y: u32) -> Color {
    let prefs = super::prefs::get();
    let behind = match (wallpaper.photo(), prefs.custom_wall) {
        (Some(photo), false) => {
            let map = photo.mapping(screen, super::photo::Scale::of(prefs.scale));
            photo.at(&map, x, y).unwrap_or_else(|| photo.matte())
        }
        _ => wallpaper.at(screen, y),
    };
    let smoked = mix(behind, SMOKE, TINT);
    let row = y.saturating_sub(bar.y);
    let half = bar.h / 2;
    if row < half {
        mix(smoked, Color(255, 255, 255), (22 * (half - row) / half.max(1)) as u8)
    } else {
        smoked
    }
}

/// The glass tone of row `y`, for anti-aliased edges drawn on it.
fn glass_row(screen: Rect, bar: Rect, wallpaper: canvas::Wallpaper, y: u32) -> Color {
    let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
    for i in 0..8 {
        let c = glass(screen, bar, wallpaper, bar.w * (2 * i + 1) / 16, y);
        r += c.0 as u32;
        g += c.1 as u32;
        b += c.2 as u32;
    }
    Color((r / 8) as u8, (g / 8) as u8, (b / 8) as u8)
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

/// The tray with the clock; wider when it shows the date or 12-hour time.
pub fn clock(screen: Rect) -> Rect {
    // Measured on the widest text the current settings can show.
    let prefs = super::prefs::get();
    let widest = crate::time::DateTime { year: 2026, month: 9, day: 30, weekday: 2, hour: 23, minute: 58, second: 58, offset: 0 };
    let mut buf = [0u8; 40];
    let mut out = crate::time::Out::new(&mut buf);
    if prefs.show_date {
        let _ = crate::time::write_short_date(&mut out, &widest);
        let _ = core::fmt::Write::write_str(&mut out, "  ");
    }
    let _ = crate::time::write_time(&mut out, &widest, prefs.hour12, prefs.seconds);
    // The tray text is drawn bold, so measure it in the bold face.
    let w = (super::sans::BOLD.width(out.text()) + 24).max(TRAY_W);
    Rect::new(screen.w.saturating_sub(w + 4), bar(screen).y + 4, w, HEIGHT - 8)
}

/// Task button `slot` when `count` windows are open. Buttons share the
/// room between the launcher and the tray.
pub fn task(screen: Rect, slot: usize, count: usize) -> Rect {
    let start = LAUNCHER_W + 12;
    let room = clock(screen).x.saturating_sub(start + 8);
    let width = (room / count.max(1) as u32).min(TASK_MAX);
    Rect::new(start + slot as u32 * width, bar(screen).y + 4, width.saturating_sub(4), HEIGHT - 8)
}

/// The tooltip under (or above, for a bottom Dock) task `slot`, sized to
/// `title` in the interface font.
pub fn tooltip(screen: Rect, slot: usize, count: usize, title: &[u8]) -> Rect {
    let tile = task(screen, slot, count);
    let w = (super::sans::REGULAR.width(title) + 16).min(screen.w);
    let h = 22;
    let x = (tile.x + tile.w / 2).saturating_sub(w / 2).min(screen.w.saturating_sub(w));
    let bar = bar(screen);
    let y = if bar.y == 0 { bar.bottom() + 4 } else { bar.y.saturating_sub(h + 4) };
    Rect::new(x, y, w, h)
}

/// "Tuesday, 1 December 2026  UTC+3", for the clock's tooltip.
pub fn clock_tip_text(time: &DateTime, buf: &mut [u8]) -> usize {
    let mut out = crate::time::Out::new(buf);
    let _ = crate::time::write_long_date(&mut out, time);
    let _ = core::fmt::Write::write_str(&mut out, "  ");
    let _ = crate::time::write_zone(&mut out, time.offset);
    out.len
}

/// Where the clock's tooltip goes: right-aligned with the tray, outside the bar.
pub fn clock_tooltip(screen: Rect, text: &[u8]) -> Rect {
    let tray = clock(screen);
    let w = (super::sans::REGULAR.width(text) + 16).min(screen.w);
    let h = 22;
    let bar = bar(screen);
    let y = if bar.y == 0 { bar.bottom() + 4 } else { bar.y.saturating_sub(h + 4) };
    Rect::new(tray.right().saturating_sub(w), y, w, h)
}

const CELL_W: u32 = 30;
const CELL_H: u32 = 24;
const CAL_W: u32 = 7 * CELL_W + 16;
const CAL_H: u32 = 36 + 20 + 6 * CELL_H + 10;

/// The month calendar that opens from the clock, under (or over) the tray.
pub fn calendar_frame(screen: Rect) -> Rect {
    let tray = clock(screen);
    let x = tray.right().saturating_sub(CAL_W).min(screen.w.saturating_sub(CAL_W));
    let bar = bar(screen);
    let y = if bar.y == 0 { bar.bottom() + 4 } else { bar.y.saturating_sub(CAL_H + 4) };
    Rect::new(x, y, CAL_W, CAL_H)
}

pub fn calendar_prev(frame: Rect) -> Rect {
    Rect::new(frame.x + 8, frame.y + 8, 26, 22)
}

pub fn calendar_next(frame: Rect) -> Rect {
    Rect::new(frame.right().saturating_sub(34), frame.y + 8, 26, 22)
}

/// The cell of `day` in the grid for `year`/`month` (weeks start on Monday).
pub fn calendar_cell(frame: Rect, year: i32, month: u8, day: u8) -> Rect {
    let first = crate::time::weekday(crate::time::days_from_civil(year, month, 1)) as u32;
    let index = first + u32::from(day) - 1;
    Rect::new(frame.x + 8 + (index % 7) * CELL_W, frame.y + 56 + (index / 7) * CELL_H, CELL_W, CELL_H)
}

/// The month after (`step` 1) or before (`step` -1) `year`/`month`.
pub fn step_month(year: i32, month: u8, step: i32) -> (i32, u8) {
    let index = year * 12 + i32::from(month) - 1 + step;
    (index.div_euclid(12), (index.rem_euclid(12) + 1) as u8)
}

pub fn draw_calendar(painter: &mut Painter<'_>, frame: Rect, year: i32, month: u8, today: Option<DateTime>, style: &Style) {
    if !painter.visible(frame) {
        return;
    }
    painter.fill(frame.inset(2), MENU_FACE);
    painter.outline(frame, LINE);
    painter.edges(frame.inset(1), SHEEN, SOFT_LINE);
    let mut buf = [0u8; 24];
    let mut title = crate::time::Out::new(&mut buf);
    let _ = core::fmt::Write::write_fmt(&mut title, format_args!("{} {}", crate::time::MONTHS_LONG[(month as usize + 11) % 12], year));
    let head = Rect::new(frame.x + 40, frame.y + 12, frame.w.saturating_sub(80), SMALL.h);
    painter.text(canvas::centred(head, title.text(), &SMALL), title.text(), &SMALL, 1, INK, MENU_FACE);
    painter.button(calendar_prev(frame), b"<", canvas::FACE, INK, false);
    painter.button(calendar_next(frame), b">", canvas::FACE, INK, false);
    for (i, name) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        let cell = Rect::new(frame.x + 8 + i as u32 * CELL_W, frame.y + 38, CELL_W, SMALL.h);
        let ink = if i >= 5 { Color(170, 60, 60) } else { Color(110, 110, 120) };
        painter.text(canvas::centred(cell, name.as_bytes(), &SMALL), name.as_bytes(), &SMALL, 1, ink, MENU_FACE);
    }
    for day in 1..=crate::time::month_len(year, month) {
        let cell = calendar_cell(frame, year, month, day);
        let is_today = today.is_some_and(|t| (t.year, t.month, t.day) == (year, month, day));
        let (ink, face) = if is_today { (style.select_ink, style.select) } else { (INK, MENU_FACE) };
        if is_today {
            painter.fill(cell.inset(2), face);
        }
        let mut digits = [0u8; 4];
        let n = crate::web::format_number(i64::from(day), &mut digits);
        painter.text(canvas::centred(cell, &digits[..n], &SMALL), &digits[..n], &SMALL, 1, ink, face);
    }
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
        let wall = view.wallpaper;
        let clip = painter.clip.intersect(bar);
        let mut line = [Color(0, 0, 0); 256];
        for y in clip.y..clip.bottom() {
            let mut x = clip.x;
            while x < clip.right() {
                let n = (clip.right() - x).min(256);
                for i in 0..n {
                    line[i as usize] = glass(screen, bar, wall, x + i, y);
                }
                painter.pixels(x, y, &line[..n as usize]);
                x += n;
            }
        }
        // A bright rim on the edge facing the desktop, a dark one outside.
        let (rim, outer) = if bar.y == 0 { (bar.bottom() - 1, bar.y) } else { (bar.y, bar.bottom() - 1) };
        painter.fill(Rect::new(0, rim, bar.w, 1), Color(120, 124, 140));
        painter.fill(Rect::new(0, outer, bar.w, 1), Color(4, 4, 8));
        let back = |y: u32| glass_row(screen, bar, wall, y);

        // The launcher: the Syllaslop planet and the wordmark, lit with
        // the accent while its menu is open.
        let button = launcher(screen);
        if view.menu.is_some() {
            theme::rounded(painter, button, mix(style.select, SMOKE, 60), mix(style.select, SHEEN, 50), style.select);
        }
        let lit = theme::rounded_back(button, mix(style.select, SHEEN, 50), style.select);
        let back_l: &dyn Fn(u32) -> Color = if view.menu.is_some() { &lit } else { &back };
        canvas::emblem(painter, (button.x + 14) as i32, (button.y + button.h / 2) as i32, 7, back_l);
        painter.label(
            Rect::new(button.x + 30, button.y + (button.h - SMALL.h) / 2 + 1, button.w - 32, SMALL.h),
            b"Syllaslop",
            &SMALL,
            GLASS_INK,
            Some(Color(0, 0, 0)),
            true,
            back_l,
        );
        painter.fill(Rect::new(button.right() + 5, bar.y + 8, 1, bar.h - 16), Color(70, 72, 88));

        // Tasks: every open window, lit when focused, with a running pip.
        let count = view.tasks.iter().flatten().count();
        for (slot, &program) in view.tasks.iter().flatten().enumerate() {
            let rect = task(screen, slot, count);
            if rect.w < 24 {
                continue;
            }
            let focused = view.focused == Some(program);
            let tile_top = mix(back(rect.y), SHEEN, if focused { 70 } else { 24 });
            let tile_bottom = mix(back(rect.bottom()), SHEEN, if focused { 30 } else { 6 });
            theme::rounded(painter, rect, if focused { Color(150, 154, 172) } else { Color(64, 66, 80) }, tile_top, tile_bottom);
            let inside = theme::rounded_back(rect, tile_top, tile_bottom);
            icons::draw(painter, Icon::of(program), rect.x + 6, rect.y + (rect.h - 16) / 2, 16, &inside);
            painter.label(
                Rect::new(rect.x + 28, rect.y + (rect.h - SMALL.h) / 2 + 1, rect.w.saturating_sub(34), SMALL.h),
                program.title().as_bytes(),
                &SMALL,
                if focused { Color(255, 255, 255) } else { GLASS_DIM },
                Some(Color(0, 0, 0)),
                focused,
                &inside,
            );
            // The pip: accent and wide for the focused window, a dot for others.
            let pip_y = if bar.y == 0 { rect.bottom() + 1 } else { rect.y - 3 };
            if focused {
                painter.fill(Rect::new(rect.x + rect.w / 2 - 9, pip_y, 18, 2), style.select);
                painter.fill(Rect::new(rect.x + rect.w / 2 - 5, pip_y, 10, 2), mix(style.select, SHEEN, 120));
            } else {
                painter.fill(Rect::new(rect.x + rect.w / 2 - 1, pip_y, 3, 2), GLASS_DIM);
            }
        }

        // The hovered task's full title, on smoked glass outside the bar.
        if let Some(program) = view.hover.and_then(|slot| view.tasks.iter().flatten().nth(slot)) {
            let slot = view.hover.unwrap();
            let title = program.title().as_bytes();
            let tip = tooltip(screen, slot, count, title);
            let (top, bottom) = (Color(40, 42, 56), Color(22, 24, 34));
            theme::rounded(painter, tip, Color(110, 114, 132), top, bottom);
            let back = theme::rounded_back(tip, top, bottom);
            painter.label(Rect::new(tip.x + 8, tip.y + (tip.h - SMALL.h) / 2 + 1, tip.w - 12, SMALL.h), title, &SMALL, GLASS_INK, None, false, &back);
        }

        // The tray: a recessed well with the clock.
        let tray = clock(screen);
        let (top, bottom) = (mix(SMOKE, Color(0, 0, 0), 120), mix(SMOKE, Color(40, 44, 60), 120));
        theme::rounded(painter, tray, Color(2, 2, 6), top, bottom);
        painter.fill(Rect::new(tray.x + 2, tray.bottom() - 1, tray.w - 4, 1), Color(96, 100, 118));
        let prefs = super::prefs::get();
        let mut buf = [0u8; 40];
        let mut out = crate::time::Out::new(&mut buf);
        match view.clock {
            Some(time) => {
                if prefs.show_date {
                    let _ = crate::time::write_short_date(&mut out, &time);
                    let _ = core::fmt::Write::write_str(&mut out, "  ");
                }
                let _ = crate::time::write_time(&mut out, &time, prefs.hour12, prefs.seconds);
            }
            None => {
                let _ = core::fmt::Write::write_str(&mut out, "--:--");
            }
        }
        let text = out.text();
        let back_t = theme::rounded_back(tray, top, bottom);
        // Centred by its bold width, the face it is drawn in.
        let w = super::sans::BOLD.width(text);
        let at = canvas::centred(tray, text, &SMALL);
        let x = tray.x + tray.w.saturating_sub(w) / 2;
        painter.label(Rect::new(x, at.y + 1, w + 2, at.h), text, &SMALL, Color(250, 226, 160), None, true, &back_t);
    }

    // The clock's tooltip hangs below (or above) the bar, so it is drawn
    // whether or not the bar itself is being repainted.
    // Resting on the clock: the long date and the zone.
    if let (true, Some(time)) = (view.clock_hover, view.clock) {
        let mut buf = [0u8; 64];
        let n = clock_tip_text(&time, &mut buf);
        let tip = clock_tooltip(screen, &buf[..n]);
        let (top, bottom) = (Color(40, 42, 56), Color(22, 24, 34));
        theme::rounded(painter, tip, Color(110, 114, 132), top, bottom);
        let back = theme::rounded_back(tip, top, bottom);
        painter.label(Rect::new(tip.x + 8, tip.y + (tip.h - SMALL.h) / 2 + 1, tip.w - 12, SMALL.h), &buf[..n], &SMALL, GLASS_INK, None, false, &back);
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
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_tray_fits_its_bold_text_in_every_setting() {
        let screen = Rect::new(0, 0, 1024, 768);
        let widest = DateTime { year: 2026, month: 9, day: 30, weekday: 2, hour: 23, minute: 58, second: 58, offset: 0 };
        for bits in 0..8u8 {
            let mut p = super::super::prefs::Prefs::DEFAULT;
            (p.show_date, p.hour12, p.seconds) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            super::super::prefs::set(p);
            let mut buf = [0u8; 40];
            let mut out = crate::time::Out::new(&mut buf);
            if p.show_date {
                let _ = crate::time::write_short_date(&mut out, &widest);
                let _ = core::fmt::Write::write_str(&mut out, "  ");
            }
            let _ = crate::time::write_time(&mut out, &widest, p.hour12, p.seconds);
            assert!(super::super::sans::BOLD.width(out.text()) + 8 <= clock(screen).w, "{bits:03b}");
        }
        super::super::prefs::set(super::super::prefs::Prefs::DEFAULT);
    }

    #[test]
    fn the_calendar_lays_out_months_from_monday() {
        let screen = Rect::new(0, 0, 1024, 768);
        let frame = calendar_frame(screen);
        assert_eq!(frame.intersect(screen), frame, "on screen");
        // 1 December 2026 is a Tuesday: second column, first row.
        let first = calendar_cell(frame, 2026, 12, 1);
        assert_eq!(((first.x - frame.x - 8) / CELL_W, (first.y - frame.y - 56) / CELL_H), (1, 0));
        // 31 December 2026 is a Thursday in the fifth row.
        let last = calendar_cell(frame, 2026, 12, 31);
        assert_eq!(((last.x - frame.x - 8) / CELL_W, (last.y - frame.y - 56) / CELL_H), (3, 4));
        // A month starting on Sunday with 31 days needs the sixth row; it fits.
        let edge = calendar_cell(frame, 2026, 3, 31);
        assert!(edge.bottom() <= frame.bottom(), "March 2026 starts on a Sunday");
        assert_eq!(step_month(2026, 12, 1), (2027, 1));
        assert_eq!(step_month(2027, 1, -1), (2026, 12));
        assert_eq!(step_month(2026, 6, -7), (2025, 11));
    }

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
