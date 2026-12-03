//! The appserver: the single owner of the screen, the window stack, focus,
//! the pointer and the damage list. Programs never draw on their own; the
//! server repaints damaged rectangles back to front.
use core::fmt;

use super::apps::{Apps, Program, Reply, Win};
use super::canvas::{self, Painter, Style, Surface};
use super::decorator::{Decorator, Hit, MERIDIAN};
use super::dock::{self, DockView, Item};
use super::icons;
use crate::console::{Change, Console, Services};
use crate::graphics::Rect;
use crate::input::{Buttons, Key, Motion};
use crate::time::DateTime;

/// Windows open at once (several Terminals count separately).
const WINDOWS: usize = 24;
const DAMAGE: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub program: Program,
    /// Which of the program's windows this is (0 for the first).
    pub inst: u8,
    /// The outer frame, decorations included, in screen pixels.
    pub frame: Rect,
    /// Minimised to its Dock button.
    pub hidden: bool,
    /// Where a zoomed window returns when zoomed again.
    pub restore: Option<Rect>,
}

impl Window {
    pub fn win(&self) -> Win {
        Win { program: self.program, inst: self.inst }
    }
}

/// The open desktop context menu.
#[derive(Clone, Copy, Debug)]
struct Context {
    frame: Rect,
    selected: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    program: Win,
    /// For a move, the pointer's offset from the frame's top-left corner
    /// when the drag began; for a resize, its offset from the bottom-right.
    grab: (u32, u32),
    resize: bool,
}

/// A window-system event worth reporting outside the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice {
    Opened(Program),
    Closed(Program),
    Focused(Program),
    Hidden(Program),
    Zoomed(Program),
    Menu(bool),
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opened(program) => write!(f, "open {}", program.name()),
            Self::Closed(program) => write!(f, "close {}", program.name()),
            Self::Focused(program) => write!(f, "focus {}", program.name()),
            Self::Hidden(program) => write!(f, "hide {}", program.name()),
            Self::Zoomed(program) => write!(f, "zoom {}", program.name()),
            Self::Menu(open) => write!(f, "menu {}", if *open { "open" } else { "closed" }),
        }
    }
}

/// What one dispatched event asks of the run loop.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Effects {
    pub notice: Option<Notice>,
    /// The Terminal's console reported this change; mirror it on COM1.
    pub terminal: Option<Change>,
    pub reboot: bool,
    pub halt: bool,
}

/// Rectangles waiting to be repainted. Overlapping additions merge, and a
/// full list collapses into its bounding box, so the list stays bounded.
#[derive(Clone, Copy, Debug)]
pub struct Damage {
    rects: [Rect; DAMAGE],
    len: usize,
}

impl Damage {
    pub const fn new() -> Self {
        Self {
            rects: [Rect::new(0, 0, 0, 0); DAMAGE],
            len: 0,
        }
    }

    pub fn add(&mut self, rect: Rect) {
        if rect.is_empty() {
            return;
        }
        if let Some(existing) = self.rects[..self.len]
            .iter_mut()
            .find(|existing| existing.intersects(rect))
        {
            *existing = existing.union(rect);
            return;
        }
        if self.len == DAMAGE {
            let all = self.rects.iter().fold(rect, |all, r| all.union(*r));
            self.rects[0] = all;
            self.len = 1;
            return;
        }
        self.rects[self.len] = rect;
        self.len += 1;
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn take(&mut self) -> Self {
        core::mem::replace(self, Self::new())
    }
}

pub struct Server {
    screen: Rect,
    /// Bottom to top; the last window has focus unless it is hidden.
    /// Hidden windows sit at the bottom.
    stack: [Window; WINDOWS],
    depth: usize,
    cursor: (u32, u32),
    pointer_enabled: bool,
    buttons: Buttons,
    drag: Option<Drag>,
    /// A text selection being dragged out in this program's window.
    selecting: Option<Win>,
    /// A program window holding the pointer after a press in its content,
    /// and the button (1 left, 2 right): it gets moves while that button
    /// is held, then the release.
    grab: Option<(Win, u32)>,
    /// The cursor blink phase last drawn (see `blink`).
    blink_on: bool,
    /// The title bar control under the pointer, drawn lit.
    hot: Option<(Win, Hit)>,
    /// The Dock task tile under the pointer (for its tooltip).
    dock_hover: Option<usize>,
    /// The pointer rests on the clock (for its tooltip).
    clock_hover: bool,
    /// The open month calendar: (year, month).
    calendar: Option<(i32, u8)>,
    /// The desktop's right-click menu, when open.
    context: Option<Context>,
    /// Last titlebar click (window + timestamp in ms) for double-click zoom.
    title_click: Option<(Win, u64)>,
    /// The open launcher menu and its selected entry.
    menu: Option<usize>,
    clock: Option<DateTime>,
    /// The selected desktop icon.
    selected_icon: Option<usize>,
    damage: Damage,
    decorator: &'static dyn Decorator,
    apps: Apps,
}

impl Server {
    pub fn new(screen: Rect, pointer_enabled: bool) -> Self {
        Self {
            screen,
            stack: [Window {
                program: Program::Terminal,
                inst: 0,
                frame: Rect::new(0, 0, 0, 0),
                hidden: false,
                restore: None,
            }; WINDOWS],
            depth: 0,
            cursor: (screen.w / 2, screen.h / 2),
            pointer_enabled,
            buttons: Buttons::default(),
            drag: None,
            selecting: None,
            grab: None,
            blink_on: true,
            hot: None,
            dock_hover: None,
            clock_hover: false,
            calendar: None,
            context: None,
            title_click: None,
            menu: None,
            clock: None,
            selected_icon: None,
            damage: Damage::new(),
            decorator: &MERIDIAN,
            apps: Apps::new(),
        }
    }

    pub fn terminal(&self) -> &Console {
        &self.apps.terminal
    }

    /// Changing the Terminal from outside damages its window.
    pub fn terminal_mut(&mut self) -> &mut Console {
        self.damage_content(Program::Terminal);
        &mut self.apps.terminal
    }

    pub fn windows(&self) -> &[Window] {
        &self.stack[..self.depth]
    }

    pub fn focused(&self) -> Option<Program> {
        self.windows()
            .last()
            .filter(|window| !window.hidden)
            .map(|window| window.program)
    }

    pub fn is_open(&self, program: Program) -> bool {
        self.index(program).is_some()
    }

    /// The focused window, with its instance.
    pub fn focused_win(&self) -> Option<Win> {
        self.windows().last().filter(|window| !window.hidden).map(Window::win)
    }

    pub fn menu(&self) -> Option<usize> {
        self.menu
    }

    pub fn cursor(&self) -> (u32, u32) {
        self.cursor
    }

    pub fn selected_icon(&self) -> Option<usize> {
        self.selected_icon
    }

    /// Hand DOOM its loaded game, or say why there is none.
    pub fn attach_doom(&mut self, game: Result<crate::doom::Game, &'static str>) {
        match game {
            Ok(game) => self.apps.doom = Some(game),
            Err(problem) => self.apps.doom_problem = problem,
        }
    }

    /// Whether a DOOM window is showing and wants frames.
    pub fn doom_visible(&self) -> bool {
        self.apps.doom.is_some()
            && self
                .index(Program::Doom)
                .is_some_and(|index| !self.stack[index].hidden)
    }

    /// Advance the game to `now_ms` with the keys held down. The world runs
    /// only while its window has focus. Returns a map that just started.
    pub fn animate(&mut self, now_ms: u64, controls: crate::doom::Controls) -> Option<[u8; 4]> {
        if !self.doom_visible() {
            return None;
        }
        let focused = self.focused() == Some(Program::Doom) && self.menu.is_none();
        let game = self.apps.doom.as_mut()?;
        if game.advance(now_ms, controls, focused) {
            self.damage_content(Program::Doom);
        }
        self.apps.doom.as_mut()?.take_announcement()
    }

    pub fn invalidate(&mut self) {
        self.damage.add(self.screen);
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty()
    }

