//! The Text Editor: one file at a time from the FAT32 disk, with line
//! numbers, a highlighted current line, and Save (button or F2).

use super::apps::Reply;
use super::chooser::{Chooser, Mode, Outcome};
use super::canvas::{Painter, Style, FACE};
use super::theme::{FACE_BOTTOM, FACE_TOP, INK, SOFT_LINE};
use crate::graphics::{mix, Color, Rect, BODY, SMALL};
use crate::input::Key;
use crate::storage;

pub const TEXT: usize = 128 * 1024;
const BAR: u32 = 34;
const STATUS: u32 = 20;
const GUTTER: u32 = 5 * 9 + 10;

type Buffer = [u8; TEXT];

#[cfg(target_os = "none")]
fn buffer() -> Option<&'static mut Buffer> {
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicBool, Ordering};
    struct Cell(UnsafeCell<Buffer>);
    // SAFETY: handed out once, guarded by TAKEN.
    unsafe impl Sync for Cell {}
    static BUF: Cell = Cell(UnsafeCell::new([0; TEXT]));
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if TAKEN.swap(true, Ordering::AcqRel) {
        // Further Editor windows get their text from the RAM arena.
        return crate::arena::ram().slice::<u8>(TEXT)?.try_into().ok();
    }
    Some(unsafe { &mut *BUF.0.get() })
}

#[cfg(not(target_os = "none"))]
fn buffer() -> Option<&'static mut Buffer> {
    Some(std::boxed::Box::leak(std::vec![0u8; TEXT].into_boxed_slice().try_into().ok()?))
}

pub struct Editor {
    text: Option<&'static mut Buffer>,
    len: usize,
    cursor: usize,
    top: usize,
    pub path: [u8; 256],
    pub path_len: usize,
    dirty: bool,
    message: [u8; 96],
    message_len: usize,
    rows: usize,
    /// The Open / Save As panel.
    chooser: Chooser,
}

pub fn save_button(c: Rect) -> Rect {
    Rect::new(c.x + 6, c.y + 5, 56, 24)
}
pub fn save_as_button(c: Rect) -> Rect {
    Rect::new(c.x + 68, c.y + 5, 72, 24)
}
pub fn open_button(c: Rect) -> Rect {
    Rect::new(c.x + 146, c.y + 5, 56, 24)
}

fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

impl Editor {
    /// Start over as a new, empty document, keeping the text memory.
    pub fn reset(&mut self) {
        let text = self.text.take();
        *self = Self::new();
        self.text = text;
    }

    pub fn new() -> Self {
        Self {
            text: None,
            len: 0,
            cursor: 0,
            top: 0,
            path: [0; 256],
            path_len: 0,
            dirty: false,
            message: [0; 96],
            message_len: 0,
            rows: 20,
            chooser: Chooser::new(&[]),
        }
    }

    fn say(&mut self, text: &[u8]) {
        self.message_len = copy(&mut self.message, text);
    }

    fn text(&self) -> &[u8] {
        self.text.as_deref().map_or(&[][..], |t| &t[..self.len])
    }

    pub fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    /// Open `path` from the disk (a missing file starts empty).
    pub fn load(&mut self, path: &[u8]) {
        if self.text.is_none() {
            self.text = buffer();
        }
        self.path_len = copy(&mut self.path, path);
        self.cursor = 0;
        self.top = 0;
        self.dirty = false;
        let Some(text) = self.text.as_deref_mut() else {
            self.say(b"No memory for the editor.");
            return;
        };
        let result = storage::with_fs(|fs| {
            let e = fs.open(path)?;
            fs.read(&e, 0, &mut text[..]).map(|n| (n, e.size as usize))
        });
        match result {
            Some(Ok((n, size))) => {
                self.len = n;
                if size > n {
                    self.say(b"The file is too big; only the start is shown.");
                } else {
                    self.say(b"Opened.");
                }
            }
            Some(Err(storage::Error::NotFound)) => {
                self.len = 0;
                self.say(b"New file.");
            }
            Some(Err(e)) => {
                self.len = 0;
                self.say(e.message().as_bytes());
            }
            None => {
                self.len = 0;
                self.say(b"No disk is attached.");
            }
        }
    }

    pub fn opened(&mut self) {
        if self.text.is_none() {
            self.load(b"/Documents/Untitled.txt");
        }
    }

