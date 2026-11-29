//! The appserver: the single owner of the screen, the window stack, focus,
//! the pointer and the damage list. Programs never draw on their own; the
//! server repaints damaged rectangles back to front.
use core::fmt;

use super::apps::{Apps, Program, Reply};
use super::canvas::{self, Painter, Style, Surface};
use super::decorator::{Decorator, Hit, CLASSIC};
use super::dock::{self, DockView, Item};
use crate::console::{Change, Console, Services};
use crate::graphics::Rect;
use crate::input::{Buttons, Key, Motion};
use crate::rtc::Time;

const WINDOWS: usize = Program::ALL.len();
const DAMAGE: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub program: Program,
    /// The outer frame, decorations included, in screen pixels.
    pub frame: Rect,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    program: Program,
    /// Pointer offset from the frame's top-left corner when the drag began.
    grab: (u32, u32),
}

/// A window-system event worth reporting outside the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Notice {
    Opened(Program),
    Closed(Program),
    Focused(Program),
    Menu(bool),
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opened(program) => write!(f, "open {}", program.name()),
            Self::Closed(program) => write!(f, "close {}", program.name()),
            Self::Focused(program) => write!(f, "focus {}", program.name()),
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
    /// Bottom to top; the last window has focus.
    stack: [Window; WINDOWS],
    depth: usize,
    launches: u32,
    cursor: (u32, u32),
    pointer_enabled: bool,
    buttons: Buttons,
    drag: Option<Drag>,
    /// The open launcher menu and its selected entry.
    menu: Option<usize>,
    clock: Option<Time>,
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
                frame: Rect::new(0, 0, 0, 0),
            }; WINDOWS],
            depth: 0,
            launches: 0,
            cursor: (screen.w / 2, screen.h / 2),
            pointer_enabled,
            buttons: Buttons::default(),
            drag: None,
            menu: None,
            clock: None,
            damage: Damage::new(),
            decorator: &CLASSIC,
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
        self.windows().last().map(|window| window.program)
    }

    pub fn is_open(&self, program: Program) -> bool {
        self.index(program).is_some()
    }

    pub fn menu(&self) -> Option<usize> {
        self.menu
    }

    pub fn cursor(&self) -> (u32, u32) {
        self.cursor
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
                if self.depth > 1 {
                    let bottom = self.stack[0].program;
                    self.raise(bottom, &mut fx);
                }
            }
            (Key::CloseWindow, None) => {
                if let Some(top) = self.focused() {
                    self.close(top, &mut fx);
                }
            }
            (key, None) => {
                if let Some(top) = self.focused() {
                    self.deliver(top, key, services, &mut fx);
                }
            }
        }
        fx
    }

    /// COM1 always drives the Terminal, opening it if it was closed, so the
    /// serial recovery path keeps working whatever has focus.
    pub fn serial_key(&mut self, key: Key, services: &Services) -> Effects {
        let mut fx = Effects::default();
        if !self.is_open(Program::Terminal) {
            self.open_into(Program::Terminal, services, &mut fx);
        }
        self.deliver(Program::Terminal, key, services, &mut fx);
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
        self.buttons = motion.buttons;
        match self.drag {
            Some(drag) if motion.buttons.left => self.drag_to(drag),
            Some(_) => self.drag = None,
            None if pressed => self.press(x, y, services, &mut fx),
            None => {}
        }
        fx
    }

    /// A clock reading. `None` means the RTC was mid-update, so the Dock
    /// keeps showing the last time it read.
    pub fn tick(&mut self, time: Option<Time>) {
        if time.is_some() && time != self.clock {
            self.clock = time;
            self.damage.add(dock::clock(self.screen));
        }
    }

    /// Repaint and clear every damaged rectangle.
    pub fn repaint(&mut self, surface: &mut dyn Surface) {
        let damage = self.damage.take();
        for &clip in damage.rects() {
            self.paint(surface, clip);
        }
    }

    /// Paint the scene inside `clip`, back to front: backdrop, windows from
    /// the bottom of the stack, the Dock and its menu, then the pointer.
    pub fn paint(&self, surface: &mut dyn Surface, clip: Rect) {
        let clip = clip.intersect(self.screen);
        if clip.is_empty() {
            return;
        }
        let mut painter = Painter::new(surface, clip);
        let style = Style::new(self.apps.terminal.theme);
        canvas::backdrop(&mut painter, self.screen);
        for (index, window) in self.windows().iter().enumerate() {
            if !painter.visible(window.frame) {
                continue;
            }
            let focused = index + 1 == self.depth;
            self.decorator.draw(
                &mut painter,
                window.frame,
                window.program.title(),
                focused,
                &style,
            );
            let content = self.decorator.content(window.frame);
            let mut inside = painter.clipped(content);
            if !inside.clip.is_empty() {
                self.apps.draw(window.program, &mut inside, content, &style);
            }
        }
        let view = DockView {
            menu: self.menu,
            tasks: self.tasks(),
            focused: self.focused(),
            clock: self.clock,
        };
        dock::draw(&mut painter, self.screen, &style, &view);
        if self.pointer_enabled {
            canvas::cursor(&mut painter, self.cursor);
        }
    }

    fn index(&self, program: Program) -> Option<usize> {
        self.windows()
            .iter()
            .position(|window| window.program == program)
    }

    /// The screen below the Dock, where windows live.
    fn work_area(&self) -> Rect {
        Rect::new(
            0,
            dock::HEIGHT,
            self.screen.w,
            self.screen.h.saturating_sub(dock::HEIGHT),
        )
    }

    fn damage_content(&mut self, program: Program) {
        if let Some(index) = self.index(program) {
            let content = self.decorator.content(self.stack[index].frame);
            self.damage.add(content);
        }
    }

    fn damage_dock(&mut self) {
        self.damage.add(dock::bar(self.screen));
    }

    fn open_into(&mut self, program: Program, services: &Services, fx: &mut Effects) {
        if self.is_open(program) {
            self.raise(program, fx);
            return;
        }
        if self.depth == WINDOWS {
            return;
        }
        let area = self.work_area();
        let (w, h) = program.size();
        let (w, h) = (w.min(area.w), h.min(area.h));
        let step = self.launches % 5;
        self.launches += 1;
        let x = (area.x + 32 + step * 36).min(area.right() - w);
        let y = (area.y + 20 + step * 30).min(area.bottom() - h);
        let frame = Rect::new(x, y, w, h);
        // The previous top window loses its focused title colour.
        if let Some(previous) = self.windows().last().map(|window| window.frame) {
            self.damage.add(previous);
        }
        self.stack[self.depth] = Window { program, frame };
        self.depth += 1;
        self.apps.opened(program, services);
        self.damage.add(frame);
        self.damage_dock();
        fx.notice = Some(Notice::Opened(program));
    }

    /// Bring `program` to the top. Only a real change of focus is reported.
    fn raise(&mut self, program: Program, fx: &mut Effects) {
        let Some(index) = self.index(program) else {
            return;
        };
        let top = self.depth - 1;
        if index != top {
            let window = self.stack[index];
            let previous = self.stack[top].frame;
            self.stack.copy_within(index + 1..self.depth, index);
            self.stack[top] = window;
            self.damage.add(window.frame);
            self.damage.add(previous);
            self.damage_dock();
            fx.notice = Some(Notice::Focused(program));
        }
    }

    fn close(&mut self, program: Program, fx: &mut Effects) {
        let Some(index) = self.index(program) else {
            return;
        };
        let frame = self.stack[index].frame;
        self.stack.copy_within(index + 1..self.depth, index);
        self.depth -= 1;
        if self.drag.is_some_and(|drag| drag.program == program) {
            self.drag = None;
        }
        self.damage.add(frame);
        // The new top window gains the focused title colour.
        if let Some(top) = self.windows().last().map(|window| window.frame) {
            self.damage.add(top);
        }
        self.damage_dock();
        fx.notice = Some(Notice::Closed(program));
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
            Item::Launch(program) => self.open_into(program, services, fx),
            Item::Reboot => fx.reboot = true,
            Item::Halt => fx.halt = true,
        }
    }

    fn deliver(&mut self, program: Program, key: Key, services: &Services, fx: &mut Effects) {
        let reply = self.apps.key(program, key, services);
        self.apply(program, reply, fx);
    }

    fn apply(&mut self, program: Program, reply: Reply, fx: &mut Effects) {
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
                fx.terminal = Some(change);
            }
        }
    }

    fn drag_to(&mut self, drag: Drag) {
        let Some(index) = self.index(drag.program) else {
            self.drag = None;
            return;
        };
        let old = self.stack[index].frame;
        let area = self.work_area();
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
            self.damage.add(old);
            self.damage.add(frame);
        }
    }

    fn press(&mut self, x: u32, y: u32, services: &Services, fx: &mut Effects) {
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
            } else if let Some(program) = self.task_at(x, y) {
                self.raise(program, fx);
            }
            return;
        }
        let Some(window) = self
            .windows()
            .iter()
            .rev()
            .find(|window| window.frame.contains(x, y))
            .copied()
        else {
            return;
        };
        self.raise(window.program, fx);
        match self.decorator.hit(window.frame, x, y) {
            Hit::Close => self.close(window.program, fx),
            Hit::Title => {
                self.drag = Some(Drag {
                    program: window.program,
                    grab: (x - window.frame.x, y - window.frame.y),
                });
            }
            Hit::Content => {
                let content = self.decorator.content(window.frame);
                let reply = self.apps.click(window.program, content, x, y, services);
                self.apply(window.program, reply, fx);
            }
            Hit::Border | Hit::Outside => {}
        }
    }

    /// Open programs in Dock order, which is launcher order, not focus.
    fn tasks(&self) -> [Option<Program>; WINDOWS] {
        let mut tasks = [None; WINDOWS];
        for (slot, program) in Program::ALL
            .into_iter()
            .filter(|&program| self.is_open(program))
            .enumerate()
        {
            tasks[slot] = Some(program);
        }
        tasks
    }

    fn task_at(&self, x: u32, y: u32) -> Option<Program> {
        self.tasks()
            .into_iter()
            .enumerate()
            .find_map(|(slot, program)| {
                program.filter(|_| dock::task(self.screen, slot).contains(x, y))
            })
    }
}

