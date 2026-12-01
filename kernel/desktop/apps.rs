//! The native programs. Each draws only inside the content rectangle its
//! decorator grants and answers the appserver's messages with a `Reply`.
//! They reuse the console: Terminal is the SLC state machine itself,
//! System Monitor runs the console's inspection commands, Calculator its
//! evaluator, and Appearance its `theme` command.
use super::accessories::{self, Calculator};
use super::browser::Browser;
use super::editor::Editor;
use super::media::Media;
use super::files::{Files, Open};
use super::canvas::{
    self, on_dark, on_light, Painter, Style, Wallpaper, DARK, FACE, FACE_DARK, FIELD, GHOST,
    HIGHLIGHT, INK, LIGHT, MUTED_DARK, PAPER, SCHEMES, SHADOW, TERM_BACK,
};
use crate::console::{self, Console, Line, Services, Tone, View};
use crate::doom::{self as game, Game};
use crate::graphics::{Color, Rect, BODY, MAX_SCALE, SMALL};
use crate::input::Key;
use crate::time::DateTime;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Program {
    Terminal,
    Monitor,
    Calculator,
    Clock,
    Appearance,
    About,
    Doom,
    Browser,
    Files,
    Editor,
    Media,
    Viewer,
}

/// The preference value for "the Image Viewer's picture".
pub const PICTURE: u8 = 6;

