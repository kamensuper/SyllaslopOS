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
use crate::console::{self, Console, Line, Services, Tap, Tone, View, SCROLLBACK};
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
    /// A window of a ring-3 program (inst = its slot in user::window).
    User,
}

/// One window: a program and which of its windows (0 for the first).
/// Programs that allow several windows are listed by `Program::multi`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Win {
    pub program: Program,
    pub inst: u8,
}

impl Win {
    pub const fn first(program: Program) -> Self {
        Self { program, inst: 0 }
    }
}

impl From<Program> for Win {
    fn from(program: Program) -> Self {
        Self::first(program)
    }
}

impl core::ops::Deref for Win {
    type Target = Program;
    fn deref(&self) -> &Program {
        &self.program
    }
}

impl PartialEq<Program> for Win {
    fn eq(&self, other: &Program) -> bool {
        self.program == *other
    }
}

/// Terminal windows open at once (each has its own shell).
pub const TERMINALS: usize = 6;
/// Windows open at once for the other programs that allow several.
pub const EXTRA: usize = 4;

/// Move `value` into the RAM arena for good (state for windows after the
/// first, which would not fit on the boot stack many times over).
fn place<T>(value: T) -> Option<&'static mut T> {
    const { assert!(core::mem::align_of::<T>() <= 8) };
    let words = core::mem::size_of::<T>().div_ceil(8).max(1);
    let memory = crate::arena::ram().slice::<u64>(words)?;
    let at = memory.as_mut_ptr().cast::<T>();
    // SAFETY: fresh, aligned arena memory of the right size, never freed.
    unsafe {
        at.write(value);
        Some(&mut *at)
    }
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

    /// Whether the program can have several windows open. DOOM (one
    /// game), the Media Player (one sound device), System Monitor,
    /// Appearance and About stay single, as on other desktops; the Image
    /// Viewer and Wander share large decode and network buffers, so they
    /// stay single for now.
    pub fn multi(self) -> bool {
        matches!(self, Self::Terminal | Self::Files | Self::Editor | Self::Calculator | Self::Clock | Self::Viewer | Self::Browser)
    }

    /// How many windows of the program may be open at once.
    pub fn max_windows(self) -> u8 {
        match self {
            Self::Terminal => TERMINALS as u8,
            Self::User => crate::user::window::MAX as u8,
            p if p.multi() => EXTRA as u8,
            _ => 1,
        }
    }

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
            Self::User => "Program",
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
            Self::User => "program",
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
            Self::User => (400, 300),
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
            Self::About | Self::Doom | Self::Browser | Self::Files | Self::Editor | Self::Media | Self::Viewer | Self::User => (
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
    /// Open a new window of a program (it picks up `pending_view`).
    OpenNew(Program),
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
    /// Files, Text Editor and Calculator windows after the first.
    more_files: [Option<&'static mut Files>; EXTRA],
    more_editors: [Option<&'static mut Editor>; EXTRA],
    more_calcs: [Option<&'static mut Calculator>; EXTRA],
    more_viewers: [Option<&'static mut super::viewer::Viewer>; EXTRA],
    more_browsers: [Option<&'static mut Browser>; EXTRA],
    /// A picture from Files waiting for the Viewer window opened for it.
    pending_view: Option<([u8; 256], usize)>,
    /// Terminal windows after the first: each its own console, in the arena.
    more: [Option<&'static mut Console>; TERMINALS],
    /// Each Terminal's mouse selection (anchor, end).
    sel: [Option<(Pos, Pos)>; TERMINALS],
    /// When a key last reached each Terminal: the cursor stays on while typing.
    last_key_ms: [u64; TERMINALS],
    /// Where each Terminal's cursor was last drawn, for blinking.
    cursor_at: [core::cell::Cell<Option<Rect>>; TERMINALS],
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
            more: [const { None }; TERMINALS],
            pending_view: None,
            more_browsers: [const { None }; EXTRA],
            more_viewers: [const { None }; EXTRA],
            more_files: [const { None }; EXTRA],
            more_editors: [const { None }; EXTRA],
            more_calcs: [const { None }; EXTRA],
            sel: [None; TERMINALS],
            last_key_ms: [0; TERMINALS],
            cursor_at: [const { core::cell::Cell::new(None) }; TERMINALS],
        }
    }

    pub fn calculator(&self) -> &Calculator {
        &self.calculator
    }

    /// Give the Terminal its long scrollback (once), starting with what
    /// its short log already holds.
    fn scrollback(&mut self, inst: u8) {
        let Some(console) = self.console(inst) else {
            return;
        };
        if console.tap.is_some() || console.view != View::Activity {
            return;
        }
        let Some(lines) = crate::arena::ram().slice::<Line>(SCROLLBACK) else {
            return;
        };
        let mut tap = Tap::new(lines);
        for i in 0..console.rows() {
            if let Some(line) = console.row(i) {
                tap.seed(*line);
            }
        }
        console.tap = Some(tap);
    }

    /// The console of Terminal window `inst`.
    pub fn console(&mut self, inst: u8) -> Option<&mut Console> {
        match inst {
            0 => Some(&mut self.terminal),
            i => self.more.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn console_ref(&self, inst: u8) -> Option<&Console> {
        match inst {
            0 => Some(&self.terminal),
            i => self.more.get(usize::from(i))?.as_deref(),
        }
    }

    fn files_at(&mut self, inst: u8) -> Option<&mut Files> {
        match inst {
            0 => Some(&mut self.files),
            i => self.more_files.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn editor_at(&mut self, inst: u8) -> Option<&mut Editor> {
        match inst {
            0 => Some(&mut self.editor),
            i => self.more_editors.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn calc_at(&mut self, inst: u8) -> Option<&mut Calculator> {
        match inst {
            0 => Some(&mut self.calculator),
            i => self.more_calcs.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn files_ref(&self, inst: u8) -> Option<&Files> {
        match inst {
            0 => Some(&self.files),
            i => self.more_files.get(usize::from(i))?.as_deref(),
        }
    }

    fn editor_ref(&self, inst: u8) -> Option<&Editor> {
        match inst {
            0 => Some(&self.editor),
            i => self.more_editors.get(usize::from(i))?.as_deref(),
        }
    }

    fn viewer_at(&mut self, inst: u8) -> Option<&mut super::viewer::Viewer> {
        match inst {
            0 => Some(&mut self.viewer),
            i => self.more_viewers.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn browser_at(&mut self, inst: u8) -> Option<&mut Browser> {
        match inst {
            0 => Some(&mut self.browser),
            i => self.more_browsers.get_mut(usize::from(i))?.as_deref_mut(),
        }
    }

    fn browser_ref(&self, inst: u8) -> Option<&Browser> {
        match inst {
            0 => Some(&self.browser),
            i => self.more_browsers.get(usize::from(i))?.as_deref(),
        }
    }

    /// Advance every Wander window's load; a bit per window that changed.
    pub fn pump_browsers(&mut self) -> u32 {
        let mut changed = 0;
        for inst in 0..EXTRA as u8 {
            if self.browser_at(inst).is_some_and(|b| b.pump()) {
                changed |= 1 << inst;
            }
        }
        changed
    }

    /// The next Wander window's line about a finished load, if any.
    pub fn take_wander_report(&mut self) -> Option<([u8; 300], usize)> {
        (0..EXTRA as u8).find_map(|inst| self.browser_at(inst).and_then(|b| b.take_report()))
    }

    fn viewer_ref(&self, inst: u8) -> Option<&super::viewer::Viewer> {
        match inst {
            0 => Some(&self.viewer),
            i => self.more_viewers.get(usize::from(i))?.as_deref(),
        }
    }

    fn calc_ref(&self, inst: u8) -> Option<&Calculator> {
        match inst {
            0 => Some(&self.calculator),
            i => self.more_calcs.get(usize::from(i))?.as_deref(),
        }
    }

    /// A fresh state for window `inst` (after the first) of a program that
    /// allows several; a slot used before is reset, keeping its memory.
    fn new_window_state(&mut self, win: Win) {
        let i = usize::from(win.inst);
        if win.inst == 0 || i >= EXTRA {
            return;
        }
        match win.program {
            Program::Files => match self.more_files[i].as_deref_mut() {
                Some(f) => *f = Files::new(),
                None => self.more_files[i] = place(Files::new()),
            },
            Program::Editor => match self.more_editors[i].as_deref_mut() {
                Some(e) => e.reset(),
                None => self.more_editors[i] = place(Editor::new()),
            },
            Program::Calculator => match self.more_calcs[i].as_deref_mut() {
                Some(c) => *c = Calculator::new(),
                None => self.more_calcs[i] = place(Calculator::new()),
            },
            // Each Wander window keeps its own page (about 1.6 MiB, taken
            // on first open); the download buffer is shared.
            Program::Browser => match self.more_browsers[i].as_deref_mut() {
                Some(b) => b.reset(),
                None => self.more_browsers[i] = place(Browser::window(win.inst)),
            },
            // Each Viewer window decodes into its own 2.25 MiB picture.
            Program::Viewer => match self.more_viewers[i].as_deref_mut() {
                Some(v) => v.reset(),
                None => {
                    if let Some(image) = crate::arena::ram().slice::<u8>(super::viewer::PIXELS) {
                        self.more_viewers[i] = place(super::viewer::Viewer::with_image(image));
                    }
                }
            },
            _ => {}
        }
    }

    /// Get Terminal window `inst` ready: a fresh shell in "/" (its
    /// scrollback memory is kept from an earlier window in the same slot).
    fn new_terminal(&mut self, inst: u8) {
        let i = usize::from(inst);
        if inst == 0 || i >= TERMINALS {
            return;
        }
        match self.more[i].as_deref_mut() {
            Some(console) => {
                let tap = console.tap.take();
                *console = Console::new();
                console.tap = tap.map(|mut t| {
                    t.reset();
                    t
                });
            }
            None => {
                let words = core::mem::size_of::<Console>().div_ceil(8);
                const _: () = assert!(core::mem::align_of::<Console>() <= 8);
                if let Some(memory) = crate::arena::ram().slice::<u64>(words) {
                    let at = memory.as_mut_ptr().cast::<Console>();
                    // SAFETY: fresh, aligned arena memory of the right size,
                    // owned by this slot for good.
                    unsafe {
                        at.write(Console::new());
                        self.more[i] = Some(&mut *at);
                    }
                }
            }
        }
        if let Some(console) = self.more[i].as_deref_mut() {
            console.theme = self.terminal.theme;
            console.zoom = self.terminal.zoom;
            console.owner = inst;
        }
        self.sel[i] = None;
    }

    /// A mouse press in a window's content: the Terminal starts a selection.
    pub fn select_start(&mut self, win: Win, content: Rect, x: u32, y: u32) -> bool {
        let style = self.style();
        let i = usize::from(win.inst);
        if win.program != Program::Terminal || i >= TERMINALS {
            return false;
        }
        let Some(console) = self.console_ref(win.inst) else {
            return false;
        };
        if console.view != View::Activity {
            return false;
        }
        let l = layout(console, content, &style);
        let had = self.sel[i].is_some();
        self.sel[i] = hit(&l, x, y).map(|p| (p, p));
        self.sel[i].is_some() || had
    }

    /// The pointer moved with the button down; returns whether to repaint.
    pub fn select_to(&mut self, win: Win, content: Rect, x: u32, y: u32) -> bool {
        let style = self.style();
        let i = usize::from(win.inst);
        if win.program != Program::Terminal || i >= TERMINALS {
            return false;
        }
        let Some((anchor, end)) = self.sel[i] else {
            return false;
        };
        let Some(console) = self.console_ref(win.inst) else {
            return false;
        };
        let l = layout(console, content, &style);
        match hit(&l, x, y) {
            Some(p) if p != end => {
                self.sel[i] = Some((anchor, p));
                true
            }
            _ => false,
        }
    }

    /// Wheel notches over a window: the Terminal scrolls three lines each.
    pub fn wheel(&mut self, win: Win, notches: i32) -> Reply {
        if win.program != Program::Terminal {
            return Reply::Ignored;
        }
        let Some(console) = self.console(win.inst) else {
            return Reply::Ignored;
        };
        if console.view != View::Activity {
            return Reply::Ignored;
        }
        let rows = console.rows() as i64;
        let to = (console.scroll as i64 - 3 * i64::from(notches)).clamp(0, rows);
        console.scroll = to as usize;
        Reply::Redraw
    }

    /// Whether the Terminal's cursor shows at `now_ms`: always while
    /// typing, then blinking about once a second.
    pub fn cursor_on(&self, inst: u8, now_ms: u64) -> bool {
        let last = self.last_key_ms.get(usize::from(inst)).copied().unwrap_or(0);
        now_ms.saturating_sub(last) < 600 || (now_ms / 530) % 2 == 0
    }

    pub fn cursor_rect(&self, inst: u8) -> Option<Rect> {
        self.cursor_at.get(usize::from(inst))?.get()
    }

    /// Run the programs for a while; returns the Terminal windows (a bit
    /// per window) whose text changed.
    pub fn pump_programs(&mut self) -> u32 {
        let mut changed = 0u32;
        let me = self as *mut Self;
        crate::user::pump(8, &mut |event| {
            // SAFETY: `pump` calls back one event at a time; nothing else
            // holds `self` meanwhile.
            let apps = unsafe { &mut *me };
            match event {
                crate::user::Event::Output { owner, bytes, .. } => {
                    changed |= 1 << owner.min(31);
                    if let Some(c) = apps.console(owner) {
                        c.program_output(bytes);
                    }
                }
                crate::user::Event::Ended { owner, pid, name, outcome, message, background } => {
                    changed |= 1 << owner.min(31);
                    if let Some(c) = apps.console(owner) {
                        c.program_ended(pid, name, outcome, message, background);
                    }
                }
            }
        });
        changed
    }

    /// A window closed: a Terminal's programs end with it.
    pub fn closed(&mut self, win: Win) {
        if win.program == Program::Terminal {
            crate::user::kill_owned(win.inst);
            if let Some(c) = self.console(win.inst) {
                c.fg = None;
            }
        }
        if win.program == Program::Browser {
            if let Some(b) = self.browser_at(win.inst) {
                b.closed();
            }
        }
        // Closing a program's window ends the program.
        if win.program == Program::User {
            if let Some(pid) = crate::user::window::closed_by_user(usize::from(win.inst)) {
                crate::user::kill(pid);
            }
        }
    }

    pub fn opened(&mut self, win: Win, services: &Services) {
        let program = win.program;
        if program == Program::Terminal {
            self.new_terminal(win.inst);
            self.scrollback(win.inst);
        }
        self.new_window_state(win);
        if program == Program::Viewer {
            if let Some((path, n)) = self.pending_view.take() {
                if let Some(v) = self.viewer_at(win.inst) {
                    v.open_path(&path[..n]);
                }
            }
        }
        if program == Program::Monitor {
            self.monitor.select(self.monitor.tab, services);
        }
        match program {
            Program::Browser => {
                if let Some(b) = self.browser_at(win.inst) {
                    b.opened();
                }
            }
            Program::Files => {
                if let Some(f) = self.files_at(win.inst) {
                    f.refresh();
                }
            }
            Program::Editor => {
                if let Some(e) = self.editor_at(win.inst) {
                    e.opened();
                }
            }
            Program::Media => self.media.opened(),
            _ => {}
        }
    }

    /// The Image Viewer's request: a repaint, or its picture as the wallpaper.
    fn viewer_act(&mut self, inst: u8, act: super::viewer::Act) -> Reply {
        match act {
            super::viewer::Act::Ignored => Reply::Ignored,
            super::viewer::Act::Redraw => Reply::Redraw,
            super::viewer::Act::SetWallpaper => {
                if !self.viewer_ref(inst).is_some_and(|v| v.set_wallpaper()) {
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

    /// No new Viewer window could open (all four are up): show the waiting
    /// picture in the first one. True if there was one.
    pub fn take_pending_view(&mut self) -> bool {
        match self.pending_view.take() {
            Some((path, n)) => {
                self.viewer.open_path(&path[..n]);
                true
            }
            None => false,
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
                    // Each picture gets its own Viewer window (up to 4).
                    Program::Viewer => {
                        let mut p = [0u8; 256];
                        let n = n.min(256);
                        p[..n].copy_from_slice(&path[..n]);
                        self.pending_view = Some((p, n));
                        return Reply::OpenNew(Program::Viewer);
                    }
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
    pub fn resized(&mut self, win: Win, content: Rect) {
        match win.program {
            Program::Browser => {
                if let Some(b) = self.browser_at(win.inst) {
                    b.resized(content);
                }
            }
            Program::Files => {
                if let Some(f) = self.files_at(win.inst) {
                    f.resized(content);
                }
            }
            Program::Editor => {
                if let Some(e) = self.editor_at(win.inst) {
                    e.resized(content);
                }
            }
            _ => {}
        }
    }

    pub fn key(&mut self, win: Win, key: Key, services: &Services) -> Reply {
        let program = win.program;
        match program {
            Program::User => {
                use crate::user::window;
                let code = match key {
                    Key::Char(c) => i32::from(c),
                    Key::Enter => 13,
                    Key::Backspace => 8,
                    Key::Escape => 27,
                    Key::Delete => 127,
                    _ => return Reply::Ignored,
                };
                window::push(usize::from(win.inst), window::Event { kind: window::EV_KEY, a: code, b: 0, c: 0 });
                Reply::Ignored
            }
            Program::Terminal => {
                let i = usize::from(win.inst);
                if i >= TERMINALS {
                    return Reply::Ignored;
                }
                self.scrollback(win.inst);
                self.last_key_ms[i] = crate::timer::now_ms().unwrap_or(0);
                let style = self.style();
                let sel = ordered(self.sel[i].take());
                let Some(console) = self.console(win.inst) else {
                    return Reply::Ignored;
                };
                // A running program gets the keys (Ctrl+C stops it).
                if let Some(pid) = console.fg {
                    if let (Some(sel), Key::Copy) = (sel, key) {
                        let mut buf = [0u8; 4096];
                        let n = selected_text(console, &style, sel, &mut buf);
                        crate::clipboard::set(&buf[..n]);
                        return Reply::Redraw;
                    }
                    return Reply::Console(console.foreground_key(pid, key));
                }
                // Ctrl+C copies a selection; without one it interrupts.
                if let Some(sel) = sel {
                    if key == Key::Copy {
                        let mut buf = [0u8; 4096];
                        let n = selected_text(console, &style, sel, &mut buf);
                        crate::clipboard::set(&buf[..n]);
                        return Reply::Redraw;
                    }
                    let change = console.event(key, services);
                    // The highlight must go even if nothing else changed.
                    return Reply::Console(if change == console::Change::None { console::Change::Report } else { change });
                }
                Reply::Console(console.event(key, services))
            }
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
            Program::Calculator => self.calc_at(win.inst).map_or(Reply::Ignored, |c| c.key(key)),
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
            Program::Browser => self.browser_at(win.inst).map_or(Reply::Ignored, |b| b.key(key)),
            Program::Editor => self.editor_at(win.inst).map_or(Reply::Ignored, |e| e.key(key)),
            Program::Media => self.media.key(key),
            Program::Viewer => {
                let Some(v) = self.viewer_at(win.inst) else {
                    return Reply::Ignored;
                };
                let act = v.key(key);
                self.viewer_act(win.inst, act)
            }
            Program::Files => {
                let Some(files) = self.files_at(win.inst) else {
                    return Reply::Ignored;
                };
                let open = files.key(key);
                self.launch(open)
            }
            Program::Clock | Program::Appearance => Reply::Ignored,
        }
    }

    pub fn click(
        &mut self,
        win: Win,
        content: Rect,
        x: u32,
        y: u32,
        services: &Services,
    ) -> Reply {
        let program = win.program;
        match program {
            Program::User => {
                use crate::user::window;
                let (dx, dy) = (x.saturating_sub(content.x) as i32, y.saturating_sub(content.y) as i32);
                window::push(usize::from(win.inst), window::Event { kind: window::EV_DOWN, a: dx, b: dy, c: 1 });
                Reply::Ignored
            }
            Program::Monitor => match (0..TABS.len()).find(|&tab| tab_rect(content, tab).contains(x, y)) {
                Some(tab) => {
                    self.monitor.select(tab, services);
                    Reply::Redraw
                }
                None => Reply::Ignored,
            },
            Program::Calculator => match self.calc_at(win.inst) {
                Some(c) => accessories::calculator_click(c, content, x, y),
                None => Reply::Ignored,
            },
            Program::Appearance => self.appearance_click(content, x, y, services),
            Program::About if accessories::ok_button(content).contains(x, y) => Reply::Close,
            Program::Browser => self.browser_at(win.inst).map_or(Reply::Ignored, |b| b.click(content, x, y)),
            Program::Editor => self.editor_at(win.inst).map_or(Reply::Ignored, |e| e.click(content, x, y)),
            Program::Media => self.media.click(content, x, y),
            Program::Viewer => {
                let Some(v) = self.viewer_at(win.inst) else {
                    return Reply::Ignored;
                };
                let act = v.click(content, x, y);
                self.viewer_act(win.inst, act)
            }
            Program::Files => {
                let Some(files) = self.files_at(win.inst) else {
                    return Reply::Ignored;
                };
                let open = files.click(content, x, y);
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
        win: Win,
        painter: &mut Painter<'_>,
        content: Rect,
        style: &Style,
        clock: Option<DateTime>,
    ) {
        let program = win.program;
        match program {
            Program::User => {
                use crate::user::window;
                painter.fill(content, Color(255, 255, 255));
                let slot = usize::from(win.inst);
                let (w, h) = window::size(slot);
                let Some(px) = window::pixels(slot) else { return };
                let mut row = [Color(0, 0, 0); window::MAX_W as usize];
                let cols = w.min(content.w) as usize;
                for y in 0..h.min(content.h) {
                    let line = &px[(y * w * 4) as usize..][..cols * 4];
                    for (i, c) in row[..cols].iter_mut().enumerate() {
                        *c = Color(line[i * 4 + 2], line[i * 4 + 1], line[i * 4]);
                    }
                    painter.pixels(content.x, content.y + y, &row[..cols]);
                }
            }
            Program::Terminal => {
                let i = usize::from(win.inst).min(TERMINALS - 1);
                let Some(console) = self.console_ref(win.inst) else {
                    painter.fill(content, TERM_BG);
                    return;
                };
                if console.view == View::Activity {
                    let on = crate::timer::now_ms().map_or(true, |t| self.cursor_on(win.inst, t));
                    shell_view(painter, content, console, style, self.sel[i], on, &self.cursor_at[i])
                } else {
                    terminal(painter, content, console, style)
                }
            }
            Program::Monitor => monitor(painter, content, &self.monitor, style),
            Program::Calculator => {
                if let Some(c) = self.calc_ref(win.inst) {
                    accessories::calculator(painter, content, c, style);
                }
            }
            // A ring-3 program now (/bin/clock); no kernel window opens.
            Program::Clock => {}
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
            Program::Browser => {
                if let Some(b) = self.browser_ref(win.inst) {
                    b.draw(painter, content, style);
                }
            }
            Program::Files => {
                if let Some(f) = self.files_ref(win.inst) {
                    f.draw(painter, content, style);
                }
            }
            Program::Editor => {
                if let Some(e) = self.editor_ref(win.inst) {
                    e.draw(painter, content, style);
                }
            }
            Program::Media => self.media.draw(painter, content, style),
            Program::Viewer => {
                if let Some(v) = self.viewer_ref(win.inst) {
                    v.draw(painter, content, style);
                }
            }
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

/// The Terminal's own colours: a neutral dark background and the Tango
/// foreground, as GNOME Terminal's default dark profile uses. The prompt
/// is Debian's default PS1: bold green user@host, bold blue folder.
const TERM_BG: Color = Color(30, 30, 30);
const TERM_FG: Color = Color(211, 215, 207);
const PROMPT_USER: Color = Color(138, 226, 52);
const PROMPT_PATH: Color = Color(114, 159, 207);
const BAR_TRACK: Color = Color(42, 42, 42);
const BAR_THUMB: Color = Color(96, 96, 96);
/// Characters one Terminal line can show (folder, prompt and text).
const STYLED: usize = 256;

/// A line's visible characters with a colour each.
struct Styled {
    chars: [u8; STYLED],
    colors: [Color; STYLED],
    len: usize,
}

impl Styled {
    fn new() -> Self {
        Self { chars: [b' '; STYLED], colors: [TERM_FG; STYLED], len: 0 }
    }

    fn put(&mut self, bytes: &[u8], color: Color) {
        for &b in bytes {
            if self.len < STYLED {
                self.chars[self.len] = b;
                self.colors[self.len] = color;
                self.len += 1;
            }
        }
    }

    /// "root@syllaslop:<folder># " in the prompt colours.
    fn prompt(&mut self, folder: &[u8]) {
        self.put(b"root@syllaslop", PROMPT_USER);
        self.put(b":", TERM_FG);
        self.put(folder, PROMPT_PATH);
        self.put(b"# ", TERM_FG);
    }
}

/// The 16 ANSI colours (Tango palette), for SGR 30-37 and 90-97.
fn ansi(index: usize, bright: bool) -> Color {
    const NORMAL: [Color; 8] = [
        Color(85, 87, 83),
        Color(239, 41, 41),
        Color(138, 226, 52),
        Color(252, 233, 79),
        Color(114, 159, 207),
        Color(173, 127, 168),
        Color(52, 226, 226),
        Color(211, 215, 207),
    ];
    const BRIGHT: [Color; 8] = [
        Color(136, 138, 133),
        Color(255, 110, 110),
        Color(170, 255, 100),
        Color(255, 245, 140),
        Color(150, 190, 240),
        Color(210, 160, 205),
        Color(120, 255, 255),
        Color(255, 255, 255),
    ];
    if bright {
        BRIGHT[index & 7]
    } else {
        NORMAL[index & 7]
    }
}

/// A logged line as the Terminal shows it: echoed commands with their
/// prompt, other text in its tone with SGR colour escapes applied.
fn styled(line: &Line, style: &Style) -> Styled {
    let mut out = Styled::new();
    let bytes = line.bytes();
    if line.tone == Tone::Command {
        let split = bytes.windows(2).position(|w| w == b"# ").unwrap_or(0);
        out.prompt(&bytes[..split]);
        out.put(&bytes[(split + 2).min(bytes.len())..], TERM_FG);
        return out;
    }
    // Everything else is plain text, as a terminal shows it; only real
    // colour escapes (from ls or a program) change the colour.
    let _ = style;
    let base = TERM_FG;
    let mut color = base;
    let mut bold = false;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            // ESC [ params letter; only `m` (colour) changes anything.
            let mut j = i + 1;
            if bytes.get(j) == Some(&b'[') {
                j += 1;
            }
            let start = j;
            while j < bytes.len() && !bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'm') {
                let params = core::str::from_utf8(&bytes[start..j]).unwrap_or("");
                for p in params.split(';') {
                    match p.parse::<usize>().unwrap_or(0) {
                        0 => {
                            color = base;
                            bold = false;
                        }
                        1 => bold = true,
                        22 => bold = false,
                        39 => color = base,
                        n @ 30..=37 => color = ansi(n - 30, bold),
                        n @ 90..=97 => color = ansi(n - 90, true),
                        _ => {}
                    }
                }
            }
            i = j + 1;
            continue;
        }
        out.put(&bytes[i..=i], color);
        i += 1;
    }
    out
}

/// Draw `cols` characters of `s` from `from` as runs of one colour.
fn draw_run(painter: &mut Painter<'_>, x: u32, y: u32, cell: u32, glyph: u32, scale: u32, s: &Styled, from: usize, cols: usize) {
    let end = (from + cols).min(s.len);
    let mut i = from;
    while i < end {
        let color = s.colors[i];
        let mut j = i + 1;
        while j < end && s.colors[j] == color {
            j += 1;
        }
        let rx = x + (i - from) as u32 * cell;
        painter.text_fixed(Rect::new(rx, y, (j - i) as u32 * cell, glyph), &s.chars[i..j], &BODY, scale, color, TERM_BG);
        i = j;
    }
}

/// Row ids for the live prompt and the completion hint under it.
const PROMPT: usize = usize::MAX;
const HINT: usize = usize::MAX - 1;

/// A selection end: (line id, column). Line ids are scrollback indexes,
/// or PROMPT for the line being typed.
pub type Pos = (usize, usize);

/// Where everything in the Terminal's main view goes.
struct Layout {
    inner: Rect,
    cell: u32,
    glyph: u32,
    line_h: u32,
    cols: usize,
    scale: u32,
    /// Rows top to bottom: (line id, first column).
    rows: [(usize, usize); 96],
    n: usize,
    total: usize,
    end: usize,
    capacity: usize,
}

/// The line being typed, styled, with where the typing starts and the cursor.
fn prompt_line(console: &Console) -> (Styled, usize, usize) {
    let mut prompt = Styled::new();
    // While a program runs, the line is its input: no shell prompt.
    if console.fg.is_none() {
        prompt.prompt(console.cwd.bytes());
    }
    let typed_at = prompt.len;
    prompt.put(console.prompt.bytes(), TERM_FG);
    let cursor = typed_at + console.prompt.cursor;
    if console.fg.is_none() {
        if let Some(suffix) = console.suggestion() {
            prompt.put(suffix, GHOST);
        }
    }
    (prompt, typed_at, cursor)
}

fn layout(console: &Console, frame: Rect, style: &Style) -> Layout {
    let scale = console.zoom.clamp(1, MAX_SCALE);
    let (cell, glyph) = (BODY.w * scale, BODY.h * scale);
    // A plain character grid: the font's own height plus one pixel.
    let line_h = glyph + scale;
    let inner = Rect::new(frame.x + 6, frame.y + 4, frame.w.saturating_sub(20), frame.h.saturating_sub(8));
    let cols = (inner.w / cell).max(8) as usize;
    let capacity = ((inner.h / line_h) as usize).clamp(1, 96);
    let mut up = [(0usize, 0usize); 96];
    let mut n = 0;
    let mut push = |up: &mut [(usize, usize); 96], n: &mut usize, id: usize, len: usize| {
        for p in (0..len.max(1).div_ceil(cols)).rev() {
            if *n < capacity {
                up[*n] = (id, p * cols);
                *n += 1;
            }
        }
    };
    if console.scroll == 0 {
        if let Some(h) = console.hint_line() {
            push(&mut up, &mut n, HINT, h.bytes().len());
        }
        let (prompt, _, cursor) = prompt_line(console);
        push(&mut up, &mut n, PROMPT, prompt.len.max(cursor + 1));
    }
    let total = console.rows();
    let end = total.saturating_sub(console.scroll);
    let mut index = end;
    while index > 0 && n < capacity {
        index -= 1;
        if let Some(line) = console.row(index) {
            push(&mut up, &mut n, index, styled(line, style).len);
        }
    }
    let mut rows = [(0usize, 0usize); 96];
    for k in 0..n {
        rows[k] = up[n - 1 - k];
    }
    Layout { inner, cell, glyph, line_h, cols, scale, rows, n, total, end, capacity }
}

/// The text position under (x, y), if it is on a line of text.
fn hit(l: &Layout, x: u32, y: u32) -> Option<Pos> {
    if l.n == 0 {
        return None;
    }
    let k = ((y.saturating_sub(l.inner.y) / l.line_h) as usize).min(l.n - 1);
    let (id, from) = l.rows[k];
    if id == HINT {
        return None;
    }
    let col = ((x.saturating_sub(l.inner.x) / l.cell) as usize).min(l.cols - 1);
    Some((id, from + col))
}

fn ordered(sel: Option<(Pos, Pos)>) -> Option<(Pos, Pos)> {
    let (a, b) = sel?;
    (a != b).then(|| if a <= b { (a, b) } else { (b, a) })
}

/// The selected text, lines joined with newlines, trailing spaces dropped.
fn selected_text(console: &Console, style: &Style, sel: (Pos, Pos), out: &mut [u8]) -> usize {
    let ((la, ca), (lb, cb)) = sel;
    let mut n = 0;
    let mut add = |n: &mut usize, s: &Styled, from: usize, to: usize, newline: bool| {
        let to = to.min(s.len);
        let mut piece = &s.chars[from.min(to)..to];
        while let [rest @ .., b' '] = piece {
            piece = rest;
        }
        for &b in piece.iter().chain(newline.then_some(&b'\n')) {
            if *n < out.len() {
                out[*n] = b;
                *n += 1;
            }
        }
    };
    let total = console.rows();
    if la != PROMPT {
        for id in la..=lb.min(total.saturating_sub(1)) {
            if let Some(line) = console.row(id) {
                let s = styled(line, style);
                let from = if id == la { ca } else { 0 };
                let to = if id == lb { cb + 1 } else { s.len };
                add(&mut n, &s, from, to, id != lb);
            }
        }
    }
    if lb == PROMPT {
        let (prompt, _, _) = prompt_line(console);
        let from = if la == PROMPT { ca } else { 0 };
        add(&mut n, &prompt, from, cb + 1, false);
    }
    n
}

/// The Terminal's main view: scrollback with the prompt inline below
/// the last line, like a real terminal.
fn shell_view(
    painter: &mut Painter<'_>,
    frame: Rect,
    console: &Console,
    style: &Style,
    sel: Option<(Pos, Pos)>,
    cursor_on: bool,
    cursor_at: &core::cell::Cell<Option<Rect>>,
) {
    painter.fill(frame, TERM_BG);
    let l = layout(console, frame, style);
    console.width.set(l.cols);
    let (cell, glyph, scale) = (l.cell, l.glyph, l.scale);
    let (prompt, typed_at, cursor) = prompt_line(console);
    let sel = ordered(sel);
    cursor_at.set(None);
    for (k, &(id, from)) in l.rows[..l.n].iter().enumerate() {
        let y = l.inner.y + k as u32 * l.line_h;
        let s = match id {
            PROMPT => prompt_line(console).0,
            HINT => {
                let mut s = Styled::new();
                if let Some(h) = console.hint_line() {
                    s.put(h.bytes(), TERM_FG);
                }
                s
            }
            index => match console.row(index) {
                Some(line) => styled(line, style),
                None => continue,
            },
        };
        draw_run(painter, l.inner.x, y, cell, glyph, scale, &s, from, l.cols);
        // Selected characters are drawn inverted.
        if let Some((a, b)) = sel {
            if id != HINT {
                for col in from..(from + l.cols).min(s.len) {
                    if a <= (id, col) && (id, col) <= b {
                        let cx = l.inner.x + (col - from) as u32 * cell;
                        painter.fill(Rect::new(cx, y, cell, l.line_h), TERM_FG);
                        painter.text_fixed(Rect::new(cx, y, cell, glyph), &s.chars[col..=col], &BODY, scale, TERM_BG, TERM_FG);
                    }
                }
            }
        }
        if id == PROMPT && (from..from + l.cols).contains(&cursor) {
            let rect = Rect::new(l.inner.x + (cursor - from) as u32 * cell, y, cell, glyph);
            cursor_at.set(Some(rect));
            if cursor_on {
                // A block cursor in the text colour, the character inverted.
                painter.fill(rect, TERM_FG);
                let under = if cursor < typed_at + console.prompt.bytes().len() { prompt.chars[cursor] } else { b' ' };
                painter.text_fixed(rect, &[under], &BODY, scale, TERM_BG, TERM_FG);
            }
        }
    }
    // Scrollbar: where the view sits in the scrollback.
    let bar = 8;
    let track = Rect::new(frame.right().saturating_sub(bar), frame.y, bar, frame.h);
    if l.total > l.capacity {
        painter.fill(track, BAR_TRACK);
        let h = ((u64::from(track.h) * l.capacity as u64 / l.total as u64) as u32).max(12).min(track.h);
        let top_line = l.end.saturating_sub(l.capacity) as u64;
        let y = track.y + ((u64::from(track.h - h) * top_line) / (l.total.saturating_sub(l.capacity).max(1)) as u64) as u32;
        painter.fill(Rect::new(track.x + 2, y.min(track.bottom().saturating_sub(h)), bar - 4, h), BAR_THUMB);
    }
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
    fn terminal_selection_copies_text_and_the_wheel_scrolls() {
        let services = Services::default();
        let mut apps = Apps::new();
        for i in 0..40 {
            apps.terminal.log(Tone::Text, format_args!("line {i}"));
        }
        let content = Rect::new(100, 100, 640, 400);
        let l = layout(&apps.terminal, content, &apps.style());
        // The row holding "line 39" is just above the prompt.
        let k = (0..l.n).find(|&k| l.rows[k].0 == 39).unwrap();
        let y = l.inner.y + k as u32 * l.line_h + 2;
        assert!(apps.select_start(Program::Terminal.into(), content, l.inner.x + 1, y));
        assert!(apps.select_to(Program::Terminal.into(), content, l.inner.x + 6 * l.cell + 1, y));
        assert_eq!(apps.key(Program::Terminal.into(), Key::Copy, &services), Reply::Redraw);
        let mut clip = [0u8; 32];
        let n = crate::clipboard::get(&mut clip);
        assert_eq!(&clip[..n], b"line 39");
        // Across lines: newline-joined.
        assert!(apps.select_start(Program::Terminal.into(), content, l.inner.x + 1, y - l.line_h));
        assert!(apps.select_to(Program::Terminal.into(), content, l.inner.x + 3 * l.cell + 1, y));
        apps.key(Program::Terminal.into(), Key::Copy, &services);
        let n = crate::clipboard::get(&mut clip);
        assert_eq!(&clip[..n], b"line 38\nline");
        assert_eq!(apps.wheel(Program::Terminal.into(), -2), Reply::Redraw);
        assert_eq!(apps.terminal.scroll, 6);
        apps.wheel(Program::Terminal.into(), 5);
        assert_eq!(apps.terminal.scroll, 0);
    }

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
        apps.opened(Program::Monitor.into(), &services);
        assert_eq!(apps.monitor.console.view, View::System);
        let reply = apps.key(Program::Monitor.into(), Key::Right, &services);
        assert_eq!(reply, Reply::Redraw);
        assert_eq!(apps.monitor.console.view, View::Cpu);
        let content = Rect::new(0, 0, 480, 330);
        let memory = tab_rect(content, 2);
        let reply = apps.click(Program::Monitor.into(), content, memory.x + 1, memory.y + 1, &services);
        assert_eq!(reply, Reply::Redraw);
        assert_eq!(apps.monitor.tab, 2);
        // Without a boot memory map the command explains what is missing.
        assert!(apps.monitor.console.row(0).unwrap().text().contains("unavailable"));
        assert_eq!(apps.key(Program::About.into(), Key::Enter, &services), Reply::Close);
        assert_eq!(apps.key(Program::Clock.into(), Key::Enter, &services), Reply::Ignored);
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
        let reply = apps.click(Program::Appearance.into(), content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(reply, Reply::Console(console::Change::Full));
        assert_eq!(apps.terminal.theme, SCHEMES[1]);
        let again = apps.click(Program::Appearance.into(), content, amber.x + 5, amber.y + 5, &services);
        assert_eq!(again, Reply::Ignored);
        let teal = accessories::wallpaper_row(accessories::appearance_body(content), 2);
        let reply = apps.click(Program::Appearance.into(), content, teal.x + 5, teal.y + 5, &services);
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