#[cfg(test)]
mod tests {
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
        }
    }

    #[test]
    fn programs_open_once_and_focus_follows_the_stack() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        let opened = desk.open(Program::Terminal, &services);
        assert_eq!(opened.notice, Some(Notice::Opened(Program::Terminal)));
        desk.open(Program::Monitor, &services);
        assert_eq!(desk.focused(), Some(Program::Monitor));
        let again = desk.open(Program::Terminal, &services);
        assert_eq!(again.notice, Some(Notice::Focused(Program::Terminal)));
        // Raising the window that already has focus reports nothing.
        assert_eq!(desk.open(Program::Terminal, &services).notice, None);
        assert_eq!(desk.windows().len(), 2);
        let next = desk.key(Key::NextWindow, &services);
        assert_eq!(next.notice, Some(Notice::Focused(Program::Monitor)));
        let closed = desk.key(Key::CloseWindow, &services);
        assert_eq!(closed.notice, Some(Notice::Closed(Program::Monitor)));
        assert_eq!(desk.focused(), Some(Program::Terminal));
        for program in Program::ALL {
            desk.open(program, &services);
        }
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
        let launched = desk.key(Key::Enter, &services);
        assert_eq!(launched.notice, Some(Notice::Opened(Program::Monitor)));
        assert_eq!(desk.menu(), None);

        desk.motion(moved(-5000, -5000, false), &services);
        assert_eq!(desk.cursor(), (0, 0));
        desk.motion(moved(20, 12, false), &services);
        let opened = desk.motion(moved(0, 0, true), &services);
        assert_eq!(opened.notice, Some(Notice::Menu(true)));
        desk.motion(moved(0, 0, false), &services);
        desk.motion(moved(40, 82, false), &services);
        let about = desk.motion(moved(0, 0, true), &services);
        assert_eq!(about.notice, Some(Notice::Opened(Program::About)));
        assert_eq!(desk.focused(), Some(Program::About));
    }

    #[test]
    fn title_drags_stay_in_the_work_area_and_close_boxes_close() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        desk.open(Program::About, &services);
        let frame = desk.windows()[0].frame;
        desk.motion(moved(-5000, -5000, false), &services);
        desk.motion(
            moved(frame.x as i32 + 100, frame.y as i32 + 8, false),
            &services,
        );
        desk.motion(moved(0, 0, true), &services);
        desk.motion(moved(-4000, -4000, true), &services);
        let dragged = desk.windows()[0].frame;
        assert_eq!((dragged.x, dragged.y), (0, dock::HEIGHT));
        desk.motion(moved(0, 0, false), &services);
        desk.motion(moved(4000, 4000, false), &services);
        assert_eq!(desk.windows()[0].frame, dragged);

        desk.motion(moved(-5000, -5000, false), &services);
        desk.motion(
            moved(dragged.x as i32 + 12, dragged.y as i32 + 12, false),
            &services,
        );
        let closed = desk.motion(moved(0, 0, true), &services);
        assert_eq!(closed.notice, Some(Notice::Closed(Program::About)));
        assert!(desk.windows().is_empty());
    }

    #[test]
    fn a_skipped_clock_reading_keeps_the_last_time() {
        let mut desk = Server::new(SCREEN, true);
        desk.tick(None);
        assert!(!desk.has_damage());
        assert_eq!(desk.clock, None);
    }

    #[test]
    fn painting_never_touches_pixels_outside_the_clip() {
        let services = Services::default();
        let mut desk = Server::new(SCREEN, true);
        for program in Program::ALL {
            desk.open(program, &services);
        }
        desk.key(Key::Menu, &services);
        for clip in [
            Rect::new(100, 20, 300, 200),
            Rect::new(500, 383, 13, 9),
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
}
