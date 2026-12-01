//! The shared Open / Save As chooser, drawn as a panel over the app that
//! asked for it (the Text Editor and the Image Viewer). It lists one
//! folder: ".." first, then folders, then files, each group sorted by
//! name without regard to case. Open mode can hide files whose extension
//! the app cannot read; Save mode adds a name field.
//!
//! Keys: Up/Down/Home/End/PageUp/PageDown move, Enter opens a folder or
//! chooses, Escape cancels. In Open mode a letter jumps to the next name
//! starting with it and Backspace goes up a folder; in Save mode letters
//! and Backspace edit the name. A click selects; a click on the selected
//! row acts like Enter.
use super::canvas::{Painter, Style, FACE};
use super::theme::{FACE_BOTTOM, FACE_TOP, INK, LINE, SOFT_LINE};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::input::Key;
use crate::storage::{self, NAME_MAX};

pub const MAX: usize = 64;
const ROW: u32 = 20;
const TITLE: u32 = 26;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Open,
    Save,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// The key or click meant nothing here.
    Nothing,
    Redraw,
    Cancel,
    /// A path was chosen; read it with `chosen()`.
    Chosen,
}

pub struct Chooser {
    pub active: bool,
    pub mode: Mode,
    dir: [u8; 256],
    dir_len: usize,
    names: [[u8; NAME_MAX]; MAX],
    name_len: [u8; MAX],
    is_dir: [bool; MAX],
    count: usize,
    /// Files skipped because the folder held more than MAX entries.
    more: bool,
    selected: Option<usize>,
    top: usize,
    name: [u8; NAME_MAX],
    typed: usize,
    /// Extensions Open mode shows (empty: every file).
    filter: &'static [&'static [u8]],
    note: [u8; 96],
    note_len: usize,
    chosen: [u8; 256],
    chosen_len: usize,
    /// Rows the list showed last time it was drawn or laid out.
    rows: usize,
}

fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

fn extension(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => b"",
    }
}

fn less(a: &[u8], b: &[u8]) -> bool {
    let key = |s: &[u8]| -> ([u8; NAME_MAX], usize) {
        let mut k = [0u8; NAME_MAX];
        let n = copy(&mut k, s);
        k[..n].make_ascii_lowercase();
        (k, n)
    };
    let (ka, na) = key(a);
    let (kb, nb) = key(b);
    ka[..na] < kb[..nb]
}