impl Program {
    pub const ALL: [Self; 12] = [
        Self::Terminal,
        Self::Monitor,
        Self::Calculator,
        Self::Clock,
        Self::Appearance,
        Self::About,
        Self::Doom,
        Self::Browser,
        Self::Files,
        Self::Editor,
        Self::Media,
        Self::Viewer,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Monitor => "System Monitor",
            Self::Calculator => "Calculator",
            Self::Clock => "Clock",
            Self::Appearance => "Appearance",
            Self::About => "About Syllaslop",
            Self::Doom => "DOOM",
            Self::Browser => "Wander",
            Self::Files => "Files",
            Self::Editor => "Text Editor",
            Self::Media => "Media Player",
            Self::Viewer => "Image Viewer",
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
            Self::Doom => "doom",
            Self::Browser => "browser",
            Self::Files => "files",
            Self::Editor => "editor",
            Self::Media => "media",
            Self::Viewer => "viewer",
        }
    }

    /// The preferred frame size, decorations included.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Terminal => (648, 430),
            Self::Monitor => (488, 360),
            Self::Calculator => (236, 316),
            Self::Clock => (228, 336),
            Self::Appearance => (440, 476),
            Self::About => (420, 290),
            // A 640 x 480 picture inside the frame: DOOM's 320 x 200 at 4:3.
            Self::Doom => (648, 510),
            Self::Browser => (800, 580),
            Self::Files => (720, 470),
            Self::Editor => (660, 480),
            Self::Media => (620, 530),
            Self::Viewer => (680, 560),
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
            Self::About | Self::Doom | Self::Browser | Self::Files | Self::Editor | Self::Media | Self::Viewer => (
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
    /// Open (or raise) another program.
    Open(Program),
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
    pub doom: Option<Game>,
    /// Why DOOM is unavailable, shown in its window.
    pub doom_problem: &'static str,
    pub browser: Browser,
    pub files: Files,
    pub editor: Editor,
    pub media: Media,
    pub viewer: super::viewer::Viewer,
    /// 0 the Theme page, 1 the Customize page.
    pub appearance_page: u8,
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
            wallpaper: Wallpaper::ALL[super::prefs::load().wallpaper as usize % Wallpaper::ALL.len()],
            viewer: super::viewer::Viewer::new(),
            doom: None,
            doom_problem: "No game data was loaded.",
            browser: Browser::new(),
            files: Files::new(),
            editor: Editor::new(),
            media: Media::new(),
            appearance_page: 0,
        }
    }

    pub fn calculator(&self) -> &Calculator {
        &self.calculator
    }

    pub fn opened(&mut self, program: Program, services: &Services) {
        if program == Program::Monitor {
            self.monitor.select(self.monitor.tab, services);
        }
        match program {
            Program::Browser => self.browser.opened(),
            Program::Files => self.files.refresh(),
            Program::Editor => self.editor.opened(),
            Program::Media => self.media.opened(),
            _ => {}
        }
    }

    /// The Image Viewer's request: a repaint, or its picture as the wallpaper.
    fn viewer_act(&mut self, act: super::viewer::Act) -> Reply {
        match act {
            super::viewer::Act::Ignored => Reply::Ignored,
            super::viewer::Act::Redraw => Reply::Redraw,
            super::viewer::Act::SetWallpaper => {
                if !self.viewer.set_wallpaper() {
                    return Reply::Ignored;
                }
                self.wallpaper = Wallpaper::Picture;
                let mut p = super::prefs::get();
                p.wallpaper = PICTURE;
                p.custom_wall = false;
                super::prefs::save(p);
                Reply::Restyle
            }
        }
    }

    /// At boot: bring back a picture wallpaper chosen in an earlier session.
    pub fn restore_wallpaper(&mut self) {
        if super::prefs::get().wallpaper == PICTURE && self.viewer.restore_wallpaper() {
            self.wallpaper = Wallpaper::Picture;
        }
    }

    /// Act on what Files asked for: hand the path to the right program.
    fn launch(&mut self, open: Option<Open>) -> Reply {
        match open {
            None => Reply::Ignored,
            Some(Open::Nothing) => Reply::Redraw,
            Some(Open::Program(program, path, n)) => {
                match program {
                    Program::Editor => self.editor.load(&path[..n]),
                    Program::Media => self.media.open_path(&path[..n]),
                    Program::Viewer => self.viewer.open_path(&path[..n]),
                    Program::Browser => {
                        self.browser.opened();
                        let mut url = [0u8; 300];
                        let k = storage_url(&path[..n], &mut url);
                        self.browser.go(&url[..k], true);
                    }
                    _ => {}
                }
                Reply::Open(program)
            }
        }
    }

    /// The window of `program` now has `content` to draw in.
    pub fn resized(&mut self, program: Program, content: Rect) {
        match program {
            Program::Browser => self.browser.resized(content),
            Program::Files => self.files.resized(content),
            Program::Editor => self.editor.resized(content),
            _ => {}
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
            Program::Doom => {
                // The game redraws on its next frame; nothing to repaint now.
                if let Some(game) = self.doom.as_mut() {
                    game.key(key);
                }
                Reply::Ignored
            }
            Program::Browser => self.browser.key(key),
            Program::Editor => self.editor.key(key),
            Program::Media => self.media.key(key),
            Program::Viewer => {
                let act = self.viewer.key(key);
                self.viewer_act(act)
            }
            Program::Files => {
                let open = self.files.key(key);
                self.launch(open)
            }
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
            Program::Browser => self.browser.click(content, x, y),
            Program::Editor => self.editor.click(content, x, y),
            Program::Media => self.media.click(content, x, y),
            Program::Viewer => {
                let act = self.viewer.click(content, x, y);
                self.viewer_act(act)
            }
            Program::Files => {
                let open = self.files.click(content, x, y);
                self.launch(open)
            }
            _ => Reply::Ignored,
        }
    }

    /// A scheme row runs the Terminal's `theme` command, so the console
    /// and the desktop agree; a wallpaper row changes the backdrop.
    /// The window style: the scheme, with the accent the user picked.
    pub fn style(&self) -> Style {
        let mut style = Style::new(self.terminal.theme);
        let accent = super::prefs::get().accent;
        if accent > 0 {
            style.select = super::prefs::PALETTE[(accent - 1) as usize % 12];
            style.select_ink = Color(255, 255, 255);
        }
        style
    }

    fn appearance_click(&mut self, content: Rect, x: u32, y: u32, services: &Services) -> Reply {
        for page in 0..3u8 {
            if accessories::appearance_tab(content, page).contains(x, y) {
                if self.appearance_page == page {
                    return Reply::Ignored;
                }
                self.appearance_page = page;
                return Reply::Redraw;
            }
        }
        let content = accessories::appearance_body(content);
        if self.appearance_page == 1 {
            return if super::customize::click(content, x, y) { Reply::Restyle } else { Reply::Ignored };
        }
        if self.appearance_page == 2 {
            return if super::datetime::click(content, x, y) { Reply::Restyle } else { Reply::Ignored };
        }
        if let Some(index) = (0..SCHEMES.len()).find(|&i| accessories::scheme_row(content, i).contains(x, y)) {
            let theme = SCHEMES[index];
            if theme == self.terminal.theme {
                return Reply::Ignored;
            }
            self.terminal.fresh = 0;
            let command = Line::format(Tone::Text, format_args!("theme {}", theme.label()));
            return Reply::Console(console::execute(&mut self.terminal, services, command.text()));
        }
        if let Some(index) = (0..5).find(|&i| accessories::scale_button(content, i).contains(x, y)) {
            let mut p = super::prefs::get();
            if p.scale as usize == index {
                return Reply::Ignored;
            }
            p.scale = index as u8;
            super::prefs::save(p);
            return Reply::Restyle;
        }
        if let Some(index) = (0..Wallpaper::ALL.len())
            .find(|&i| accessories::wallpaper_row(content, i).contains(x, y))
        {
            let wallpaper = Wallpaper::ALL[index];
            let mut p = super::prefs::get();
            if wallpaper != self.wallpaper || p.custom_wall {
                self.wallpaper = wallpaper;
                p.wallpaper = index as u8;
                p.custom_wall = false;
                super::prefs::save(p);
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
        clock: Option<DateTime>,
    ) {
        match program {
            Program::Terminal => terminal(painter, content, &self.terminal, style),
            Program::Monitor => monitor(painter, content, &self.monitor, style),
            Program::Calculator => accessories::calculator(painter, content, &self.calculator, style),
            Program::Clock => accessories::clock(painter, content, clock),
            Program::Appearance => {
                accessories::appearance_tabs(painter, content, self.appearance_page, style);
                let body = accessories::appearance_body(content);
                if self.appearance_page == 1 {
                    super::customize::draw(painter, body, style, Style::new(self.terminal.theme).select);
                } else if self.appearance_page == 2 {
                    super::datetime::draw(painter, body, style);
                } else {
                    accessories::appearance(painter, body, self.terminal.theme, self.wallpaper, style);
                }
            }
            Program::About => accessories::about(painter, content, style),
            Program::Doom => doom(painter, content, self.doom.as_ref(), self.doom_problem),
            Program::Browser => self.browser.draw(painter, content, style),
            Program::Files => self.files.draw(painter, content, style),
            Program::Editor => self.editor.draw(painter, content, style),
            Program::Media => self.media.draw(painter, content, style),
            Program::Viewer => self.viewer.draw(painter, content, style),
        }
    }
}

/// The largest 4:3 rectangle centred in `area`.
pub fn picture_rect(area: Rect) -> Rect {
    let (w, h) = if area.w * 3 > area.h * 4 {
        (area.h * 4 / 3, area.h)
    } else {
        (area.w, area.w * 3 / 4)
    };
    Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h)
}

