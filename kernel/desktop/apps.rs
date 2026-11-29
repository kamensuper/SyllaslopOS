//! The native programs. Each draws only inside the content rectangle its
//! decorator grants and answers the appserver's messages with a `Reply`.
//! They reuse the console: Terminal is the SLC state machine itself,
//! System Monitor runs the console's inspection commands, Calculator its
//! evaluator, and Appearance its `theme` command.
use super::accessories::{self, Calculator};
use super::canvas::{
    self, on_dark, on_light, Painter, Style, Wallpaper, DARK, FACE, FACE_DARK, FIELD, GHOST,
    HIGHLIGHT, INK, LIGHT, MUTED_DARK, PAPER, SCHEMES, SHADOW, TERM_BACK,
};
use crate::console::{self, Console, Line, Services, Tone, View};
use crate::graphics::{Rect, BODY, MAX_SCALE, SMALL};
use crate::input::Key;
use crate::rtc::Time;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Program {
    Terminal,
    Monitor,
    Calculator,
    Clock,
    Appearance,
    About,
}

impl Program {
    pub const ALL: [Self; 6] = [
        Self::Terminal,
        Self::Monitor,
        Self::Calculator,
        Self::Clock,
        Self::Appearance,
        Self::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Monitor => "System Monitor",
            Self::Calculator => "Calculator",
            Self::Clock => "Clock",
            Self::Appearance => "Appearance",
            Self::About => "About Syllaslop",
        }
    }

    /// The lowercase name used in COM1 window events.
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Monitor => "monitor",
            Self::Calculator => "calculator",
            Self::Clock => "clock",
            Self::Appearance => "appearance",
            Self::About => "about",
        }
    }

    /// The preferred frame size, decorations included.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Terminal => (648, 430),
            Self::Monitor => (488, 360),
            Self::Calculator => (236, 316),
            Self::Clock => (228, 268),
            Self::Appearance => (380, 316),
            Self::About => (420, 290),
        }
    }

    /// Where a `w` x `h` frame opens inside `area`: each program has its
    /// own place, so a fresh desktop does not stack windows on one spot.
    pub fn place(self, area: Rect, w: u32, h: u32) -> (u32, u32) {
        let right = area.right().saturating_sub(w);
        let bottom = area.bottom().saturating_sub(h);
        let (x, y) = match self {
            Self::Terminal => (area.x + 112, area.y + 18),
            Self::Monitor => (right.saturating_sub(16), area.y + 30),
            Self::Calculator => (right.saturating_sub(18), bottom.saturating_sub(14)),
            Self::Clock => (right.saturating_sub(270), bottom.saturating_sub(30)),
            Self::Appearance => (area.x + 112, bottom.saturating_sub(14)),
            Self::About => (
                area.x + area.w.saturating_sub(w) / 2,
                area.y + area.h.saturating_sub(h) / 2,
            ),
        };
        (
            x.clamp(area.x, right.max(area.x)),
            y.clamp(area.y, bottom.max(area.y)),
        )
    }
}

/// A program's answer to one message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Ignored,
    Redraw,
    /// The Terminal's console changed in this way.
    Console(console::Change),
    /// The wallpaper changed: repaint everything.
    Restyle,
    /// The program asks for its window to close.
    Close,
}

const TABS: [(&str, &str); 4] = [
    ("System", "sysinfo"),
    ("Processor", "cpu"),
    ("Memory", "memory"),
    ("Devices", "devices"),
];

pub struct Monitor {
    console: Console,
    tab: usize,
}

impl Monitor {
    /// Show one tab by running its console command into a private console.
    fn select(&mut self, tab: usize, services: &Services) {
        self.tab = tab;
        self.console.clear();
        console::execute(&mut self.console, services, TABS[tab].1);
    }
}

pub struct Apps {
    pub terminal: Console,
    monitor: Monitor,
    calculator: Calculator,
    pub wallpaper: Wallpaper,
}

impl Apps {
    pub fn new() -> Self {
        Self {
            terminal: Console::new(),
            monitor: Monitor {
                console: Console::new(),
                tab: 0,
            },
            calculator: Calculator::new(),
            wallpaper: Wallpaper::Ocean,
        }
    }

    pub fn calculator(&self) -> &Calculator {
        &self.calculator
    }

    pub fn opened(&mut self, program: Program, services: &Services) {
        if program == Program::Monitor {
            self.monitor.select(self.monitor.tab, services);
        }
    }

