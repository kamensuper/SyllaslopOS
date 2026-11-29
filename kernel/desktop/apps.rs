//! The native programs. Each draws only inside the content rectangle its
//! decorator grants and answers the appserver's messages with a `Reply`.
//! They reuse the console: Terminal is the SLC state machine itself, and
//! System Monitor runs the console's inspection commands.
use super::canvas::{
    on_dark, on_light, Painter, Style, EDGE, FACE, FIELD, GHOST, INK, LIGHT, MUTED_DARK,
    MUTED_LIGHT, PAPER, TAB_FACE, TERM_BACK,
};
use crate::console::{self, Change, Console, Line, Services, Tone, View, VERSION};
use crate::graphics::{Rect, BODY, MAX_SCALE, SMALL};
use crate::input::Key;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Program {
    Terminal,
    Monitor,
    About,
}

impl Program {
    pub const ALL: [Self; 3] = [Self::Terminal, Self::Monitor, Self::About];

    pub fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Monitor => "System Monitor",
            Self::About => "About Syllaslop",
        }
    }

    /// The lowercase name used in COM1 window events.
    pub fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Monitor => "monitor",
            Self::About => "about",
        }
    }

    /// The preferred frame size, decorations included.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Terminal => (640, 420),
            Self::Monitor => (440, 320),
            Self::About => (380, 190),
        }
    }
}

/// A program's answer to one message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Ignored,
    Redraw,
    /// The Terminal's console changed in this way.
    Console(Change),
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
}

impl Apps {
    pub fn new() -> Self {
        Self {
            terminal: Console::new(),
            monitor: Monitor {
                console: Console::new(),
                tab: 0,
            },
        }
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
            Program::About => Reply::Ignored,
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
        if program != Program::Monitor {
            return Reply::Ignored;
        }
        match (0..TABS.len()).find(|&tab| tab_rect(content, tab).contains(x, y)) {
            Some(tab) => {
                self.monitor.select(tab, services);
                Reply::Redraw
            }
            None => Reply::Ignored,
        }
    }

    pub fn draw(&self, program: Program, painter: &mut Painter<'_>, content: Rect, style: &Style) {
        match program {
            Program::Terminal => terminal(painter, content, &self.terminal, style),
            Program::Monitor => monitor(painter, content, &self.monitor, style),
            Program::About => about(painter, content, style),
        }
    }
}

fn tab_rect(content: Rect, tab: usize) -> Rect {
    Rect::new(content.x + 10 + tab as u32 * 96, content.y + 8, 92, 20)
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

fn terminal(painter: &mut Painter<'_>, area: Rect, console: &Console, style: &Style) {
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
    for (tab, (label, _)) in TABS.iter().enumerate() {
        let rect = tab_rect(area, tab);
        let back = if tab == monitor.tab {
            style.accent
        } else {
            TAB_FACE
        };
        painter.fill(rect, back);
        painter.outline(rect, EDGE);
        painter.text(
            Rect::new(rect.x + 8, rect.y + 2, rect.w.saturating_sub(12), SMALL.h),
            label.as_bytes(),
            &SMALL,
            1,
            INK,
            back,
        );
    }
    let list = Rect::new(
        area.x + 10,
        area.y + 36,
        area.w.saturating_sub(20),
        area.h.saturating_sub(46),
    );
    painter.fill(list, PAPER);
    painter.outline(list, EDGE);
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

fn about(painter: &mut Painter<'_>, area: Rect, style: &Style) {
    painter.fill(area, FACE);
    let x = area.x + 20;
    let y = area.y + 16;
    painter.text(Rect::new(x, y, 90, BODY.h * 2), b"sylla", &BODY, 2, INK, FACE);
    painter.text(
        Rect::new(x + 90, y, 72, BODY.h * 2),
        b"slop",
        &BODY,
        2,
        style.deep,
        FACE,
    );
    let version = Line::format(
        Tone::Text,
        format_args!("Syllaslop Desktop / slc {VERSION}"),
    );
    let lines: [&[u8]; 4] = [
        version.bytes(),
        b"Kernel appserver written in Rust.",
        b"Inspired by Syllable and AtheOS.",
        b"Glyphs: DejaVu Sans Mono.",
    ];
    for (number, text) in lines.iter().enumerate() {
        painter.text(
            Rect::new(
                x,
                y + 50 + number as u32 * 22,
                area.w.saturating_sub(40),
                SMALL.h,
            ),
            text,
            &SMALL,
            1,
            if number == 0 { INK } else { MUTED_LIGHT },
            FACE,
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
        let content = Rect::new(0, 0, 436, 294);
        let memory = tab_rect(content, 2);
        let reply = apps.click(Program::Monitor, content, memory.x + 1, memory.y + 1, &services);
        assert_eq!(reply, Reply::Redraw);
        assert_eq!(apps.monitor.tab, 2);
        // Without a boot memory map the command explains what is missing.
        assert!(apps.monitor.console.row(0).unwrap().text().contains("unavailable"));
        assert_eq!(apps.key(Program::About, Key::Enter, &services), Reply::Ignored);
    }

    #[test]
    fn monitor_tabs_fit_inside_the_window() {
        let (w, _) = Program::Monitor.size();
        let content = Rect::new(0, 0, w - 4, 200);
        let last = tab_rect(content, TABS.len() - 1);
        assert!(last.right() <= content.right());
    }
}