    /// Open `program`, or bring its window forward if it is already open.
    pub fn open(&mut self, program: Program, services: &Services) -> Effects {
        let mut effects = Effects::default();
        self.open_into(program, services, &mut effects);
        effects
    }

    /// A key from the PS/2 keyboard: window-manager chords first, then the
    /// open menu, then the focused window.
    pub fn key(&mut self, key: Key, services: &Services) -> Effects {
        let mut fx = Effects::default();
        if self.calendar.is_some() {
            match key {
                Key::Escape => self.toggle_calendar(),
                Key::Left | Key::PageUp => self.step_calendar(-1),
                Key::Right | Key::PageDown => self.step_calendar(1),
                _ => {}
            }
            return fx;
        }
        match (key, self.menu) {
            (Key::Menu, menu) => {
                let next = if menu.is_some() { None } else { Some(0) };
                self.set_menu(next, &mut fx);
            }
            (Key::Escape, Some(_)) => self.set_menu(None, &mut fx),
            (Key::Up, Some(index)) => {
                let previous = index.checked_sub(1).unwrap_or(dock::MENU.len() - 1);
                self.set_menu(Some(previous), &mut fx);
            }
            (Key::Down, Some(index)) => {
                self.set_menu(Some((index + 1) % dock::MENU.len()), &mut fx);
            }
            (Key::Enter, Some(index)) => self.activate(index, services, &mut fx),
            (_, Some(_)) => {}
            (Key::NextWindow, None) => {
                if self.depth > 1 || self.windows().first().is_some_and(|w| w.hidden) {
                    let bottom = self.stack[0].win();
                    self.raise(bottom, &mut fx);
                }
            }
            (Key::CloseWindow, None) => {
                if let Some(top) = self.focused_win() {
                    self.close(top, &mut fx);
                }
            }
            (Key::Function(11), None) => {
                if let Some(top) = self.focused_win() {
                    self.zoom(top, &mut fx);
                }
            }
            (key, None) => {
                if let Some(top) = self.focused_win() {
                    self.deliver(top, key, services, &mut fx);
                }
            }
        }
        fx
    }

    /// COM1 always drives the Terminal, opening or restoring it as needed,
    /// so the serial recovery path keeps working whatever has focus.
    pub fn serial_key(&mut self, key: Key, services: &Services) -> Effects {
        let mut fx = Effects::default();
        if !self.is_open(Program::Terminal) {
            self.open_into(Program::Terminal, services, &mut fx);
        }
        self.deliver(Win::first(Program::Terminal), key, services, &mut fx);
        fx
    }

    /// One PS/2 mouse report: move the pointer, continue or end a drag, and
    /// act on a left-button press.
    pub fn motion(&mut self, motion: Motion, services: &Services) -> Effects {
        let mut fx = Effects::default();
        let (old_x, old_y) = self.cursor;
        let limit = |value: u32, delta: i32, extent: u32| {
            (i64::from(value) + i64::from(delta)).clamp(0, i64::from(extent.saturating_sub(1)))
                as u32
        };
        let x = limit(old_x, motion.dx, self.screen.w);
        let y = limit(old_y, motion.dy, self.screen.h);
        if (x, y) != (old_x, old_y) {
            self.cursor = (x, y);
            if self.pointer_enabled {
                self.damage.add(canvas::cursor_rect(old_x, old_y));
                self.damage.add(canvas::cursor_rect(x, y));
            }
        }
        let pressed = motion.buttons.left && !self.buttons.left;
        let secondary = motion.buttons.right && !self.buttons.right;
        let middle = motion.buttons.middle && !self.buttons.middle;
        self.buttons = motion.buttons;
        self.update_hot();
        self.update_dock_hover(x, y);
        if self.context.is_some() {
            self.context_motion(x, y, pressed || secondary, services, &mut fx);
            return fx;
        }
        if motion.wheel != 0 {
            self.wheel(x, y, motion.wheel, services, &mut fx);
        }
        if middle && dock::bar(self.screen).contains(x, y) {
            if let Some(program) = self.task_at(x, y) {
                self.close(program, &mut fx);
                return fx;
            }
        }
        if let Some((win, button)) = self.grab {
            use crate::user::window;
            match self.index_win(win) {
                Some(index) => {
                    let content = self.decorator.content(self.stack[index].frame);
                    let slot = usize::from(win.inst);
                    let (a, b) = super::apps::user_pointer_pos(content, slot, x, y);
                    let held = if button == 2 { motion.buttons.right } else { motion.buttons.left };
                    if !held {
                        window::push(slot, window::Event { kind: window::EV_UP, a, b, c: button });
                        self.grab = None;
                    } else if (x, y) != (old_x, old_y) {
                        window::push(slot, window::Event { kind: window::EV_MOVE, a, b, c: button });
                    }
                    if held {
                        return fx;
                    }
                }
                None => self.grab = None,
            }
        }
        // Over a program window's content: hover moves (c = 0), and the
        // right button goes to the program instead of the desktop menu.
        if self.grab.is_none() && self.drag.is_none() {
            use crate::user::window;
            let top = self.windows().iter().rev().find(|w| !w.hidden && w.frame.contains(x, y)).copied();
            if let Some(w) = top.filter(|w| w.program == Program::User) {
                let content = self.decorator.content(w.frame);
                let slot = usize::from(w.inst);
                let surf = super::apps::user_surface_rect(content, slot);
                if surf.contains(x, y) {
                    let (a, b) = super::apps::user_pointer_pos(content, slot, x, y);
                    if secondary {
                        self.raise(w.win(), &mut fx);
                        window::push(slot, window::Event { kind: window::EV_DOWN, a, b, c: 2 });
                        self.grab = Some((w.win(), 2));
                        return fx;
                    }
                    if !motion.buttons.left && !motion.buttons.right && (x, y) != (old_x, old_y) {
                        window::push(slot, window::Event { kind: window::EV_MOVE, a, b, c: 0 });
                    }
                }
            }
        }
        if let Some(program) = self.selecting {
            if motion.buttons.left {
                if let Some(index) = self.index_win(program) {
                    let content = self.decorator.content(self.stack[index].frame);
                    if self.apps.select_to(program, content, x, y) {
                        self.damage_content(program);
                    }
                }
                return fx;
            }
            self.selecting = None;
        }
        if secondary && self.drag.is_none() {
            self.open_context(x, y);
            return fx;
        }
        match self.drag {
            Some(drag) if motion.buttons.left => self.drag_to(drag),
            Some(_) => self.drag = None,
            None if pressed => self.press(x, y, services, &mut fx),
            None => {}
        }
        fx
    }

    /// The wheel scrolls the window under the pointer.
    fn wheel(&mut self, x: u32, y: u32, notches: i32, services: &Services, fx: &mut Effects) {
        let window = self.windows().iter().rev().find(|w| !w.hidden && w.frame.contains(x, y)).copied();
        if let Some(window) = window {
            let reply = self.apps.wheel(window.win(), notches);
            self.apply(window.win(), reply, services, fx);
        }
    }

    /// Blink the Terminal's cursor: call often with the time in ms.
    pub fn blink(&mut self, now_ms: u64) {
        let Some(win) = self.focused_win().filter(|w| w.program == Program::Terminal) else {
            return;
        };
        let on = self.apps.cursor_on(win.inst, now_ms);
        if on != self.blink_on {
            self.blink_on = on;
            {
                if let Some(rect) = self.apps.cursor_rect(win.inst) {
                    self.damage.add(rect);
                }
            }
        }
    }

    /// A clock reading in UNIX seconds (`time::now`). `None` means it could
    /// not be read, so the last time stays on show. The Dock is repainted
    /// when its text changes (minutes, or seconds when shown); the Clock
    /// every second.
    pub fn tick(&mut self, unix: Option<i64>) {
        let Some(unix) = unix else {
            return;
        };
        let prefs = super::prefs::get();
        let time = crate::time::at(unix, prefs.offset());
        let previous = self.clock.replace(time);
        if previous == Some(time) {
            return;
        }
        let shown = |t: DateTime| (t.year, t.month, t.day, t.hour, t.minute, if prefs.seconds { t.second } else { 0 }, t.offset);
        if previous.map(shown) != Some(shown(time)) {
            self.damage.add(dock::clock(self.screen));
        }
        if previous.map(|t| (t.year, t.month, t.day, t.offset)) != Some((time.year, time.month, time.day, time.offset)) {
            if self.calendar.is_some() {
                self.damage.add(dock::calendar_frame(self.screen));
            }
            if self.clock_hover {
                self.damage_clock_tip();
            }
        }
    }