    pub fn save(&mut self) {
        let mut path = [0u8; 256];
        let n = copy(&mut path, self.path());
        let path = &path[..n];
        let dir = storage::parent(path);
        let name = &path[path.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1)..];
        let text = self.text.as_deref().map_or(&[][..], |t| &t[..self.len]);
        let result = storage::with_fs(|fs| {
            let folder = fs.open(dir)?;
            fs.write_file(folder.cluster, name, text)
        });
        match result {
            Some(Ok(_)) => {
                self.dirty = false;
                self.say(b"Saved.");
            }
            Some(Err(e)) => self.say(e.message().as_bytes()),
            None => self.say(b"No disk is attached."),
        }
    }

    fn line_start(&self, at: usize) -> usize {
        self.text()[..at].iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text()[at..].iter().position(|&b| b == b'\n').map_or(self.len, |p| at + p)
    }

    fn line_of(&self, at: usize) -> usize {
        self.text()[..at].iter().filter(|&&b| b == b'\n').count()
    }

    fn insert(&mut self, bytes: &[u8]) {
        let Some(text) = self.text.as_deref_mut() else { return };
        if self.len + bytes.len() > TEXT {
            self.say(b"The file is full.");
            return;
        }
        text.copy_within(self.cursor..self.len, self.cursor + bytes.len());
        text[self.cursor..self.cursor + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        self.cursor += bytes.len();
        self.dirty = true;
    }

    fn delete(&mut self, at: usize) {
        let Some(text) = self.text.as_deref_mut() else { return };
        if at >= self.len {
            return;
        }
        text.copy_within(at + 1..self.len, at);
        self.len -= 1;
        self.dirty = true;
    }

    fn vertical(&mut self, lines: isize) {
        let column = self.cursor - self.line_start(self.cursor);
        let mut at = self.line_start(self.cursor);
        for _ in 0..lines.unsigned_abs() {
            if lines > 0 {
                let end = self.line_end(at);
                if end >= self.len {
                    break;
                }
                at = end + 1;
            } else {
                if at == 0 {
                    break;
                }
                at = self.line_start(at - 1);
            }
        }
        self.cursor = (at + column).min(self.line_end(at));
    }

    /// Show the Open or Save As panel on the current file's folder.
    fn choose(&mut self, mode: Mode) {
        let mut path = [0u8; 256];
        let n = copy(&mut path, self.path());
        let path = &path[..n];
        let dir = if n == 0 { &b"/Documents"[..] } else { storage::parent(path) };
        let name = &path[path.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1)..];
        self.chooser.start(mode, dir, if mode == Mode::Save { name } else { b"" });
        if mode == Mode::Open && self.dirty {
            self.chooser.say(b"Unsaved changes will be lost.");
        }
    }

    /// Act on what the chooser reported.
    fn chooser_done(&mut self, outcome: Outcome) -> Reply {
        if outcome == Outcome::Chosen {
            let mut path = [0u8; 256];
            let n = copy(&mut path, self.chooser.chosen());
            match self.chooser.mode {
                Mode::Open => self.load(&path[..n]),
                Mode::Save => {
                    self.path_len = copy(&mut self.path, &path[..n]);
                    self.save();
                }
            }
        }
        Reply::Redraw
    }

    pub fn key(&mut self, key: Key) -> Reply {
        if self.chooser.active {
            let outcome = self.chooser.key(key);
            return self.chooser_done(outcome);
        }
        match key {
            Key::Open => self.choose(Mode::Open),
            Key::Save => self.choose(Mode::Save),
            Key::Char(c) if (32..=126).contains(&c) => self.insert(&[c]),
            Key::Enter => self.insert(b"\n"),
            Key::Tab => self.insert(b"    "),
            Key::Backspace | Key::Erase => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.delete(self.cursor);
                }
            }
            Key::Delete => self.delete(self.cursor),
            Key::Left => self.cursor = self.cursor.saturating_sub(1),
            Key::Right => self.cursor = (self.cursor + 1).min(self.len),
            Key::Up => self.vertical(-1),
            Key::Down => self.vertical(1),
            Key::PageUp => self.vertical(-(self.rows as isize - 1)),
            Key::PageDown => self.vertical(self.rows as isize - 1),
            Key::Home => self.cursor = self.line_start(self.cursor),
            Key::End => self.cursor = self.line_end(self.cursor),
            Key::Function(2) => self.save(),
            // No selection yet: copy and cut work on the cursor's line.
            Key::Copy | Key::Cut => {
                let (start, end) = (self.line_start(self.cursor), self.line_end(self.cursor));
                let end = if end < self.len { end + 1 } else { end };
                crate::clipboard::set(&self.text()[start..end]);
                if key == Key::Cut {
                    for _ in start..end {
                        self.delete(start);
                    }
                    self.cursor = start.min(self.len);
                }
            }
            Key::Paste => {
                let mut clip = [0u8; crate::clipboard::CAPACITY];
                let n = crate::clipboard::get(&mut clip);
                for &byte in &clip[..n] {
                    match byte {
                        b'\n' => self.insert(b"\n"),
                        b'\t' => self.insert(b"    "),
                        b' '..=b'~' => self.insert(&[byte]),
                        _ => {}
                    }
                }
            }
            _ => return Reply::Ignored,
        }
        let line = self.line_of(self.cursor);
        if line < self.top {
            self.top = line;
        } else if line >= self.top + self.rows {
            self.top = line + 1 - self.rows;
        }
        Reply::Redraw
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Reply {
        if self.chooser.active {
            let outcome = self.chooser.click(c, x, y);
            return self.chooser_done(outcome);
        }
        if save_button(c).contains(x, y) {
            self.save();
            return Reply::Redraw;
        }
        if save_as_button(c).contains(x, y) {
            self.choose(Mode::Save);
            return Reply::Redraw;
        }
        if open_button(c).contains(x, y) {
            self.choose(Mode::Open);
            return Reply::Redraw;
        }
        let body = Rect::new(c.x, c.y + BAR, c.w, c.h.saturating_sub(BAR + STATUS));
        if !body.contains(x, y) {
            return Reply::Ignored;
        }
        // Put the caret where the click landed.
        let row = ((y - body.y - 4) / BODY.h) as usize + self.top;
        let col = (x.saturating_sub(body.x + GUTTER + 6) / BODY.w) as usize;
        let mut at = 0;
        for _ in 0..row {
            let end = self.line_end(at);
            if end >= self.len {
                break;
            }
            at = end + 1;
        }
        self.cursor = (at + col).min(self.line_end(at));
        Reply::Redraw
    }

    pub fn resized(&mut self, c: Rect) {
        self.chooser.resized(c);
        self.rows = (c.h.saturating_sub(BAR + STATUS + 8) / BODY.h).max(1) as usize;
    }

    pub fn draw(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        self.draw_body(painter, c, style);
        if self.chooser.active {
            self.chooser.draw(painter, c, style);
        }
    }

    fn draw_body(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        let bar = Rect::new(c.x, c.y, c.w, BAR);
        painter.gradient(bar, FACE_TOP, FACE_BOTTOM);
        painter.fill(Rect::new(bar.x, bar.bottom() - 1, bar.w, 1), SOFT_LINE);
        painter.button(save_button(c), b"Save", FACE, INK, false);
        painter.button(save_as_button(c), b"Save As", FACE, INK, false);
        painter.button(open_button(c), b"Open", FACE, INK, false);
        let mut title = [0u8; 200];
        let mut n = copy(&mut title, self.path());
        if self.dirty {
            n += copy(&mut title[n..], b"  (modified)");
        }
        painter.text(Rect::new(c.x + 212, c.y + 9, c.w.saturating_sub(220), SMALL.h), &title[..n], &SMALL, 1, INK, mix(FACE_TOP, FACE_BOTTOM, 128));

        let body = Rect::new(c.x, c.y + BAR, c.w, c.h.saturating_sub(BAR + STATUS));
        let paper = Color(255, 255, 255);
        let gutter_back = Color(244, 242, 236);
        painter.fill(body, paper);
        painter.fill(Rect::new(body.x, body.y, GUTTER, body.h), gutter_back);
        painter.fill(Rect::new(body.x + GUTTER, body.y, 1, body.h), SOFT_LINE);
        let text = self.text();
        let current = self.line_of(self.cursor);
        let mut at = 0;
        let mut line = 0;
        let mut inside = painter.clipped(body);
        while line < self.top + self.rows + 1 {
            let end = text[at..].iter().position(|&b| b == b'\n').map_or(text.len(), |p| at + p);
            if line >= self.top {
                let y = body.y + 4 + (line - self.top) as u32 * BODY.h;
                let tx = body.x + GUTTER + 6;
                let back = if line == current { mix(paper, style.select, 28) } else { paper };
                if line == current {
                    inside.fill(Rect::new(body.x + GUTTER + 1, y, body.w.saturating_sub(GUTTER + 1), BODY.h), back);
                }
                let mut num = [b' '; 5];
                let mut digits = [0u8; 8];
                let k = crate::web::format_number(line as i64 + 1, &mut digits);
                num[5 - k.min(5)..].copy_from_slice(&digits[..k.min(5)]);
                inside.text_fixed(Rect::new(body.x + 4, y + 1, 5 * SMALL.w, SMALL.h), &num, &SMALL, 1, mix(INK, gutter_back, 150), gutter_back);
                let shown = &text[at..end];
                inside.text(Rect::new(tx, y, body.right().saturating_sub(tx), BODY.h), shown, &BODY, 1, INK, back);
                if line == current {
                    let col = (self.cursor - at) as u32;
                    inside.fill(Rect::new(tx + col * BODY.w, y + 1, 2, BODY.h - 2), style.select);
                }
            }
            if end >= text.len() {
                break;
            }
            at = end + 1;
            line += 1;
        }

        let s = Rect::new(c.x, c.bottom().saturating_sub(STATUS), c.w, STATUS);
        painter.fill(s, FACE_BOTTOM);
        painter.fill(Rect::new(s.x, s.y, s.w, 1), SOFT_LINE);
        let mut info = [0u8; 160];
        let mut n = 0;
        let col = self.cursor - self.line_start(self.cursor);
        for part in [&b"Line "[..], b"", b"  Col ", b"", b"  |  "] {
            n += copy(&mut info[n..], part);
            if part.is_empty() {
                let v = if n < 8 { current + 1 } else { col + 1 };
                n += crate::web::format_number(v as i64, &mut info[n..]);
            }
        }
        n += copy(&mut info[n..], &self.message[..self.message_len]);
        n += copy(&mut info[n..], b"  |  F2 saves");
        painter.text(Rect::new(s.x + 8, s.y + 2, s.w.saturating_sub(16), SMALL.h), &info[..n], &SMALL, 1, INK, FACE_BOTTOM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_moving_and_saving() {
        let mut e = Editor::new();
        e.load(b"/Documents/Test note.txt");
        for &c in b"hello" {
            e.key(Key::Char(c));
        }
        e.key(Key::Enter);
        for &c in b"world" {
            e.key(Key::Char(c));
        }
        e.key(Key::Up);
        e.key(Key::End);
        e.key(Key::Char(b'!'));
        e.key(Key::Backspace);
        e.key(Key::Char(b'?'));
        assert_eq!(e.text(), b"hello?\nworld");
        e.key(Key::Function(2));
        let mut e2 = Editor::new();
        e2.load(b"/Documents/Test note.txt");
        assert_eq!(e2.text(), b"hello?\nworld");
    }

    #[test]
    fn copy_cut_and_paste_work_on_whole_lines() {
        let mut e = Editor::new();
        e.load(b"/Documents/Clipboard test.txt");
        for &c in b"one\ntwo\nthree" {
            e.key(if c == b'\n' { Key::Enter } else { Key::Char(c) });
        }
        e.key(Key::Up); // on "two"
        e.key(Key::Copy);
        let mut clip = [0u8; 16];
        let n = crate::clipboard::get(&mut clip);
        assert_eq!(&clip[..n], b"two\n");
        e.key(Key::Cut);
        assert_eq!(e.text(), b"one\nthree");
        e.key(Key::Home);
        e.key(Key::Paste);
        e.key(Key::Paste);
        assert_eq!(e.text(), b"one\ntwo\ntwo\nthree");
        crate::clipboard::set(b"a\tb\x07");
        e.key(Key::Paste);
        assert!(e.text().starts_with(b"one\ntwo\ntwo\na    b"), "tabs become spaces, bells are dropped");
    }

    #[test]
    fn save_as_and_open_go_through_the_chooser() {
        let mut e = Editor::new();
        e.opened();
        for &ch in b"buy milk" {
            e.key(Key::Char(ch));
        }
        e.key(Key::Save);
        assert!(e.chooser.active);
        assert_eq!(e.chooser.dir(), b"/Documents");
        assert_eq!(e.chooser.typed(), b"Untitled.txt");
        // Keys go to the panel, not the text.
        e.key(Key::Erase);
        for &ch in b"plan.txt" {
            e.key(Key::Char(ch));
        }
        e.key(Key::Enter);
        assert!(!e.chooser.active);
        assert_eq!(e.path(), b"/Documents/plan.txt");
        assert_eq!(e.text(), b"buy milk");
        let saved = storage::with_fs(|fs| fs.open(b"/Documents/plan.txt").map(|f| f.size)).unwrap();
        assert_eq!(saved, Ok(8));
        // Open a different file, then plan.txt again.
        e.load(b"/Documents/other.txt");
        e.key(Key::Open);
        assert!(e.chooser.active);
        while e.chooser.selected() != Some(&b"plan.txt"[..]) {
            assert_eq!(e.chooser.key(Key::Char(b'p')), Outcome::Redraw, "plan.txt is listed");
        }
        e.key(Key::Enter);
        assert_eq!(e.path(), b"/Documents/plan.txt");
        assert_eq!(e.text(), b"buy milk");
        // Escape closes the panel and changes nothing.
        e.key(Key::Open);
        e.key(Key::Escape);
        assert!(!e.chooser.active);
        assert_eq!(e.path(), b"/Documents/plan.txt");
    }

}