/// DOOM's frame, scaled to fill the window at 4:3 with black bars.
fn doom(painter: &mut Painter<'_>, content: Rect, game: Option<&Game>, problem: &str) {
    let Some(game) = game else {
        painter.fill(content, Color(0, 0, 0));
        let lines: [&[u8]; 4] = [
            b"DOOM needs its game data.",
            problem.as_bytes(),
            b"Put a DOOM 1 style IWAD (Freedoom works) at /boot/doom.wad;",
            b"`make` fetches Freedoom 0.13 and adds it to the desktop image.",
        ];
        for (row, line) in lines.iter().enumerate() {
            let y = content.y + 40 + row as u32 * (BODY.h + 8);
            let fore = if row == 0 { Color(255, 80, 60) } else { LIGHT };
            painter.text(Rect::new(content.x + 24, y, content.w.saturating_sub(48), BODY.h), line, &BODY, 1, fore, Color(0, 0, 0));
        }
        return;
    };
    let picture = picture_rect(content);
    let black = Color(0, 0, 0);
    painter.fill(Rect::new(content.x, content.y, content.w, picture.y - content.y), black);
    painter.fill(Rect::new(content.x, picture.bottom(), content.w, content.bottom() - picture.bottom()), black);
    painter.fill(Rect::new(content.x, picture.y, picture.x - content.x, picture.h), black);
    painter.fill(Rect::new(picture.right(), picture.y, content.right() - picture.right(), picture.h), black);
    let area = picture.intersect(painter.clip);
    if area.is_empty() {
        return;
    }
    let palette = game.palette();
    let pixels = game.pixels();
    let mut colors = [Color(0, 0, 0); 256];
    for (index, color) in colors.iter_mut().enumerate() {
        *color = Color(palette[index * 3], palette[index * 3 + 1], palette[index * 3 + 2]);
    }
    let mut row = [Color(0, 0, 0); 2048];
    let width = (area.w as usize).min(row.len());
    let mut columns = [0u16; 2048];
    for (i, column) in columns[..width].iter_mut().enumerate() {
        let x = area.x - picture.x + i as u32;
        *column = (x as usize * game::WIDTH / picture.w as usize).min(game::WIDTH - 1) as u16;
    }
    let mut last = usize::MAX;
    for y in area.y..area.bottom() {
        let source = ((y - picture.y) as usize * game::HEIGHT / picture.h as usize).min(game::HEIGHT - 1);
        if source != last {
            let line = &pixels[source * game::WIDTH..(source + 1) * game::WIDTH];
            for (out, &column) in row[..width].iter_mut().zip(&columns[..width]) {
                *out = colors[usize::from(line[usize::from(column)])];
            }
            last = source;
        }
        painter.pixels(area.x, y, &row[..width]);
    }
}