    pub fn key(&mut self, program: Program, key: Key, services: &Services) -> Reply {
        match program {
            Program::Terminal => Reply::Console(self.terminal.event(key, services)),
            Program::Monitor => {
                let count = TABS.len();
                let tab = match key {
                    Key::Left => (self.monitor.tab + count - 1) % count,
                    Key::Right | Key::Tab => (self.monitor.tab + 1) % count,
                    _ => return Reply::Ignored,
                };
                self.monitor.select(tab, services);
                Reply::Redraw
            }
            Program::Calculator => self.calculator.key(key),
            Program::About => match key {
                Key::Enter | Key::Escape => Reply::Close,
                _ => Reply::Ignored,
            },
            Program::Clock | Program::Appearance => Reply::Ignored,
        }
    }

    pub fn click(
        &mut self,
        program: Program,
        content: Rect,
        x: u32,
        y: u32,
        services: &Services,
    ) -> Reply {
        match program {
            Program::Monitor => match (0..TABS.len()).find(|&tab| tab_rect(content, tab).contains(x, y)) {
                Some(tab) => {
                    self.monitor.select(tab, services);
                    Reply::Redraw
                }
                None => Reply::Ignored,
            },
            Program::Calculator => accessories::calculator_click(&mut self.calculator, content, x, y),
            Program::Appearance => self.appearance_click(content, x, y, services),
            Program::About if accessories::ok_button(content).contains(x, y) => Reply::Close,
            _ => Reply::Ignored,
        }
    }

    /// A scheme row runs the Terminal's `theme` command, so the console
    /// and the desktop agree; a wallpaper row changes the backdrop.
    fn appearance_click(&mut self, content: Rect, x: u32, y: u32, services: &Services) -> Reply {
        if let Some(index) = (0..SCHEMES.len()).find(|&i| accessories::scheme_row(content, i).contains(x, y)) {
            let theme = SCHEMES[index];
            if theme == self.terminal.theme {
                return Reply::Ignored;
            }
            self.terminal.fresh = 0;
            let command = Line::format(Tone::Text, format_args!("theme {}", theme.label()));
            return Reply::Console(console::execute(&mut self.terminal, services, command.text()));
        }
        if let Some(index) = (0..Wallpaper::ALL.len())
            .find(|&i| accessories::wallpaper_row(content, i).contains(x, y))
        {
            let wallpaper = Wallpaper::ALL[index];
            if wallpaper != self.wallpaper {
                self.wallpaper = wallpaper;
                return Reply::Restyle;
            }
        }
        Reply::Ignored
    }

    pub fn draw(
        &self,
        program: Program,
        painter: &mut Painter<'_>,
        content: Rect,
        style: &Style,
        clock: Option<Time>,
    ) {
        match program {
            Program::Terminal => terminal(painter, content, &self.terminal, style),
            Program::Monitor => monitor(painter, content, &self.monitor, style),
            Program::Calculator => accessories::calculator(painter, content, &self.calculator, style),
            Program::Clock => accessories::clock(painter, content, clock),
            Program::Appearance => {
                accessories::appearance(painter, content, self.terminal.theme, self.wallpaper, style)
            }
            Program::About => accessories::about(painter, content, style),
        }
    }
}

fn tab_rect(content: Rect, tab: usize) -> Rect {
    Rect::new(content.x + 8 + tab as u32 * 104, content.y + 8, 100, 24)
}

fn chunk(bytes: &[u8], offset: usize, cols: usize) -> &[u8] {
    let start = offset.min(bytes.len());
    &bytes[start..(start + cols).min(bytes.len())]
}

/// Wrap the console's current rows into display rows of `cols` bytes, as
/// `(line, byte offset)` pairs, top to bottom. Activity is anchored to the
/// newest line less `scroll` lines; other views start at their scroll
/// position or around the selection.
fn visual_rows(console: &Console, cols: usize, capacity: usize, out: &mut [(u8, u8)]) -> usize {
    let capacity = capacity.min(out.len());
    if capacity == 0 || cols == 0 {
        return 0;
    }
    let pieces = |index: usize| {
        console
            .row(index)
            .map_or(1, |line| line.bytes().len().max(1).div_ceil(cols))
    };
    let mut filled = 0;
    if console.view == View::Activity {
        let end = console.rows().saturating_sub(console.scroll);
        'lines: for index in (0..end).rev() {
            for piece in (0..pieces(index)).rev() {
                if filled == capacity {
                    break 'lines;
                }
                out[filled] = (index as u8, (piece * cols) as u8);
                filled += 1;
            }
        }
        out[..filled].reverse();
    } else {
        let start = if console.view.searchable() {
            console.selected.saturating_sub(capacity / 2)
        } else {
            console.scroll
        };
        'rows: for index in start..console.rows() {
            for piece in 0..pieces(index) {
                if filled == capacity {
                    break 'rows;
                }
                out[filled] = (index as u8, (piece * cols) as u8);
                filled += 1;
            }
        }
    }
    filled
}