    /// Repaint and clear every damaged rectangle; returns what was painted.
    pub fn repaint(&mut self, surface: &mut dyn Surface) -> Damage {
        let damage = self.damage.take();
        for &clip in damage.rects() {
            self.paint(surface, clip);
        }
        damage
    }

    /// Paint the scene inside `clip`, back to front: wallpaper, desktop
    /// icons, windows from the bottom of the stack, the Dock and its menu,
    /// then the pointer.
    pub fn paint(&self, surface: &mut dyn Surface, clip: Rect) {
        let clip = clip.intersect(self.screen);
        if clip.is_empty() {
            return;
        }
        let mut painter = Painter::new(surface, clip);
        let style = self.apps.style();
        let wallpaper = self.apps.wallpaper;
        let work = self.work_area();
        // Every program fills its whole content area, so anything below the
        // topmost visible window that intersects `clip` is hidden inside that
        // window's content rectangle. Split `clip` around that hole into up to
        // four exposed strips so dragging a window never repaints the wallpaper
        // or background windows behind it.
        let occluder = self
            .windows()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, w)| {
                if w.hidden {
                    return None;
                }
                let hole = self.decorator.content(w.frame).intersect(clip);
                (!hole.is_empty()).then_some((i, hole))
            });
        let start_window = match occluder {
            Some((top_idx, hole)) => {
                let strips = [
                    Rect::new(clip.x, clip.y, clip.w, hole.y - clip.y),
                    Rect::new(clip.x, hole.bottom(), clip.w, clip.bottom() - hole.bottom()),
                    Rect::new(clip.x, hole.y, hole.x - clip.x, hole.h),
                    Rect::new(hole.right(), hole.y, clip.right() - hole.right(), hole.h),
                ];
                for strip in strips {
                    if strip.is_empty() {
                        continue;
                    }
                    let mut sp = painter.clipped(strip);
                    canvas::backdrop(&mut sp, self.screen, wallpaper);
                    if super::prefs::get().icons {
                        icons::desktop(&mut sp, self.screen, wallpaper, self.selected_icon, &style);
                    }
                    for (index, window) in self.windows()[..top_idx].iter().enumerate() {
                        if window.hidden || !sp.visible(shadowed(window.frame)) {
                            continue;
                        }
                        self.paint_window(&mut sp, work, index, window, &style);
                    }
                }
                top_idx
            }
            None => {
                canvas::backdrop(&mut painter, self.screen, wallpaper);
                if super::prefs::get().icons {
                    icons::desktop(&mut painter, self.screen, wallpaper, self.selected_icon, &style);
                }
                0
            }
        };
        for (index, window) in self.windows().iter().enumerate().skip(start_window) {
            if window.hidden || !painter.visible(shadowed(window.frame)) {
                continue;
            }
            self.paint_window(&mut painter, work, index, window, &style);
        }
        let view = DockView {
            menu: self.menu,
            tasks: self.tasks().map(|t| t.map(|w| w.program)),
            focused: self.focused(),
            clock: self.clock,
            wallpaper: self.apps.wallpaper,
            hover: self.dock_hover,
            clock_hover: self.clock_hover,
        };
        dock::draw(&mut painter, self.screen, &style, &view);
        if let Some(context) = self.context {
            dock::draw_context(&mut painter, context.frame, context.selected, &style);
        }
        if let Some((year, month)) = self.calendar {
            dock::draw_calendar(&mut painter, dock::calendar_frame(self.screen), year, month, self.clock, &style);
        }
        if self.pointer_enabled {
            canvas::cursor(&mut painter, self.cursor);
        }
    }

    fn paint_window(
        &self,
        painter: &mut Painter<'_>,
        work: Rect,
        index: usize,
        window: &Window,
        style: &Style,
    ) {
        let focused = index + 1 == self.depth;
        let maximized = window.restore.is_some();
        if !maximized {
            shadow(&mut painter.clipped(work), window.frame, focused);
        }
        // A program's window carries the title the program gave.
        let title = match window.program {
            Program::User => core::str::from_utf8(crate::user::window::title(usize::from(window.inst)))
                .ok()
                .filter(|t| !t.is_empty())
                .unwrap_or("Program"),
            p => p.title(),
        };
        self.decorator.draw(
            painter,
            window.frame,
            title,
            focused,
            self.hot
                .filter(|&(program, _)| program == window.program)
                .map(|(_, hit)| hit),
            style,
        );
        let content = self.decorator.content(window.frame);
        let mut inside = painter.clipped(content);
        if !inside.clip.is_empty() {
            self.apps
                .draw(window.win(), &mut inside, content, style, self.clock);
        }
        if !maximized && Self::resizable(window) {
            self.decorator.grip(painter, window.frame, focused);
        }
    }

    /// The first window of `program`.
    fn index(&self, program: Program) -> Option<usize> {
        self.windows()
            .iter()
            .position(|window| window.program == program)
    }

    fn index_win(&self, win: Win) -> Option<usize> {
        self.windows().iter().position(|window| window.win() == win)
    }

    /// The frame of the visible top window.
    fn top_frame(&self) -> Option<Rect> {
        self.windows()
            .last()
            .filter(|window| !window.hidden)
            .map(|window| window.frame)
    }

    /// The screen below the Dock, where windows live.
    fn work_area(&self) -> Rect {
        dock::work(self.screen)
    }

    fn damage_content(&mut self, program: impl Into<Win>) {
        if let Some(index) = self.index_win(program.into()) {
            let content = self.decorator.content(self.stack[index].frame);
            self.damage.add(content);
        }
    }

    fn damage_dock(&mut self) {
        self.damage.add(dock::bar(self.screen));
    }

    /// Open `program`; if it is already open, raise its first window, or
    /// with `new` (the launcher, icons, the desktop menu) open another
    /// window when the program allows several.
    fn open_into(&mut self, program: Program, services: &Services, fx: &mut Effects) {
        self.open_window(program, false, services, fx)
    }

    fn open_window(&mut self, program: Program, new: bool, services: &Services, fx: &mut Effects) {
        // Clock, Calculator, Image Viewer, Text Editor, Files, System
        // Monitor and About are ring-3 programs (/bin/clock, /bin/calc,
        // /bin/view, /bin/edit, /bin/files, /bin/monitor, /bin/about):
        // each launch starts one, and its window arrives through the
        // program-window path.
        let program_file: Option<(&[u8], &[u8])> = match program {
            Program::Clock => Some((b"/bin/clock", b"clock")),
            Program::Calculator => Some((b"/bin/calc", b"calc")),
            Program::Viewer => Some((b"/bin/view", b"view")),
            Program::Editor => Some((b"/bin/edit", b"edit")),
            Program::Files => Some((b"/bin/files", b"files")),
            Program::Monitor => Some((b"/bin/monitor", b"monitor")),
            Program::About => Some((b"/bin/about", b"about")),
            _ => None,
        };
        if let Some((file, name)) = program_file {
            use crate::console::unix::{resolve, Path};
            if let Some(path) = resolve(&Path::ROOT, file) {
                let _ = crate::user::launch(&path, &[name]);
            }
            return;
        }
        if let Some(index) = self.index(program) {
            if !(new && program.multi()) {
                let win = self.stack[index].win();
                self.raise(win, fx);
                return;
            }
        }
        if self.depth == WINDOWS {
            return;
        }
        // The lowest free instance number for this program.
        let Some(inst) = (0..program.max_windows())
            .find(|&i| self.index_win(Win { program, inst: i }).is_none())
        else {
            return;
        };
        if inst > 0 && !program.multi() {
            return;
        }
        let area = self.work_area();
        let (w, h) = program.size();
        let (w, h) = (w.min(area.w), h.min(area.h));
        let (x, y) = program.place(area, w, h);
        // Later windows of the same program cascade down and right.
        let step = 28 * u32::from(inst);
        let x = (x + step).min(area.right().saturating_sub(w));
        let y = (y + step).min(area.bottom().saturating_sub(h));
        let frame = Rect::new(x, y, w, h);
        let win = Win { program, inst };
        // The previous top window loses its focused title colours.
        if let Some(previous) = self.top_frame() {
            self.damage.add(shadowed(previous));
        }
        self.stack[self.depth] = Window {
            program,
            inst,
            frame,
            hidden: false,
            restore: None,
        };
        self.depth += 1;
        self.apps.opened(win, services);
        self.apps.resized(win, self.decorator.content(frame));
        self.damage.add(shadowed(frame));
        self.damage_dock();
        fx.notice = Some(Notice::Opened(program));
    }

    /// Bring `program` to the top, restoring it if it was minimised. Only a
    /// real change of focus is reported.
    fn raise(&mut self, program: impl Into<Win>, fx: &mut Effects) {
        let program: Win = program.into();
        let Some(index) = self.index_win(program) else {
            return;
        };
        let top = self.depth - 1;
        if index == top && !self.stack[index].hidden {
            return;
        }
        let previous = self.top_frame();
        let mut window = self.stack[index];
        window.hidden = false;
        self.stack.copy_within(index + 1..self.depth, index);
        self.stack[top] = window;
        self.damage.add(shadowed(window.frame));
        if let Some(previous) = previous {
            self.damage.add(shadowed(previous));
        }
        self.damage_dock();
        fx.notice = Some(Notice::Focused(program.program));
    }

    /// Hide `program` to its Dock button; it moves to the bottom of the
    /// stack and the next window takes focus.
    fn minimize(&mut self, program: impl Into<Win>, fx: &mut Effects) {
        let program: Win = program.into();
        let Some(index) = self.index_win(program) else {
            return;
        };
        let mut window = self.stack[index];
        if window.hidden {
            return;
        }
        window.hidden = true;
        self.stack.copy_within(0..index, 1);
        self.stack[0] = window;
        if self.drag.is_some_and(|drag| drag.program == program) {
            self.drag = None;
        }
        self.damage.add(shadowed(window.frame));
        if let Some(top) = self.top_frame() {
            self.damage.add(shadowed(top));
        }
        self.damage_dock();
        fx.notice = Some(Notice::Hidden(program.program));
    }

    /// Fill the work area with `program`'s window, or return it to the
    /// frame it had before.
    fn resizable(_window: &Window) -> bool {
        true
    }

    fn zoom(&mut self, program: impl Into<Win>, fx: &mut Effects) {
        let program: Win = program.into();
        let Some(index) = self.index_win(program) else {
            return;
        };
        if !Self::resizable(&self.stack[index]) {
            return;
        }
        let area = self.work_area();
        let window = &mut self.stack[index];
        let old = window.frame;
        match window.restore.take() {
            Some(frame) => window.frame = frame,
            None => {
                window.restore = Some(old);
                window.frame = area;
            }
        }
        let new = window.frame;
        self.damage.add(shadowed(old));
        self.damage.add(shadowed(new));
        self.apps.resized(program, self.decorator.content(new));
        fx.notice = Some(Notice::Zoomed(program.program));
    }

    fn close(&mut self, program: impl Into<Win>, fx: &mut Effects) {
        let program: Win = program.into();
        self.apps.closed(program);
        if program == Program::Media {
            self.apps.media.stop();
        }
        let Some(index) = self.index_win(program) else {
            return;
        };
        let frame = self.stack[index].frame;
        self.stack.copy_within(index + 1..self.depth, index);
        self.depth -= 1;
        if self.drag.is_some_and(|drag| drag.program == program) {
            self.drag = None;
        }
        self.damage.add(shadowed(frame));
        // The new top window gains the focused title colours.
        if let Some(top) = self.top_frame() {
            self.damage.add(shadowed(top));
        }
        self.damage_dock();
        fx.notice = Some(Notice::Closed(program.program));
    }

    fn set_menu(&mut self, menu: Option<usize>, fx: &mut Effects) {
        let toggled = menu.is_some() != self.menu.is_some();
        self.menu = menu;
        self.damage.add(dock::menu(self.screen));
        self.damage.add(dock::launcher(self.screen));
        if toggled {
            fx.notice = Some(Notice::Menu(menu.is_some()));
        }
    }

    fn activate(&mut self, index: usize, services: &Services, fx: &mut Effects) {
        self.set_menu(None, fx);
        match dock::MENU[index] {
            Item::Launch(program) => self.open_window(program, true, services, fx),
            Item::Reboot => fx.reboot = true,
            Item::Halt => fx.halt = true,
        }
    }

    fn deliver(&mut self, program: Win, key: Key, services: &Services, fx: &mut Effects) {
        let reply = self.apps.key(program, key, services);
        self.apply(program, reply, services, fx);
    }

    fn apply(&mut self, program: Win, reply: Reply, services: &Services, fx: &mut Effects) {
        match reply {
            Reply::Ignored => {}
            Reply::Redraw => self.damage_content(program),
            Reply::Console(change) => {
                match change {
                    Change::None => {}
                    // Theme and zoom restyle the whole desktop.
                    Change::Full => self.invalidate(),
                    _ => self.damage_content(program),
                }
                // Serial mirrors the first Terminal only.
                if program.inst == 0 {
                    fx.terminal = Some(change);
                }
            }
            Reply::Restyle => self.invalidate(),
            Reply::Close => self.close(program, fx),
            Reply::Open(other) => {
                self.damage_content(program);
                if self.is_open(other) {
                    self.damage_content(other);
                }
                self.open_into(other, services, fx);
            }
            Reply::OpenNew(other) => {
                self.damage_content(program);
                self.open_window(other, true, services, fx);
            }
        }
    }

    fn drag_to(&mut self, drag: Drag) {
        let Some(index) = self.index_win(drag.program) else {
            self.drag = None;
            return;
        };
        let old = self.stack[index].frame;
        let area = self.work_area();
        if drag.resize {
            self.resize_to(index, drag);
            return;
        }
        if let Some(restored) = self.stack[index].restore.take() {
            let grab_x = restored.w / 2;
            let grab_y = drag.grab.1.min(20);
            let x = self.cursor.0.saturating_sub(grab_x).clamp(
                area.x,
                area.right().saturating_sub(restored.w).max(area.x),
            );
            let y = self.cursor.1.saturating_sub(grab_y).clamp(
                area.y,
                area.bottom().saturating_sub(restored.h).max(area.y),
            );
            let frame = Rect::new(x, y, restored.w, restored.h);
            self.stack[index].frame = frame;
            self.drag = Some(Drag { grab: (grab_x, grab_y), ..drag });
            self.damage.add(shadowed(old));
            self.damage.add(shadowed(frame));
            self.apps.resized(drag.program, self.decorator.content(frame));
            return;
        }
        let x = self.cursor.0.saturating_sub(drag.grab.0).clamp(
            area.x,
            area.right().saturating_sub(old.w).max(area.x),
        );
        let y = self.cursor.1.saturating_sub(drag.grab.1).clamp(
            area.y,
            area.bottom().saturating_sub(old.h).max(area.y),
        );
        if (x, y) != (old.x, old.y) {
            let frame = Rect::new(x, y, old.w, old.h);
            self.stack[index].frame = frame;
            self.damage.add(shadowed(old));
            self.damage.add(shadowed(frame));
        }
    }

    /// Keep music playing; repaint the player while it is open.
    /// Give running programs their share of the CPU and show their output;
    /// open, repaint and close the windows they asked for. True when the
    /// first Terminal (the one COM1 mirrors) changed.
    pub fn pump_programs(&mut self, services: &Services, fx: &mut Effects) -> bool {
        use crate::user::window;
        super::apps::serve_reports(services);
        let changed = self.apps.pump_programs();
        for inst in 0..super::apps::TERMINALS as u8 {
            if changed & (1 << inst) != 0 {
                self.damage_content(Win { program: Program::Terminal, inst });
            }
        }
        while let Some(slot) = window::take_new() {
            self.open_user(slot as u8, services, fx);
        }
        while let Some(slot) = window::take_gone() {
            self.close(Win { program: Program::User, inst: slot as u8 }, fx);
        }
        // /bin/files asked for documents to be opened.
        while let Some((path, n)) = window::take_open() {
            let reply = self.apps.open_document(&path[..n]);
            self.apply(Win { program: Program::Files, inst: 0 }, reply, services, fx);
        }
        // /bin/view asked for its picture as the wallpaper.
        if let Some((path, n)) = window::take_wallpaper() {
            if self.apps.picture_wallpaper(&path[..n]) {
                self.invalidate();
            }
        }
        for slot in 0..window::MAX as u8 {
            if window::take_dirty(usize::from(slot)) {
                self.damage_content(Win { program: Program::User, inst: slot });
            }
        }
        changed & 1 != 0
    }

    /// Open the window a program asked for: its content is the size it
    /// gave, the frame adds the decorations.
    fn open_user(&mut self, slot: u8, services: &Services, fx: &mut Effects) {
        let win = Win { program: Program::User, inst: slot };
        if self.depth == WINDOWS || self.index_win(win).is_some() {
            return;
        }
        let (cw, ch) = crate::user::window::size(usize::from(slot));
        let probe = Rect::new(0, 0, 1000, 1000);
        let inner = self.decorator.content(probe);
        let area = self.work_area();
        let w = (cw + probe.w - inner.w).min(area.w);
        let h = (ch + probe.h - inner.h).min(area.h);
        let (x, y) = Program::User.place(area, w, h);
        let step = 28 * u32::from(slot);
        let x = (x + step).min(area.right().saturating_sub(w));
        let y = (y + step).min(area.bottom().saturating_sub(h));
        let frame = Rect::new(x, y, w, h);
        if let Some(previous) = self.top_frame() {
            self.damage.add(shadowed(previous));
        }
        self.stack[self.depth] = Window { program: Program::User, inst: slot, frame, hidden: false, restore: None };
        self.depth += 1;
        self.apps.opened(win, services);
        self.damage.add(shadowed(frame));
        self.damage_dock();
        fx.notice = Some(Notice::Opened(Program::User));
    }

    pub fn pump_media(&mut self) {
        if self.apps.media.pump() && self.is_open(Program::Media) {
            self.damage_content(Program::Media);
        }
    }

    /// Run Wander's deferred page load (after its "Loading" status has been
    /// drawn), then repaint it.
    pub fn pump_browser(&mut self) {
        let changed = self.apps.pump_browsers();
        for inst in 0..super::apps::EXTRA as u8 {
            let win = Win { program: Program::Browser, inst };
            if changed & (1 << inst) != 0 && self.index_win(win).is_some() {
                self.damage_content(win);
            }
        }
    }

    /// A background time sync ended: tell the Terminals (bit per window)
    /// that asked. True if Terminal 0 got a line (for COM1).
    pub fn time_synced(&mut self, result: Result<i64, &'static str>, waiters: u32) -> bool {
        for inst in 0..super::apps::TERMINALS as u8 {
            if waiters & (1 << inst) == 0 {
                continue;
            }
            if let Some(c) = self.apps.console(inst) {
                crate::console::sync_result(c, result);
                self.damage_content(Win { program: Program::Terminal, inst });
            }
        }
        // The Date & Time panel shows the new state.
        self.invalidate();
        waiters & 1 != 0
    }

    /// Wander's line about its last finished load, for the serial log.
    pub fn take_wander_report(&mut self) -> Option<([u8; 300], usize)> {
        self.apps.take_wander_report()
    }

    /// A right click on bare desktop opens the context menu there.
    fn open_context(&mut self, x: u32, y: u32) {
        let on_window = self
            .windows()
            .iter()
            .any(|window| !window.hidden && window.frame.contains(x, y));
        if self.menu.is_some() || on_window || dock::bar(self.screen).contains(x, y) {
            return;
        }
        self.select_icon(None);
        let frame = dock::context_frame(self.screen, x, y);
        self.context = Some(Context {
            frame,
            selected: None,
        });
        self.damage.add(shadowed(frame));
    }

    /// With the context menu open, the pointer selects its rows; any click
    /// closes it, and a click on a row opens that program.
    fn context_motion(&mut self, x: u32, y: u32, clicked: bool, services: &Services, fx: &mut Effects) {
        let Some(mut context) = self.context else {
            return;
        };
        let item = (0..dock::CONTEXT.len()).find(|&i| dock::context_item(context.frame, i).contains(x, y));
        if item != context.selected {
            context.selected = item;
            self.context = Some(context);
            self.damage.add(context.frame);
        }
        if clicked {
            self.context = None;
            self.damage.add(context.frame);
            if let Some(index) = item {
                self.open_into(dock::CONTEXT[index], services, fx);
            }
        }
    }

    /// Track which title bar control is under the pointer and repaint the
    /// title bars whose highlight changes. Nothing is lit during a drag or
    /// while the launcher menu is open.
    fn update_hot(&mut self) {
        let (x, y) = self.cursor;
        let hot = if self.drag.is_some() || self.menu.is_some() || self.context.is_some() {
            None
        } else {
            self.windows()
                .iter()
                .rev()
                .find(|window| !window.hidden && window.frame.contains(x, y))
                .and_then(|window| match self.decorator.hit(window.frame, x, y) {
                    Hit::Zoom if !Self::resizable(window) => None,
                    hit @ (Hit::Close | Hit::Zoom | Hit::Minimize) => Some((window.win(), hit)),
                    _ => None,
                })
        };
        if hot == self.hot {
            return;
        }
        for (program, _) in [self.hot, hot].into_iter().flatten() {
            if let Some(index) = self.index_win(program) {
                let frame = self.stack[index].frame;
                let top = self.decorator.content(frame).y.saturating_sub(frame.y);
                self.damage.add(Rect::new(frame.x, frame.y, frame.w, top));
            }
        }
        self.hot = hot;
    }

    /// Track which Dock task the pointer rests on; repaint the old and new
    /// tooltips when it changes.
    fn update_dock_hover(&mut self, x: u32, y: u32) {
        let on_clock = dock::clock(self.screen).contains(x, y) && self.menu.is_none() && self.calendar.is_none();
        if on_clock != self.clock_hover {
            self.clock_hover = on_clock;
            self.damage_clock_tip();
        }
        let tasks = self.tasks();
        let count = tasks.iter().flatten().count();
        let hover = (0..count).find(|&slot| dock::task(self.screen, slot, count).contains(x, y)).filter(|_| self.menu.is_none());
        if hover == self.dock_hover {
            return;
        }
        for slot in [self.dock_hover, hover].into_iter().flatten() {
            if let Some(program) = tasks.iter().flatten().nth(slot) {
                self.damage.add(dock::tooltip(self.screen, slot, count, program.title().as_bytes()));
                self.damage.add(dock::task(self.screen, slot, count));
            }
        }
        self.dock_hover = hover;
    }

    /// Repaint where the clock's tooltip is (or was).
    fn damage_clock_tip(&mut self) {
        if let Some(time) = self.clock {
            let mut buf = [0u8; 64];
            let n = dock::clock_tip_text(&time, &mut buf);
            self.damage.add(dock::clock_tooltip(self.screen, &buf[..n]));
            // The Dock paints its tooltips only when the bar is repainted.
            self.damage.add(dock::clock(self.screen));
        }
    }

    /// Open the calendar on the current month, or close it.
    fn toggle_calendar(&mut self) {
        let frame = dock::calendar_frame(self.screen);
        self.calendar = match self.calendar {
            Some(_) => None,
            None => Some(self.clock.map_or((2026, 1), |t| (t.year, t.month))),
        };
        if self.clock_hover {
            self.clock_hover = false;
            self.damage_clock_tip();
        }
        self.damage.add(frame);
    }

    fn step_calendar(&mut self, step: i32) {
        if let Some((year, month)) = self.calendar {
            self.calendar = Some(dock::step_month(year, month, step));
            self.damage.add(dock::calendar_frame(self.screen));
        }
    }

    /// A click while the calendar is open: its arrows change the month, a
    /// click inside does nothing else, and any other click closes it.
    /// Returns true when the click was used up.
    fn calendar_press(&mut self, x: u32, y: u32) -> bool {
        if self.calendar.is_none() {
            return false;
        }
        let frame = dock::calendar_frame(self.screen);
        if dock::calendar_prev(frame).contains(x, y) {
            self.step_calendar(-1);
        } else if dock::calendar_next(frame).contains(x, y) {
            self.step_calendar(1);
        } else if !frame.contains(x, y) {
            self.toggle_calendar();
        }
        true
    }

    /// Follow the pointer with the bottom-right corner of window `index`.
    /// A window never shrinks below its program's preferred size, so every
    /// layout keeps the room it was designed for, and never leaves the work
    /// area. Resizing a zoomed window makes the new size its own.
    fn resize_to(&mut self, index: usize, drag: Drag) {
        let old = self.stack[index].frame;
        let area = self.work_area();
        let (min_w, min_h) = drag.program.size();
        let right_max = area.right().max(old.x + 1);
        let bottom_max = area.bottom().max(old.y + 1);
        let right = (self.cursor.0 + drag.grab.0).clamp((old.x + min_w).min(right_max), right_max);
        let bottom = (self.cursor.1 + drag.grab.1).clamp((old.y + min_h).min(bottom_max), bottom_max);
        let frame = Rect::new(old.x, old.y, right - old.x, bottom - old.y);
        if frame != old {
            self.stack[index].frame = frame;
            self.stack[index].restore = None;
            self.damage.add(shadowed(old));
            self.damage.add(shadowed(frame));
            self.apps.resized(drag.program, self.decorator.content(frame));
        }
    }

    fn press(&mut self, x: u32, y: u32, services: &Services, fx: &mut Effects) {
        if self.calendar_press(x, y) {
            return;
        }
        if self.menu.is_some() {
            let entry = (0..dock::MENU.len()).find(|&i| dock::menu_item(self.screen, i).contains(x, y));
            match entry {
                Some(index) => self.activate(index, services, fx),
                None => self.set_menu(None, fx),
            }
            return;
        }
        if dock::bar(self.screen).contains(x, y) {
            if dock::launcher(self.screen).contains(x, y) {
                self.set_menu(Some(0), fx);
            } else if dock::clock(self.screen).contains(x, y) {
                self.toggle_calendar();
            } else if let Some(program) = self.task_at(x, y) {
                // A task button raises its window, or hides it if it is
                // already in front.
                if self.focused_win() == Some(program) {
                    self.minimize(program, fx);
                } else {
                    self.raise(program, fx);
                }
            }
            return;
        }
        let window = self
            .windows()
            .iter()
            .rev()
            .find(|window| !window.hidden && window.frame.contains(x, y))
            .copied();
        let Some(window) = window else {
            self.press_desktop(x, y, services, fx);
            return;
        };
        self.select_icon(None);
        // window.win(), not window.program: a second window of a program
        // (a second program window, a second Terminal) must raise itself,
        // not the program's first window.
        self.raise(window.win(), fx);
        match self.decorator.hit(window.frame, x, y) {
            Hit::Close => self.close(window.win(), fx),
            Hit::Zoom => self.zoom(window.win(), fx),
            Hit::Minimize => self.minimize(window.win(), fx),
            Hit::Title => {
                let now = crate::timer::now_ms().unwrap_or(0);
                let dbl = self
                    .title_click
                    .is_some_and(|(prev, at)| prev == window.win() && now.saturating_sub(at) <= 380);
                if dbl && Self::resizable(&window) {
                    self.title_click = None;
                    self.zoom(window.win(), fx);
                } else {
                    self.title_click = Some((window.win(), now));
                    self.drag = Some(Drag {
                        program: window.win(),
                        grab: (x - window.frame.x, y - window.frame.y),
                        resize: false,
                    });
                }
            }
            Hit::Resize if window.restore.is_none() && Self::resizable(&window) => {
                self.drag = Some(Drag {
                    program: window.win(),
                    grab: (window.frame.right() - x, window.frame.bottom() - y),
                    resize: true,
                });
            }
            Hit::Resize => {}
            Hit::Content => {
                let content = self.decorator.content(window.frame);
                if self.apps.select_start(window.win(), content, x, y) {
                    self.selecting = Some(window.win());
                }
                let reply = self.apps.click(window.win(), content, x, y, services);
                self.apply(window.win(), reply, services, fx);
                if window.program == Program::User {
                    self.grab = Some((window.win(), 1));
                }
            }
            Hit::Border | Hit::Outside => {}
        }
    }

    /// A click on the desktop selects an icon; a click on the selected icon
    /// opens its program.
    fn press_desktop(&mut self, x: u32, y: u32, services: &Services, fx: &mut Effects) {
        let hit = if super::prefs::get().icons { icons::hit(self.screen, x, y) } else { None };
        match hit {
            Some(index) if self.selected_icon == Some(index) => {
                self.open_window(icons::DESKTOP[index], true, services, fx);
            }
            hit => self.select_icon(hit),
        }
    }

    fn select_icon(&mut self, icon: Option<usize>) {
        if icon == self.selected_icon {
            return;
        }
        for index in [self.selected_icon, icon].into_iter().flatten() {
            self.damage.add(icons::slot(self.screen, index));
        }
        self.selected_icon = icon;
    }

    /// Open programs in Dock order, which is launcher order, not focus.
    /// Open windows in Dock order: launcher order, then each program's
    /// windows by number.
    fn tasks(&self) -> [Option<Win>; WINDOWS] {
        let mut tasks = [None; WINDOWS];
        let mut slot = 0;
        for program in Program::ALL {
            for inst in 0..super::apps::TERMINALS as u8 {
                let win = Win { program, inst };
                if slot < WINDOWS && self.index_win(win).is_some() {
                    tasks[slot] = Some(win);
                    slot += 1;
                }
            }
        }
        tasks
    }

    fn task_at(&self, x: u32, y: u32) -> Option<Win> {
        let tasks = self.tasks();
        let count = tasks.iter().flatten().count();
        tasks
            .iter()
            .flatten()
            .enumerate()
            .find(|(slot, _)| dock::task(self.screen, *slot, count).contains(x, y))
            .map(|(_, &program)| program)
    }
}