fn tab_rect(content: Rect, tab: usize) -> Rect {
    Rect::new(content.x + 8 + tab as u32 * 104, content.y + 8, 100, 24)
}

/// Where the display row starting at `start` ends: at the last space
/// that fits in `cols`, or hard at `cols` for a word longer than a row.
fn row_end(bytes: &[u8], start: usize, cols: usize) -> usize {
    if bytes.len().saturating_sub(start) <= cols {
        return bytes.len();
    }
    let window = &bytes[start..=start + cols];
    match window.iter().rposition(|&b| b == b' ') {
        Some(p) if p > 0 => start + p,
        _ => start + cols,
    }
}

/// The byte offsets where a line's display rows start, word-wrapped.
fn row_starts(bytes: &[u8], cols: usize, out: &mut [usize; 32]) -> usize {
    let (mut start, mut n) = (0, 0);
    loop {
        out[n] = start;
        n += 1;
        let end = row_end(bytes, start, cols.max(1));
        if end >= bytes.len() || n == out.len() || start > 255 {
            return n;
        }
        start = end + usize::from(bytes[end] == b' ');
    }
}

fn chunk(bytes: &[u8], offset: usize, cols: usize) -> &[u8] {
    let start = offset.min(bytes.len());
    &bytes[start..row_end(bytes, start, cols.max(1))]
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
        let mut starts = [0usize; 32];
        let n = console.row(index).map_or(1, |line| row_starts(line.bytes(), cols, &mut starts));
        (starts, n)
    };
    let mut filled = 0;
    if console.view == View::Activity {
        let end = console.rows().saturating_sub(console.scroll);
        'lines: for index in (0..end).rev() {
            let (starts, n) = pieces(index);
            for piece in (0..n).rev() {
                if filled == capacity {
                    break 'lines;
                }
                out[filled] = (index as u8, starts[piece] as u8);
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
            let (starts, n) = pieces(index);
            for &start in &starts[..n] {
                if filled == capacity {
                    break 'rows;
                }
                out[filled] = (index as u8, start as u8);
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
            &[(28, 8), (28, 28), (29, 0), (29, 8), (29, 28)]
        );
        // Rows break after whole words; only a word longer than a row splits.
        let line = b"CPU / IRQs masked / exceptions";
        let mut starts = [0usize; 32];
        let n = row_starts(line, 20, &mut starts);
        assert_eq!(&starts[..n], &[0, 20]);
        assert_eq!(chunk(line, 0, 20), b"CPU / IRQs masked /");
        assert_eq!(chunk(line, 20, 20), b"exceptions");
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
        let amber = accessories::scheme_row(accessories::appearance_body(content), 1);
        let reply = apps.click(Program::Appearance, content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(reply, Reply::Console(console::Change::Full));
        assert_eq!(apps.terminal.theme, SCHEMES[1]);
        let again = apps.click(Program::Appearance, content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(again, Reply::Ignored);
        let teal = accessories::wallpaper_row(accessories::appearance_body(content), 2);
        let reply = apps.click(Program::Appearance, content, teal.x + 5, teal.y + 5, &services);
        assert_eq!(reply, Reply::Restyle);
        assert_eq!(apps.wallpaper, Wallpaper::Teal);
    }
}

/// `file://` plus the disk path, for Wander.
fn storage_url(path: &[u8], out: &mut [u8]) -> usize {
    let prefix = b"file://";
    let n = prefix.len().min(out.len());
    out[..n].copy_from_slice(&prefix[..n]);
    let k = path.len().min(out.len() - n);
    out[n..n + k].copy_from_slice(&path[..k]);
    n + k
}