fn terminal(painter: &mut Painter<'_>, frame: Rect, console: &Console, style: &Style) {
    painter.border(frame, 2, FACE);
    painter.bevel(frame.inset(2), false);
    let area = frame.inset(4);
    painter.fill(area, TERM_BACK);
    let scale = console.zoom.clamp(1, MAX_SCALE);
    let (cell, glyph) = (BODY.w * scale, BODY.h * scale);
    let line = glyph + 4 * scale;
    let inner = area.inset(8);
    let field = Rect::new(
        inner.x,
        inner.bottom().saturating_sub(glyph + 10),
        inner.w,
        glyph + 10,
    );
    let output = Rect::new(
        inner.x,
        inner.y,
        inner.w,
        field.y.saturating_sub(inner.y + 6),
    );
    let cols = (output.w / cell).max(1) as usize;
    let mut rows = [(0u8, 0u8); 64];
    let count = visual_rows(console, cols, (output.h / line) as usize, &mut rows);
    for (number, &(index, offset)) in rows[..count].iter().enumerate() {
        let Some(row) = console.row(usize::from(index)) else {
            continue;
        };
        let selected = console.view.searchable() && usize::from(index) == console.selected;
        let fore = if selected {
            style.accent
        } else {
            on_dark(row.tone, style)
        };
        painter.text(
            Rect::new(output.x, output.y + number as u32 * line, output.w, line),
            chunk(row.bytes(), usize::from(offset), cols),
            &BODY,
            scale,
            fore,
            TERM_BACK,
        );
    }

    painter.fill(field, FIELD);
    let y = field.y + 5;
    let (edit, symbol, placeholder) = match console.view {
        View::Activity => (
            &console.prompt,
            b">".as_slice(),
            b"type a command".as_slice(),
        ),
        View::Help => (
            &console.filter,
            b"/".as_slice(),
            b"find a command".as_slice(),
        ),
        View::History => (
            &console.filter,
            b"/".as_slice(),
            b"find in history".as_slice(),
        ),
        _ => {
            painter.text(
                Rect::new(field.x + 10, y, field.w.saturating_sub(20), glyph),
                b"esc  back",
                &BODY,
                scale,
                MUTED_DARK,
                FIELD,
            );
            return;
        }
    };
    painter.text(
        Rect::new(field.x + 10, y, cell, glyph),
        symbol,
        &BODY,
        scale,
        style.accent,
        FIELD,
    );
    let start_x = field.x + 10 + cell * 2;
    let width = field.right().saturating_sub(start_x + 8);
    let visible = (width / cell).max(1) as usize;
    let typed = edit.bytes();
    let first = edit.cursor.saturating_sub(visible - 1);
    let text = Rect::new(start_x, y, width, glyph);
    if typed.is_empty() {
        painter.text(text, placeholder, &BODY, scale, MUTED_DARK, FIELD);
    } else {
        painter.text(text, &typed[first.min(typed.len())..], &BODY, scale, LIGHT, FIELD);
    }
    let caret = start_x + (edit.cursor - first) as u32 * cell;
    if console.view == View::Activity {
        if let Some(suffix) = console.suggestion() {
            painter.text(
                Rect::new(caret, y, field.right().saturating_sub(caret + 8), glyph),
                suffix,
                &BODY,
                scale,
                GHOST,
                FIELD,
            );
        }
    }
    painter.fill(Rect::new(caret, y + 2, 1, glyph.saturating_sub(4)), style.accent);
}