impl Chooser {
    pub const fn new(filter: &'static [&'static [u8]]) -> Self {
        Self {
            active: false,
            mode: Mode::Open,
            dir: [0; 256],
            dir_len: 0,
            names: [[0; NAME_MAX]; MAX],
            name_len: [0; MAX],
            is_dir: [false; MAX],
            count: 0,
            more: false,
            selected: None,
            top: 0,
            name: [0; NAME_MAX],
            typed: 0,
            filter,
            note: [0; 96],
            note_len: 0,
            chosen: [0; 256],
            chosen_len: 0,
            rows: 10,
        }
    }

    /// Show the chooser on folder `dir`, with `name` in the Save field (and
    /// selected, if it is there).
    pub fn start(&mut self, mode: Mode, dir: &[u8], name: &[u8]) {
        self.active = true;
        self.mode = mode;
        self.typed = copy(&mut self.name, name);
        self.note_len = 0;
        self.enter(dir);
        if let Some(i) = (0..self.count).find(|&i| !self.is_dir[i] && self.entry(i) == name) {
            self.select(i, false);
        }
    }

    pub fn dir(&self) -> &[u8] {
        &self.dir[..self.dir_len]
    }

    pub fn entry(&self, i: usize) -> &[u8] {
        &self.names[i][..self.name_len[i] as usize]
    }

    pub fn entries(&self) -> impl Iterator<Item = &[u8]> {
        (0..self.count).map(|i| self.entry(i))
    }

    pub fn selected(&self) -> Option<&[u8]> {
        self.selected.map(|i| self.entry(i))
    }

    pub fn typed(&self) -> &[u8] {
        &self.name[..self.typed]
    }

    pub fn note(&self) -> &[u8] {
        &self.note[..self.note_len]
    }

    pub fn chosen(&self) -> &[u8] {
        &self.chosen[..self.chosen_len]
    }

    pub fn say(&mut self, text: &[u8]) {
        self.note_len = copy(&mut self.note, text);
    }

    /// `dir` joined with `name`.
    fn join(&self, name: &[u8], out: &mut [u8; 256]) -> usize {
        let dir = self.dir();
        let mut n = copy(out, dir);
        if !dir.ends_with(b"/") {
            n += copy(&mut out[n..], b"/");
        }
        n + copy(&mut out[n..], name)
    }

    /// List folder `dir`.
    fn enter(&mut self, dir: &[u8]) {
        let mut path = [0u8; 256];
        let n = copy(&mut path, if dir.is_empty() { b"/" } else { dir });
        let listed = storage::with_fs(|fs| {
            let folder = fs.open(&path[..n])?;
            if !folder.dir {
                return Err(storage::Error::NotFound);
            }
            let mut buf = [fs.root_entry(); MAX];
            let count = fs.list(folder.cluster, &mut buf)?;
            Ok((buf, count))
        });
        let (buf, found) = match listed {
            Some(Ok(listing)) => listing,
            Some(Err(e)) => {
                self.say(e.message().as_bytes());
                return;
            }
            None => {
                self.say(b"No disk is attached.");
                return;
            }
        };
        self.dir_len = n;
        self.dir[..n].copy_from_slice(&path[..n]);
        self.count = 0;
        self.more = found >= MAX;
        self.selected = None;
        self.top = 0;
        if &path[..n] != b"/" {
            self.push(b"..", true);
        }
        let first = self.count;
        for e in &buf[..found] {
            let name = e.name();
            if name == b"." || name == b".." {
                continue;
            }
            let shown = e.dir
                || self.mode == Mode::Save
                || self.filter.is_empty()
                || self.filter.iter().any(|x| extension(name).eq_ignore_ascii_case(x));
            if shown {
                self.push(name, e.dir);
            }
        }
        // Insertion sort: folders first, then by name.
        for i in first + 1..self.count {
            let mut j = i;
            while j > first {
                let (a, b) = (j - 1, j);
                let swap = (!self.is_dir[a] && self.is_dir[b])
                    || (self.is_dir[a] == self.is_dir[b] && less(self.entry(b), self.entry(a)));
                if !swap {
                    break;
                }
                self.names.swap(a, b);
                self.name_len.swap(a, b);
                self.is_dir.swap(a, b);
                j -= 1;
            }
        }
        if self.count > 0 {
            self.selected = Some(if first < self.count { first } else { 0 });
        }
    }

    fn push(&mut self, name: &[u8], dir: bool) {
        if self.count < MAX {
            let n = copy(&mut self.names[self.count], name);
            self.name_len[self.count] = n as u8;
            self.is_dir[self.count] = dir;
            self.count += 1;
        }
    }

    fn up(&mut self) {
        let mut parent = [0u8; 256];
        let n = copy(&mut parent, storage::parent(self.dir()));
        let mut came_from = [0u8; NAME_MAX];
        let dir = self.dir();
        let m = copy(&mut came_from, &dir[dir.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1)..]);
        self.enter(&parent[..n]);
        if let Some(i) = (0..self.count).find(|&i| self.is_dir[i] && self.entry(i) == &came_from[..m]) {
            self.select(i, false);
        }
    }

    fn select(&mut self, i: usize, fill_name: bool) {
        if i >= self.count {
            return;
        }
        self.selected = Some(i);
        if fill_name && self.mode == Mode::Save && !self.is_dir[i] {
            let mut name = [0u8; NAME_MAX];
            let n = copy(&mut name, self.entry(i));
            self.typed = copy(&mut self.name, &name[..n]);
        }
        if i < self.top {
            self.top = i;
        } else if i >= self.top + self.rows {
            self.top = i + 1 - self.rows;
        }
    }

    fn step(&mut self, by: isize) {
        if self.count == 0 {
            return;
        }
        let at = self.selected.map_or(0, |s| s as isize + by);
        self.select(at.clamp(0, self.count as isize - 1) as usize, true);
    }

    /// Enter on the selection (or the typed name in Save mode).
    fn accept(&mut self) -> Outcome {
        if let Some(i) = self.selected.filter(|&i| self.is_dir[i]) {
            // In Save mode a typed name wins over a highlighted folder.
            if !(self.mode == Mode::Save && self.typed > 0 && self.typed() != self.entry(i)) {
                if self.entry(i) == b".." {
                    self.up();
                } else {
                    let mut path = [0u8; 256];
                    let mut name = [0u8; NAME_MAX];
                    let m = copy(&mut name, self.entry(i));
                    let n = self.join(&name[..m], &mut path);
                    self.enter(&path[..n]);
                }
                return Outcome::Redraw;
            }
        }
        let mut name = [0u8; NAME_MAX];
        let m = match self.mode {
            Mode::Open => match self.selected {
                Some(i) => copy(&mut name, self.entry(i)),
                None => return Outcome::Nothing,
            },
            Mode::Save => copy(&mut name, self.typed()),
        };
        if m == 0 {
            self.say(b"Type a name for the file first.");
            return Outcome::Redraw;
        }
        let mut path = [0u8; 256];
        let n = self.join(&name[..m], &mut path);
        self.chosen_len = copy(&mut self.chosen, &path[..n]);
        self.active = false;
        Outcome::Chosen
    }

    pub fn key(&mut self, key: Key) -> Outcome {
        let page = self.rows.max(2) as isize - 1;
        match key {
            Key::Escape => {
                self.active = false;
                return Outcome::Cancel;
            }
            Key::Enter => return self.accept(),
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-page),
            Key::PageDown => self.step(page),
            Key::Home => self.step(-(MAX as isize)),
            Key::End => self.step(MAX as isize),
            Key::Backspace | Key::Erase if self.mode == Mode::Save && self.typed > 0 => {
                self.typed = if key == Key::Erase { 0 } else { self.typed - 1 };
            }
            Key::Backspace if self.dir() != b"/" => self.up(),
            Key::Char(c) if self.mode == Mode::Save => {
                if (32..=126).contains(&c) && !b"/\\:*?\"<>|".contains(&c) && self.typed < self.name.len() {
                    self.name[self.typed] = c;
                    self.typed += 1;
                    self.note_len = 0;
                } else {
                    return Outcome::Nothing;
                }
            }
            Key::Paste if self.mode == Mode::Save => {
                let mut clip = [0u8; 128];
                let n = crate::clipboard::get(&mut clip);
                for &c in clip[..n].iter().take_while(|&&c| c != b'\n') {
                    if (32..=126).contains(&c) && !b"/\\:*?\"<>|".contains(&c) && self.typed < self.name.len() {
                        self.name[self.typed] = c;
                        self.typed += 1;
                    }
                }
            }
            Key::Char(c) if c.is_ascii_graphic() => {
                // Type-to-find: the next entry after the selection starting with c.
                let start = self.selected.map_or(0, |s| s + 1);
                let hit = (0..self.count)
                    .map(|k| (start + k) % self.count.max(1))
                    .find(|&i| self.entry(i).first().is_some_and(|f| f.eq_ignore_ascii_case(&c)));
                match hit {
                    Some(i) => self.select(i, true),
                    None => return Outcome::Nothing,
                }
            }
            _ => return Outcome::Nothing,
        }
        Outcome::Redraw
    }

    /// The panel, centred in the app's content area `c`.
    pub fn panel(c: Rect) -> Rect {
        let w = c.w.saturating_sub(24).min(460).max(200);
        let h = c.h.saturating_sub(24).min(360).max(160);
        Rect::new(c.x + c.w.saturating_sub(w) / 2, c.y + c.h.saturating_sub(h) / 2, w, h)
    }

    fn list(&self, p: Rect) -> Rect {
        let bottom = if self.mode == Mode::Save { 76 } else { 46 };
        Rect::new(p.x + 10, p.y + TITLE + 26, p.w.saturating_sub(20), p.h.saturating_sub(TITLE + 26 + bottom))
    }

    fn up_button(p: Rect) -> Rect {
        Rect::new(p.right().saturating_sub(10 + 44), p.y + TITLE + 2, 44, 20)
    }

    fn ok_button(p: Rect) -> Rect {
        Rect::new(p.right().saturating_sub(10 + 80), p.bottom().saturating_sub(34), 80, 24)
    }

    fn cancel_button(p: Rect) -> Rect {
        Rect::new(p.right().saturating_sub(10 + 80 + 8 + 80), p.bottom().saturating_sub(34), 80, 24)
    }

    fn name_field(p: Rect) -> Rect {
        Rect::new(p.x + 60, p.bottom().saturating_sub(68), p.w.saturating_sub(70), 24)
    }

    /// Keep the scroll position sensible for content area `c`.
    pub fn resized(&mut self, c: Rect) {
        let list = self.list(Self::panel(c));
        self.rows = ((list.h / ROW) as usize).max(1);
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Outcome {
        let p = Self::panel(c);
        self.resized(c);
        if Self::ok_button(p).contains(x, y) {
            // The button means "this entry" even when it is a folder.
            return self.accept();
        }
        if Self::cancel_button(p).contains(x, y) {
            self.active = false;
            return Outcome::Cancel;
        }
        if Self::up_button(p).contains(x, y) {
            if self.dir() != b"/" {
                self.up();
            }
            return Outcome::Redraw;
        }
        let list = self.list(p);
        if list.contains(x, y) {
            let i = self.top + ((y - list.y) / ROW) as usize;
            if i >= self.count {
                return Outcome::Nothing;
            }
            if self.selected == Some(i) {
                return self.accept();
            }
            self.select(i, true);
            return Outcome::Redraw;
        }
        // Clicks elsewhere on the panel are absorbed; outside it, nothing.
        if p.contains(x, y) { Outcome::Nothing } else { Outcome::Nothing }
    }

    pub fn draw(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        let p = Self::panel(c);
        // A soft shadow, the face, and a title strip.
        painter.fill(Rect::new(p.x + 4, p.y + 4, p.w, p.h), mix(Color(0, 0, 0), FACE_BOTTOM, 160));
        painter.fill(p, FACE_TOP);
        painter.outline(p, LINE);
        let title = Rect::new(p.x + 1, p.y + 1, p.w.saturating_sub(2), TITLE);
        painter.gradient(title, style.select, mix(style.select, Color(0, 0, 0), 40));
        let heading: &[u8] = if self.mode == Mode::Open { b"Open" } else { b"Save As" };
        painter.text(Rect::new(title.x + 10, title.y + 6, title.w.saturating_sub(20), SMALL.h), heading, &SMALL, 1, style.select_ink, style.select);

        // The folder, and Up.
        let back = FACE_TOP;
        let mut where_ = [0u8; 120];
        let mut n = copy(&mut where_, b"Folder: ");
        n += copy(&mut where_[n..], self.dir());
        painter.text(Rect::new(p.x + 10, p.y + TITLE + 6, p.w.saturating_sub(80), SMALL.h), &where_[..n], &SMALL, 1, INK, back);
        let can_up = self.dir() != b"/";
        painter.button(Self::up_button(p), b"Up", FACE, if can_up { INK } else { SOFT_LINE }, false);

        // The list.
        let list = self.list(p);
        let paper = Color(255, 255, 255);
        painter.fill(list, paper);
        painter.outline(list, SOFT_LINE);
        let rows = ((list.h / ROW) as usize).max(1);
        let mut inside = painter.clipped(list);
        for (row, i) in (self.top..self.count).take(rows).enumerate() {
            let y = list.y + row as u32 * ROW;
            let on = self.selected == Some(i);
            let (ink, face) = if on { (style.select_ink, style.select) } else { (INK, paper) };
            if on {
                inside.fill(Rect::new(list.x + 1, y, list.w.saturating_sub(2), ROW), face);
            }
            // A small folder or page mark.
            let mark = Rect::new(list.x + 8, y + 5, 12, 10);
            if self.is_dir[i] {
                inside.fill(mark, Color(232, 188, 92));
                inside.fill(Rect::new(mark.x, mark.y - 2, 5, 2), Color(232, 188, 92));
            } else {
                inside.fill(Rect::new(mark.x + 2, mark.y - 2, 9, 13), Color(250, 250, 250));
                inside.outline(Rect::new(mark.x + 2, mark.y - 2, 9, 13), Color(150, 150, 150));
            }
            let mut label = [0u8; NAME_MAX + 1];
            let mut m = copy(&mut label, self.entry(i));
            if self.is_dir[i] && self.entry(i) != b".." {
                m += copy(&mut label[m..], b"/");
            }
            inside.text(Rect::new(list.x + 28, y + 3, list.w.saturating_sub(36), SMALL.h), &label[..m], &SMALL, 1, ink, face);
        }
        if self.count == 0 {
            inside.text(Rect::new(list.x + 10, list.y + 6, list.w.saturating_sub(20), SMALL.h), b"(empty)", &SMALL, 1, SOFT_LINE, paper);
        }

        // The name field (Save), the note, and the buttons.
        if self.mode == Mode::Save {
            let field = Self::name_field(p);
            painter.text(Rect::new(p.x + 10, field.y + 6, 48, SMALL.h), b"Name:", &SMALL, 1, INK, back);
            painter.fill(field, paper);
            painter.outline(field, LINE);
            let mut shown = [0u8; NAME_MAX + 1];
            let mut m = copy(&mut shown, self.typed());
            m += copy(&mut shown[m..], b"|");
            painter.text(Rect::new(field.x + 6, field.y + 6, field.w.saturating_sub(12), SMALL.h), &shown[..m], &SMALL, 1, INK, paper);
        }
        let note: &[u8] = if self.note_len > 0 {
            self.note()
        } else if self.more {
            b"Only the first 64 entries are listed."
        } else {
            b""
        };
        let ok = Self::ok_button(p);
        painter.text(Rect::new(p.x + 10, ok.y + 6, Self::cancel_button(p).x.saturating_sub(p.x + 16), SMALL.h), note, &SMALL, 1, INK, back);
        painter.button(Self::cancel_button(p), b"Cancel", FACE, INK, false);
        painter.button(ok, if self.mode == Mode::Open { b"Open" } else { b"Save" }, FACE, INK, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURES: &[&[u8]] = &[b"png", b"ppm", b"jpg", b"jpeg"];

    fn names(c: &Chooser) -> std::vec::Vec<std::string::String> {
        c.entries().map(|e| std::string::String::from_utf8_lossy(e).into_owned()).collect()
    }

    #[test]
    fn open_lists_folders_first_filters_and_walks_the_tree() {
        storage::with_fs(|fs| {
            let pictures = fs.open(b"/Pictures").unwrap();
            fs.write_file(pictures.cluster, b"notes.txt", b"not a picture").unwrap();
            let _ = fs.mkdir(pictures.cluster, b"Holiday");
        });
        let mut c = Chooser::new(PICTURES);
        c.start(Mode::Open, b"/Pictures", b"");
        assert!(c.active);
        let listed = names(&c);
        assert_eq!(listed[..2], ["..", "Holiday"], "{listed:?}");
        assert!(listed.contains(&"High Tatras (JPEG).jpg".into()) && listed.contains(&"High Tatras.png".into()));
        assert!(!listed.contains(&"notes.txt".into()), "filtered out");
        // The first real entry starts selected; type-to-find jumps.
        assert_eq!(c.selected(), Some(&b"Holiday"[..]));
        assert_eq!(c.key(Key::Char(b'o')), Outcome::Redraw);
        assert_eq!(c.selected(), Some(&b"Orion Nebula.png"[..]));
        assert_eq!(c.key(Key::Char(b'z')), Outcome::Nothing);
        // Enter on a file chooses it.
        assert_eq!(c.key(Key::Enter), Outcome::Chosen);
        assert_eq!(c.chosen(), b"/Pictures/Orion Nebula.png");
        assert!(!c.active);
        // Backspace goes up and keeps the folder we came from selected.
        c.start(Mode::Open, b"/Pictures", b"");
        c.key(Key::Backspace);
        assert_eq!(c.dir(), b"/");
        assert_eq!(c.selected(), Some(&b"Pictures"[..]));
        assert!(!names(&c).contains(&"..".into()), "no .. at the root");
        // Enter on a folder opens it.
        assert_eq!(c.key(Key::Enter), Outcome::Redraw);
        assert_eq!(c.dir(), b"/Pictures");
        assert_eq!(c.key(Key::Escape), Outcome::Cancel);
        assert!(!c.active);
    }

    #[test]
    fn save_takes_a_typed_name_and_refuses_an_empty_one() {
        let mut c = Chooser::new(&[]);
        c.start(Mode::Save, b"/Documents", b"Untitled.txt");
        assert_eq!(c.typed(), b"Untitled.txt");
        for _ in 0..12 {
            c.key(Key::Backspace);
        }
        assert_eq!(c.typed(), b"");
        assert_eq!(c.key(Key::Enter), Outcome::Redraw);
        assert!(c.note().starts_with(b"Type a name"));
        for &ch in b"plan/:.txt" {
            c.key(Key::Char(ch));
        }
        assert_eq!(c.typed(), b"plan.txt", "slashes and colons are refused");
        assert_eq!(c.key(Key::Enter), Outcome::Chosen);
        assert_eq!(c.chosen(), b"/Documents/plan.txt");
    }

    #[test]
    fn clicks_select_then_choose() {
        let mut c = Chooser::new(PICTURES);
        let area = Rect::new(0, 0, 640, 480);
        c.start(Mode::Open, b"/Pictures", b"");
        c.resized(area);
        let p = Chooser::panel(area);
        let list = c.list(p);
        let row_of = |c: &Chooser, name: &[u8]| c.entries().position(|e| e == name).unwrap() as u32;
        let r = row_of(&c, b"High Tatras.png");
        let (x, y) = (list.x + 40, list.y + r * ROW + ROW / 2);
        assert_eq!(c.click(area, x, y), Outcome::Redraw);
        assert_eq!(c.selected(), Some(&b"High Tatras.png"[..]));
        assert_eq!(c.click(area, x, y), Outcome::Chosen, "a second click opens");
        assert_eq!(c.chosen(), b"/Pictures/High Tatras.png");
        c.start(Mode::Open, b"/Pictures", b"");
        let cancel = Chooser::cancel_button(p);
        assert_eq!(c.click(area, cancel.x + 4, cancel.y + 4), Outcome::Cancel);
    }
}