/// How far a window's shadow reaches beyond its right and bottom edges.
pub const SHADOW: u32 = 6;

/// A window's frame plus the shadow it casts.
pub fn shadowed(frame: Rect) -> Rect {
    Rect::new(frame.x, frame.y, frame.w + SHADOW, frame.h + SHADOW)
}

/// A soft drop shadow down and to the right of `frame`, stippled so it
/// darkens whatever is underneath without reading the framebuffer back:
/// dense next to the window, sparse at the edge. The focused window casts
/// a slightly deeper one.
fn shadow(painter: &mut Painter<'_>, frame: Rect, focused: bool) {
    let tone = if focused { crate::graphics::Color(6, 6, 10) } else { crate::graphics::Color(18, 18, 24) };
    let dense = |d: u32, x: u32, y: u32| match d {
        0 | 1 => (x + y) % 2 == 0,
        2 | 3 => x % 2 == 0 && y % 2 == 0,
        _ => (x + 2 * y) % 4 == 0 && y % 2 == 0,
    };
    for d in 0..SHADOW {
        let x = frame.right() + d;
        for y in frame.y + SHADOW..frame.bottom() + d {
            if dense(d, x, y) {
                painter.plot(x, y, tone);
            }
        }
        let y = frame.bottom() + d;
        for x in frame.x + SHADOW..frame.right() + d + 1 {
            if dense(d, x, y) {
                painter.plot(x, y, tone);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::accessories;
    use super::super::canvas::{Wallpaper, SCHEMES};
    use super::*;
    use crate::graphics::{Color, Font, Ink};

    const SCREEN: Rect = Rect::new(0, 0, 1024, 768);

    #[derive(Default)]
    struct Recorder {
        touched: Vec<Rect>,
    }

    impl Surface for Recorder {
        fn fill_rect(&mut self, rect: Rect, _: Color) {
            self.touched.push(rect);
        }

        fn draw_text(&mut self, rect: Rect, clip: Rect, _: &[u8], _: &Font, _: u32, _: Ink) {
            self.touched.push(rect.intersect(clip));
        }

        fn plot(&mut self, x: u32, y: u32, _: Color) {
            self.touched.push(Rect::new(x, y, 1, 1));
        }
    }

    fn moved(dx: i32, dy: i32, left: bool) -> Motion {
        Motion {
            dx,
            dy,
            buttons: Buttons {
                left,
                ..Buttons::default()
            },
            wheel: 0,
        }
    }

    /// Put the pointer at (x, y) without pressing anything.
    fn point(desk: &mut Server, services: &Services, x: u32, y: u32) {
        desk.motion(moved(-5000, -5000, false), services);
        desk.motion(moved(x as i32, y as i32, false), services);
        assert_eq!(desk.cursor(), (x, y));
    }

    fn click(desk: &mut Server, services: &Services) -> Effects {
        let effects = desk.motion(moved(0, 0, true), services);
        desk.motion(moved(0, 0, false), services);
        effects
    }

    #[test]
    fn programs_open_once_and_focus_follows_the_stack() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        let opened = desk.open(Program::Terminal, &services);
        assert_eq!(opened.notice, Some(Notice::Opened(Program::Terminal)));
        desk.open(Program::Media, &services);
        assert_eq!(desk.focused(), Some(Program::Media));
        let again = desk.open(Program::Terminal, &services);
        assert_eq!(again.notice, Some(Notice::Focused(Program::Terminal)));
        // Raising the window that already has focus reports nothing.
        assert_eq!(desk.open(Program::Terminal, &services).notice, None);
        assert_eq!(desk.windows().len(), 2);
        let next = desk.key(Key::NextWindow, &services);
        assert_eq!(next.notice, Some(Notice::Focused(Program::Media)));
        let closed = desk.key(Key::CloseWindow, &services);
        assert_eq!(closed.notice, Some(Notice::Closed(Program::Media)));
        assert_eq!(desk.focused(), Some(Program::Terminal));
        for program in Program::ALL {
            desk.open(program, &services);
        }
        // Clock, Calculator, Image Viewer, Text Editor, Files, System
        // Monitor and About are ring-3 programs: no kernel windows.
        assert_eq!(desk.windows().len(), Program::ALL.len() - 7);
        assert!(desk.index(Program::Clock).is_none());
        assert!(desk.index(Program::Calculator).is_none());
        assert!(desk.index(Program::Viewer).is_none());
        assert!(desk.index(Program::Editor).is_none());
        assert!(desk.index(Program::Files).is_none());
        assert!(desk.index(Program::Monitor).is_none());
        assert!(desk.index(Program::About).is_none());
        for window in desk.windows() {
            assert_eq!(window.frame.intersect(desk.work_area()), window.frame);
        }
    }

    #[test]
    fn keys_reach_the_focused_terminal_and_com1_reopens_it() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::Terminal, &services);
        for &byte in b"echo hi" {
            desk.key(Key::Char(byte), &services);
        }
        let submitted = desk.key(Key::Enter, &services);
        assert_eq!(submitted.terminal, Some(Change::Report));
        assert_eq!(desk.terminal().row(1).unwrap().text(), "hi");
        desk.key(Key::CloseWindow, &services);
        assert!(!desk.is_open(Program::Terminal));
        let typed = desk.serial_key(Key::Char(b'x'), &services);
        assert_eq!(typed.notice, Some(Notice::Opened(Program::Terminal)));
        assert_eq!(typed.terminal, Some(Change::Prompt));
    }

    #[test]
    fn the_launcher_opens_programs_by_keyboard_and_pointer() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::Terminal, &services);
        assert_eq!(desk.key(Key::Menu, &services).notice, Some(Notice::Menu(true)));
        assert_eq!(desk.key(Key::Down, &services).notice, None);
        // System Monitor is /bin/monitor: Enter starts it, no kernel window.
        let launched = desk.key(Key::Enter, &services);
        assert_eq!(launched.notice, Some(Notice::Menu(false)));
        assert_eq!(desk.menu(), None);
        assert_eq!(desk.windows().len(), 1);

        let launcher = dock::launcher(SCREEN);
        point(&mut desk, &services, launcher.x + 16, launcher.y + 10);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Menu(true)));
        let about = dock::menu_item(SCREEN, 5);
        point(&mut desk, &services, about.x + 28, about.y + 14);
        // About is /bin/about: the click starts it and closes the menu.
        click(&mut desk, &services);
        assert_eq!(desk.menu(), None);
        assert_eq!(desk.windows().len(), 1);
        // The same pointer path the QEMU check takes.
        assert_eq!((launcher.x + 16, launcher.y + 10), (20, 14));
        assert_eq!((about.x + 28, about.y + 14), (60, 170));
        // A program window of About's old frame size lands where About did.
        let area = desk.work_area();
        assert_eq!(Program::User.place(area, 420, 290), (302, 256));
    }

    #[test]
    fn right_clicking_the_desktop_offers_programs() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        let right = |down: bool| Motion {
            dx: 0,
            dy: 0,
            buttons: Buttons {
                right: down,
                ..Buttons::default()
            },
            wheel: 0,
        };
        point(&mut desk, &services, 600, 400);
        desk.motion(right(true), &services);
        desk.motion(right(false), &services);
        let frame = dock::context_frame(SCREEN, 600, 400);
        let about = dock::context_item(frame, 5);
        point(&mut desk, &services, about.x + 30, about.y + 10);
        click(&mut desk, &services);
        assert_eq!(desk.windows().len(), 0, "About is /bin/about");
        // A click away closes it without opening anything.
        point(&mut desk, &services, 600, 400);
        desk.motion(right(true), &services);
        desk.motion(right(false), &services);
        point(&mut desk, &services, 5, SCREEN.h - 5);
        assert_eq!(click(&mut desk, &services).notice, None);
        assert_eq!(desk.windows().len(), 0);
    }

    #[test]
    fn the_corner_grip_resizes_within_limits() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::Media, &services);
        let frame = desk.windows()[0].frame;
        point(&mut desk, &services, frame.right() - 5, frame.bottom() - 5);
        desk.motion(moved(0, 0, true), &services);
        desk.motion(moved(-60, 40, true), &services);
        desk.motion(moved(0, 0, false), &services);
        let grown = desk.windows()[0].frame;
        assert_eq!((grown.x, grown.y), (frame.x, frame.y));
        assert_eq!(grown.w, frame.w, "never narrower than the preferred size");
        assert_eq!(grown.h, (frame.h + 40).min(desk.work_area().bottom() - frame.y));
        point(&mut desk, &services, grown.right() - 5, grown.bottom() - 5);
        desk.motion(moved(0, 0, true), &services);
        desk.motion(moved(5000, 5000, true), &services);
        desk.motion(moved(0, 0, false), &services);
        let big = desk.windows()[0].frame;
        assert_eq!(big.right(), desk.work_area().right());
        assert_eq!(big.bottom(), desk.work_area().bottom());
    }

    #[test]
    fn title_buttons_zoom_minimise_and_close() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::Media, &services);
        let frame = desk.windows()[0].frame;
        point(&mut desk, &services, frame.x + 100, frame.y + 10);
        desk.motion(moved(0, 0, true), &services);
        desk.motion(moved(-4000, -4000, true), &services);
        let dragged = desk.windows()[0].frame;
        assert_eq!((dragged.x, dragged.y), (0, dock::HEIGHT));
        desk.motion(moved(0, 0, false), &services);
        desk.motion(moved(4000, 4000, false), &services);
        assert_eq!(desk.windows()[0].frame, dragged);

        point(&mut desk, &services, dragged.right() - 15, dragged.y + 14);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Zoomed(Program::Media)));
        let zoomed = desk.windows()[0].frame;
        assert_eq!(zoomed, desk.work_area());
        point(&mut desk, &services, zoomed.right() - 15, zoomed.y + 14);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Zoomed(Program::Media)));
        assert_eq!(desk.windows()[0].frame, dragged);

        point(&mut desk, &services, dragged.right() - 34, dragged.y + 14);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Hidden(Program::Media)));
        assert_eq!(desk.focused(), None);
        let task = dock::task(SCREEN, 0, 1);
        point(&mut desk, &services, task.x + 10, task.y + 10);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Focused(Program::Media)));
        assert_eq!(desk.focused(), Some(Program::Media));
        // A second click on the focused task button hides it again.
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Hidden(Program::Media)));
        assert_eq!(desk.key(Key::NextWindow, &services).notice, Some(Notice::Focused(Program::Media)));

        point(&mut desk, &services, dragged.x + 12, dragged.y + 12);
        assert_eq!(click(&mut desk, &services).notice, Some(Notice::Closed(Program::Media)));
        assert!(desk.windows().is_empty());
    }

    #[test]
    fn desktop_icons_select_then_open() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        let icon = icons::glyph(icons::slot(SCREEN, 2));
        point(&mut desk, &services, icon.x + 16, icon.y + 16);
        assert_eq!(click(&mut desk, &services).notice, None);
        assert_eq!(desk.selected_icon(), Some(2));
        // Calculator is /bin/calc: the click starts it, no kernel window.
        assert_eq!(click(&mut desk, &services).notice, None);
        assert!(desk.index(Program::Calculator).is_none());
        point(&mut desk, &services, 600, 700);
        click(&mut desk, &services);
        assert_eq!(desk.selected_icon(), None);
    }

    #[test]
    fn calculator_and_appearance_work_through_the_server() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::Appearance, &services);
        let frame = desk.windows().last().unwrap().frame;
        let content = MERIDIAN.content(frame);
        let amber = accessories::scheme_row(accessories::appearance_body(content), 1);
        point(&mut desk, &services, amber.x + 4, amber.y + 4);
        let effects = click(&mut desk, &services);
        assert_eq!(effects.terminal, Some(Change::Full));
        assert_eq!(desk.terminal().theme, SCHEMES[1]);
        let teal = accessories::wallpaper_row(accessories::appearance_body(content), 2);
        point(&mut desk, &services, teal.x + 4, teal.y + 4);
        click(&mut desk, &services);
        assert_eq!(desk.apps.wallpaper, Wallpaper::Teal);
        assert!(desk.has_damage());
    }

    #[test]
    fn painting_never_touches_pixels_outside_the_clip() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        for program in Program::ALL {
            desk.open(program, &services);
        }
        desk.tick(Some(crate::time::days_from_civil(2026, 12, 1) * 86_400 + 7 * 3600 + 9 * 60 + 30));
        desk.key(Key::Menu, &services);
        for clip in [
            Rect::new(100, 20, 300, 200),
            Rect::new(500, 383, 13, 9),
            Rect::new(850, 560, 90, 70),
            SCREEN,
        ] {
            let mut surface = Recorder::default();
            desk.paint(&mut surface, clip);
            assert!(!surface.touched.is_empty());
            let stray = surface
                .touched
                .iter()
                .find(|rect| !rect.is_empty() && rect.intersect(clip) != **rect);
            assert_eq!(stray, None, "clip {clip:?}");
        }
    }

    #[test]
    fn the_clock_shows_a_tooltip_and_opens_a_calendar() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        let unix = crate::time::days_from_civil(2026, 12, 1) * 86_400 + 9 * 3600;
        desk.tick(Some(unix));
        let tray = dock::clock(SCREEN);
        let (cx, cy) = (tray.x + tray.w / 2, tray.y + tray.h / 2);
        desk.update_dock_hover(cx, cy);
        assert!(desk.clock_hover, "resting on the clock shows its tooltip");
        {
            let mut tip_buf = [0u8; 64];
            let n = dock::clock_tip_text(&desk.clock.unwrap(), &mut tip_buf);
            let tip = dock::clock_tooltip(SCREEN, &tip_buf[..n]);
            let mut surface = Recorder::default();
            // Repainting only the tooltip's area (as the damage list does)
            // must still draw it, though the bar is outside that area.
            desk.paint(&mut surface, tip);
            let inside = surface.touched.iter().filter(|r| r.intersect(tip) == **r && !r.is_empty()).count();
            assert!(inside > 0, "the tooltip is drawn on its own");
        }
        let mut buf = [0u8; 64];
        let n = dock::clock_tip_text(&desk.clock.unwrap(), &mut buf);
        assert_eq!(&buf[..n], b"Tuesday, 1 December 2026  UTC+3");
        // A click opens December 2026; the arrows and keys change month.
        let mut fx = Effects::default();
        desk.press(cx, cy, &services, &mut fx);
        assert_eq!(desk.calendar, Some((2026, 12)));
        assert!(!desk.clock_hover, "the tooltip gives way to the calendar");
        let frame = dock::calendar_frame(SCREEN);
        let next = dock::calendar_next(frame);
        desk.press(next.x + 4, next.y + 4, &services, &mut fx);
        assert_eq!(desk.calendar, Some((2027, 1)));
        desk.key(Key::Left, &services);
        desk.key(Key::Left, &services);
        assert_eq!(desk.calendar, Some((2026, 11)));
        // A click inside keeps it; Escape or a click outside closes it.
        desk.press(frame.x + 20, frame.bottom() - 6, &services, &mut fx);
        assert!(desk.calendar.is_some());
        desk.key(Key::Escape, &services);
        assert_eq!(desk.calendar, None);
        desk.press(cx, cy, &services, &mut fx);
        desk.press(10, SCREEN.h - 10, &services, &mut fx);
        assert_eq!(desk.calendar, None);
    }

    #[test]
    fn a_skipped_clock_reading_keeps_the_last_time() {
        let mut desk = Server::new(SCREEN, true);
        desk.tick(None);
        assert!(!desk.has_damage());
        assert_eq!(desk.clock, None);
        // 2026-12-01 08:58 UTC is 11:58 in the default zone (UTC+3).
        let unix = crate::time::days_from_civil(2026, 12, 1) * 86_400 + 8 * 3600 + 58 * 60;
        desk.tick(Some(unix));
        assert!(desk.has_damage());
        desk.tick(None);
        let shown = desk.clock.unwrap();
        assert_eq!((shown.hour, shown.minute, shown.offset), (11, 58, 180));
    }

    #[test]
    fn damage_merges_overlaps_and_stays_bounded() {
        let mut damage = Damage::new();
        damage.add(Rect::new(0, 0, 10, 10));
        damage.add(Rect::new(5, 5, 10, 10));
        damage.add(Rect::new(3, 3, 0, 40));
        assert_eq!(damage.rects(), &[Rect::new(0, 0, 15, 15)]);
        for n in 0..12 {
            damage.add(Rect::new(100 + n * 20, 100, 10, 10));
        }
        assert!(damage.rects().len() <= DAMAGE);
        let cover = damage
            .rects()
            .iter()
            .fold(Rect::new(0, 0, 0, 0), |all, r| all.union(*r));
        assert_eq!(cover, Rect::new(0, 0, 330, 110));
    }

    #[test]
    fn resting_on_a_dock_task_shows_its_full_title() {
        let screen = Rect::new(0, 0, 1024, 768);
        let services = Services::default();
        let mut desk = Server::new(screen, true);
        desk.open(Program::Media, &services);
        desk.open(Program::Terminal, &services);
        let tile = dock::task(screen, 1, 2);
        let (cx, cy) = desk.cursor;
        desk.motion(Motion { dx: (tile.x + 10) as i32 - cx as i32, dy: (tile.y + 5) as i32 - cy as i32, buttons: Default::default(), wheel: 0 }, &services);
        assert_eq!(desk.dock_hover, Some(1));
        let tip = dock::tooltip(screen, 1, 2, Program::Media.title().as_bytes());
        assert!(tip.y >= dock::bar(screen).bottom(), "below a top Dock");
        assert!(desk.damage.rects().iter().any(|r| r.intersect(tip) == tip), "the tooltip area is repainted");
        desk.motion(Motion { dx: 0, dy: 300, buttons: Default::default(), wheel: 0 }, &services);
        assert_eq!(desk.dock_hover, None);
    }
}