fn monitor(painter: &mut Painter<'_>, area: Rect, monitor: &Monitor, style: &Style) {
    painter.fill(area, FACE);
    let panel = Rect::new(
        area.x + 6,
        area.y + 31,
        area.w.saturating_sub(12),
        area.h.saturating_sub(37),
    );
    painter.bevel(panel, true);
    for (tab, (label, _)) in TABS.iter().enumerate() {
        let base = tab_rect(area, tab);
        let chosen = tab == monitor.tab;
        // The chosen tab stands taller and runs into the panel below it.
        let rect = if chosen {
            Rect::new(base.x - 2, base.y - 3, base.w + 4, base.h + 5)
        } else {
            Rect::new(base.x, base.y, base.w, base.h - 1)
        };
        let face = if chosen { FACE } else { FACE_DARK };
        painter.fill(rect, face);
        painter.fill(Rect::new(rect.x + 1, rect.y, rect.w - 2, 1), HIGHLIGHT);
        painter.fill(Rect::new(rect.x, rect.y + 1, 1, rect.h - 1), HIGHLIGHT);
        painter.fill(Rect::new(rect.right() - 1, rect.y + 1, 1, rect.h - 1), DARK);
        painter.fill(Rect::new(rect.right() - 2, rect.y + 1, 1, rect.h - 1), SHADOW);
        let text = canvas::centred(Rect::new(rect.x, rect.y, rect.w, base.h), label.as_bytes(), &SMALL);
        painter.label(text, label.as_bytes(), &SMALL, INK, None, chosen, &|_| face);
    }
    let list = panel.inset(8);
    painter.fill(list, PAPER);
    painter.bevel(list, false);
    let inner = list.inset(6);
    let line = BODY.h + 4;
    let cols = (inner.w / BODY.w).max(1) as usize;
    let mut rows = [(0u8, 0u8); 64];
    let count = visual_rows(&monitor.console, cols, (inner.h / line) as usize, &mut rows);
    for (number, &(index, offset)) in rows[..count].iter().enumerate() {
        let Some(row) = monitor.console.row(usize::from(index)) else {
            continue;
        };
        painter.text(
            Rect::new(inner.x, inner.y + number as u32 * line, inner.w, line),
            chunk(row.bytes(), usize::from(offset), cols),
            &BODY,
            1,
            on_light(row.tone, style),
            PAPER,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_rows_wrap_and_anchor_to_the_newest_line() {
        let mut console = Console::new();
        for n in 0..30 {
            console.log(Tone::Text, format_args!("line {n} {}", "x".repeat(n)));
        }
        let mut rows = [(0u8, 0u8); 64];
        let count = visual_rows(&console, 20, 5, &mut rows);
        assert_eq!(
            &rows[..count],
            &[(27, 20), (28, 0), (28, 20), (29, 0), (29, 20)]
        );
        assert_eq!(visual_rows(&console, 20, 0, &mut rows), 0);
    }

    #[test]
    fn monitor_tabs_reuse_the_console_commands() {
        let services = Services::default();
        let mut apps = Apps::new();
        apps.opened(Program::Monitor, &services);
        assert_eq!(apps.monitor.console.view, View::System);
        let reply = apps.key(Program::Monitor, Key::Right, &services);
        assert_eq!(reply, Reply::Redraw);
        assert_eq!(apps.monitor.console.view, View::Cpu);
        let content = Rect::new(0, 0, 480, 330);
        let memory = tab_rect(content, 2);
        let reply = apps.click(Program::Monitor, content, memory.x + 1, memory.y + 1, &services);
        assert_eq!(reply, Reply::Redraw);
        assert_eq!(apps.monitor.tab, 2);
        // Without a boot memory map the command explains what is missing.
        assert!(apps.monitor.console.row(0).unwrap().text().contains("unavailable"));
        assert_eq!(apps.key(Program::About, Key::Enter, &services), Reply::Close);
        assert_eq!(apps.key(Program::Clock, Key::Enter, &services), Reply::Ignored);
    }

    #[test]
    fn monitor_tabs_fit_inside_the_window() {
        let (w, _) = Program::Monitor.size();
        let content = Rect::new(0, 0, w - 8, 200);
        let last = tab_rect(content, TABS.len() - 1);
        assert!(last.right() + 2 <= content.right());
    }

    #[test]
    fn every_program_opens_inside_the_work_area() {
        for area in [
            Rect::new(0, 34, 640, 446),
            Rect::new(0, 34, 800, 566),
            Rect::new(0, 34, 1024, 734),
        ] {
            for program in Program::ALL {
                let (w, h) = program.size();
                let (w, h) = (w.min(area.w), h.min(area.h));
                let (x, y) = program.place(area, w, h);
                let frame = Rect::new(x, y, w, h);
                assert_eq!(frame.intersect(area), frame, "{program:?} in {area:?}");
            }
        }
    }

    #[test]
    fn appearance_runs_the_theme_command_and_sets_the_wallpaper() {
        let services = Services::default();
        let mut apps = Apps::new();
        let content = Rect::new(10, 40, 372, 286);
        let amber = accessories::scheme_row(content, 1);
        let reply = apps.click(Program::Appearance, content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(reply, Reply::Console(console::Change::Full));
        assert_eq!(apps.terminal.theme, SCHEMES[1]);
        let again = apps.click(Program::Appearance, content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(again, Reply::Ignored);
        let teal = accessories::wallpaper_row(content, 2);
        let reply = apps.click(Program::Appearance, content, teal.x + 5, teal.y + 5, &services);
        assert_eq!(reply, Reply::Restyle);
        assert_eq!(apps.wallpaper, Wallpaper::Teal);
    }
}
