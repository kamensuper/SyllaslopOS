//! Files: the file manager. Places down the left, the current folder as a
//! list with icons, sizes and kinds, a toolbar for Up, New Folder, New
//! File and Delete, and a status line with the free space. Click selects,
//! clicking the selection (or Enter) opens it: folders open in place, text
//! in the Editor, web pages in Wander.

use super::apps::Program;
use super::canvas::{Painter, Style, FACE};
use super::icons::{self, Icon};
use super::theme::{self, FACE_BOTTOM, FACE_TOP, INK, LINE, MENU_FACE, SHEEN, SOFT_LINE, WELL};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::input::Key;
use crate::storage::{self, Entry};

const BAR: u32 = 34;
const PATH: u32 = 26;
const SIDE: u32 = 150;
const ROW: u32 = 22;
const HEAD: u32 = 20;
const STATUS: u32 = 20;
const MAX: usize = 160;

const PLACES: [(&[u8], &[u8]); 5] = [
    (b"Disk", b"/"),
    (b"Documents", b"/Documents"),
    (b"Music", b"/Music"),
    (b"Sites", b"/Sites"),
    (b"Downloads", b"/Downloads"),
];

/// What opening an item asks the desktop to do.
pub enum Open {
    Nothing,
    Program(Program, [u8; 256], usize),
}

pub struct Files {
    path: [u8; 256],
    path_len: usize,
    entries: [Option<Entry>; MAX],
    count: usize,
    selected: Option<usize>,
    top: usize,
    rows: usize,
    message: [u8; 96],
    message_len: usize,
    free: u64,
    total: u64,
}

pub fn button(c: Rect, i: usize) -> Rect {
    let widths = [44, 92, 78, 62];
    let x = c.x + 6 + widths[..i].iter().sum::<u32>() + 4 * i as u32;
    Rect::new(x, c.y + 5, widths[i], 24)
}
fn side(c: Rect) -> Rect {
    Rect::new(c.x, c.y + BAR + PATH, SIDE, c.h.saturating_sub(BAR + PATH + STATUS))
}
fn place(c: Rect, i: usize) -> Rect {
    let s = side(c);
    Rect::new(s.x + 6, s.y + 26 + i as u32 * 24, SIDE - 12, 22)
}
fn list(c: Rect) -> Rect {
    Rect::new(c.x + SIDE, c.y + BAR + PATH + HEAD, c.w.saturating_sub(SIDE), c.h.saturating_sub(BAR + PATH + HEAD + STATUS))
}
fn row(c: Rect, i: usize) -> Rect {
    let l = list(c);
    Rect::new(l.x, l.y + 2 + i as u32 * ROW, l.w, ROW)
}

fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

pub fn icon_for(e: &Entry) -> Icon {
    if e.dir {
        return Icon::Folder;
    }
    let ext = e.extension();
    let is = |x: &[u8]| ext.eq_ignore_ascii_case(x);
    if is(b"wav") {
        Icon::AudioFile
    } else if is(b"html") || is(b"htm") {
        Icon::HtmlFile
    } else if is(b"png") || is(b"ppm") || is(b"jpg") || is(b"jpeg") {
        Icon::ImageFile
    } else {
        Icon::TextFile
    }
}

fn kind(e: &Entry) -> &'static [u8] {
    if e.dir {
        return b"Folder";
    }
    let ext = e.extension();
    let is = |x: &[u8]| ext.eq_ignore_ascii_case(x);
    if is(b"wav") {
        b"WAV audio"
    } else if is(b"html") || is(b"htm") {
        b"Web page"
    } else if is(b"txt") {
        b"Text"
    } else if is(b"md") {
        b"Markdown"
    } else {
        b"File"
    }
}

/// `n` bytes as "512 B", "12 KB" or "3.4 MB".
fn size_text(n: u64, out: &mut [u8]) -> usize {
    let mut k = 0;
    let (whole, tenth, unit): (u64, Option<u64>, &[u8]) = if n < 1024 {
        (n, None, b" B")
    } else if n < 1024 * 1024 {
        (n.div_ceil(1024), None, b" KB")
    } else {
        let tenths = n * 10 / (1024 * 1024);
        (tenths / 10, Some(tenths % 10), b" MB")
    };
    k += crate::web::format_number(whole as i64, &mut out[k..]);
    if let Some(t) = tenth {
        k += copy(&mut out[k..], b".");
        k += crate::web::format_number(t as i64, &mut out[k..]);
    }
    k + copy(&mut out[k..], unit)
}

impl Files {
    pub fn new() -> Self {
        let mut path = [0; 256];
        path[0] = b'/';
        Self {
            path,
            path_len: 1,
            entries: [None; MAX],
            count: 0,
            selected: None,
            top: 0,
            rows: 12,
            message: [0; 96],
            message_len: 0,
            free: 0,
            total: 0,
        }
    }

    fn say(&mut self, text: &[u8]) {
        self.message_len = copy(&mut self.message, text);
    }

    pub fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    pub fn names(&self) -> impl Iterator<Item = &[u8]> {
        self.entries[..self.count].iter().flatten().map(|e| e.name())
    }

    /// Read the current folder again.
    pub fn refresh(&mut self) {
        let mut path = [0u8; 256];
        let n = copy(&mut path, self.path());
        let mut found = [None; MAX];
        let result = storage::with_fs(|fs| {
            let dir = fs.open(&path[..n])?;
            let mut buf = [fs.root_entry(); MAX];
            let count = fs.list(dir.cluster, &mut buf)?;
            Ok::<_, storage::Error>((count, buf, fs.free_bytes(), fs.total_bytes()))
        });
        match result {
            Some(Ok((count, buf, free, total))) => {
                for (slot, e) in found.iter_mut().zip(&buf[..count]) {
                    *slot = Some(*e);
                }
                self.entries = found;
                self.count = count;
                self.free = free;
                self.total = total;
                if self.selected.is_some_and(|s| s >= count) {
                    self.selected = None;
                }
            }
            Some(Err(e)) => {
                self.count = 0;
                self.say(e.message().as_bytes());
            }
            None => {
                self.count = 0;
                self.say(b"No disk is attached. Start QEMU with the data disk (make run).");
            }
        }
    }

    pub fn go(&mut self, path: &[u8]) {
        self.path_len = copy(&mut self.path, if path.is_empty() { b"/" } else { path });
        self.selected = None;
        self.top = 0;
        self.message_len = 0;
        self.refresh();
    }

    fn up(&mut self) {
        let mut p = [0u8; 256];
        let n = copy(&mut p, storage::parent(self.path()));
        self.go(&p[..n]);
    }

    fn open_selected(&mut self) -> Open {
        let Some(e) = self.selected.and_then(|i| self.entries[i]) else {
            return Open::Nothing;
        };
        let mut full = [0u8; 256];
        let n = storage::join(self.path(), e.name(), &mut full);
        if e.dir {
            self.go(&full[..n]);
            return Open::Nothing;
        }
        let program = match icon_for(&e) {
            Icon::HtmlFile => Program::Browser,
            Icon::AudioFile => Program::Media,
            Icon::ImageFile => Program::Viewer,
            _ => Program::Editor,
        };
        Open::Program(program, full, n)
    }

    fn create(&mut self, folder: bool) -> Open {
        let mut path = [0u8; 256];
        let n = copy(&mut path, self.path());
        let base: &[u8] = if folder { b"New folder" } else { b"Untitled" };
        let ext: &[u8] = if folder { b"" } else { b".txt" };
        let result = storage::with_fs(|fs| {
            let dir = fs.open(&path[..n])?;
            for i in 1..100 {
                let mut name = [0u8; 40];
                let mut k = copy(&mut name, base);
                if i > 1 {
                    k += copy(&mut name[k..], b" ");
                    k += crate::web::format_number(i, &mut name[k..]);
                }
                k += copy(&mut name[k..], ext);
                if fs.find(dir.cluster, &name[..k]).is_ok() {
                    continue;
                }
                let e = if folder { fs.mkdir(dir.cluster, &name[..k])? } else { fs.write_file(dir.cluster, &name[..k], b"")? };
                return Ok(e);
            }
            Err(storage::Error::Exists)
        });
        match result {
            Some(Ok(e)) => {
                self.refresh();
                self.selected = (0..self.count).find(|&i| self.entries[i].is_some_and(|x| x.name() == e.name()));
                if !folder {
                    return self.open_selected();
                }
            }
            Some(Err(e)) => self.say(e.message().as_bytes()),
            None => self.say(b"No disk is attached."),
        }
        Open::Nothing
    }

    fn delete(&mut self) {
        let Some(e) = self.selected.and_then(|i| self.entries[i]) else {
            self.say(b"Select something to delete first.");
            return;
        };
        match storage::with_fs(|fs| fs.remove(&e)) {
            Some(Ok(())) => {
                self.say(b"Deleted.");
                self.refresh();
            }
            Some(Err(err)) => self.say(err.message().as_bytes()),
            None => self.say(b"No disk is attached."),
        }
    }

    pub fn resized(&mut self, c: Rect) {
        self.rows = (list(c).h.saturating_sub(4) / ROW).max(1) as usize;
    }

    pub fn key(&mut self, key: Key) -> Option<Open> {
        let last = self.count.checked_sub(1)?;
        match key {
            Key::Down => self.selected = Some(self.selected.map_or(0, |s| (s + 1).min(last))),
            Key::Up => self.selected = Some(self.selected.map_or(0, |s| s.saturating_sub(1))),
            Key::Home => self.selected = Some(0),
            Key::End => self.selected = Some(last),
            Key::Enter => return Some(self.open_selected()),
            Key::Backspace => self.up(),
            Key::Delete => self.delete(),
            _ => return None,
        }
        if let Some(s) = self.selected {
            if s < self.top {
                self.top = s;
            } else if s >= self.top + self.rows {
                self.top = s + 1 - self.rows;
            }
        }
        Some(Open::Nothing)
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Option<Open> {
        if button(c, 0).contains(x, y) {
            self.up();
        } else if button(c, 1).contains(x, y) {
            return Some(self.create(true));
        } else if button(c, 2).contains(x, y) {
            return Some(self.create(false));
        } else if button(c, 3).contains(x, y) {
            self.delete();
        } else if let Some(i) = (0..PLACES.len()).find(|&i| place(c, i).contains(x, y)) {
            self.go(PLACES[i].1);
        } else if list(c).contains(x, y) {
            let i = self.top + ((y - list(c).y).saturating_sub(2) / ROW) as usize;
            if i >= self.count {
                self.selected = None;
            } else if self.selected == Some(i) {
                return Some(self.open_selected());
            } else {
                self.selected = Some(i);
            }
        } else {
            return None;
        }
        Some(Open::Nothing)
    }

    pub fn draw(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        let bar = Rect::new(c.x, c.y, c.w, BAR);
        painter.gradient(bar, FACE_TOP, FACE_BOTTOM);
        for (i, label) in [&b"Up"[..], b"New Folder", b"New File", b"Delete"].iter().enumerate() {
            painter.button(button(c, i), label, FACE, INK, false);
        }
        // The path, as a breadcrumb well.
        let pr = Rect::new(c.x, c.y + BAR, c.w, PATH);
        painter.fill(pr, FACE_BOTTOM);
        let well = Rect::new(pr.x + 6, pr.y + 2, pr.w.saturating_sub(12), PATH - 5);
        theme::rounded(painter, well, SOFT_LINE, WELL, mix(WELL, SHEEN, 90));
        let back = theme::rounded_back(well, WELL, mix(WELL, SHEEN, 90));
        icons::draw(painter, Icon::Folder, well.x + 4, well.y + 2, 16, &back);
        let mut crumb = [0u8; 300];
        let mut n = copy(&mut crumb, b"Disk ");
        for part in self.path().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            n += copy(&mut crumb[n..], b"> ");
            n += copy(&mut crumb[n..], part);
            n += copy(&mut crumb[n..], b" ");
        }
        painter.label(Rect::new(well.x + 26, well.y + 3, well.w.saturating_sub(30), SMALL.h), &crumb[..n], &SMALL, INK, None, false, &back);

        // Places.
        let s = side(c);
        painter.gradient(s, mix(MENU_FACE, style.title_top, 18), mix(FACE_BOTTOM, style.title_bottom, 22));
        painter.fill(Rect::new(s.right() - 1, s.y, 1, s.h), SOFT_LINE);
        let plain = |_: u32| mix(MENU_FACE, style.title_top, 18);
        painter.label(Rect::new(s.x + 10, s.y + 6, SIDE - 20, SMALL.h), b"PLACES", &SMALL, mix(INK, MENU_FACE, 110), None, true, &plain);
        for (i, (label, path)) in PLACES.iter().enumerate() {
            let r = place(c, i);
            let here = self.path().eq_ignore_ascii_case(path);
            let (top, bottom) = (mix(style.select, SHEEN, 40), style.select);
            let lit = theme::rounded_back(r, top, bottom);
            let bg = s;
            let shade = move |y: u32| super::canvas::shade(bg, mix(MENU_FACE, Color(0, 0, 0), 0), FACE_BOTTOM, y);
            let _ = shade;
            if here {
                theme::rounded(painter, r, mix(style.select, LINE, 70), top, bottom);
            }
            let back_here: &dyn Fn(u32) -> Color = &lit;
            let side_back = |y: u32| super::canvas::shade(s, mix(MENU_FACE, style.title_top, 18), mix(FACE_BOTTOM, style.title_bottom, 22), y);
            let back: &dyn Fn(u32) -> Color = if here { back_here } else { &side_back };
            let icon = if i == 0 { Icon::Computer } else { Icon::Folder };
            icons::draw(painter, icon, r.x + 4, r.y + 3, 16, back);
            painter.label(Rect::new(r.x + 26, r.y + 3, r.w - 30, SMALL.h), label, &SMALL, if here { style.select_ink } else { INK }, None, false, back);
        }

        // Column headings and rows.
        let l = list(c);
        let head = Rect::new(l.x, l.y - HEAD, l.w, HEAD);
        painter.gradient(head, FACE_TOP, FACE_BOTTOM);
        painter.fill(Rect::new(head.x, head.bottom() - 1, head.w, 1), SOFT_LINE);
        let size_x = l.right().saturating_sub(190);
        let kind_x = l.right().saturating_sub(110);
        let hb = mix(FACE_TOP, FACE_BOTTOM, 128);
        painter.text(Rect::new(l.x + 30, head.y + 2, 120, SMALL.h), b"Name", &SMALL, 1, INK, hb);
        painter.text(Rect::new(size_x, head.y + 2, 70, SMALL.h), b"Size", &SMALL, 1, INK, hb);
        painter.text(Rect::new(kind_x, head.y + 2, 100, SMALL.h), b"Kind", &SMALL, 1, INK, hb);
        painter.fill(l, Color(255, 255, 255));
        let mut inside = painter.clipped(l);
        for (k, i) in (self.top..self.count).enumerate().take(self.rows + 1) {
            let Some(e) = self.entries[i] else { continue };
            let r = row(c, k);
            let chosen = self.selected == Some(i);
            let stripe = if k % 2 == 1 { Color(248, 247, 243) } else { Color(255, 255, 255) };
            let (top, bottom) = (mix(style.select, SHEEN, 40), style.select);
            if chosen {
                theme::rounded(&mut inside, Rect::new(r.x + 2, r.y, r.w.saturating_sub(4), r.h), mix(style.select, LINE, 70), top, bottom);
            } else {
                inside.fill(r, stripe);
            }
            let lit = theme::rounded_back(r, top, bottom);
            let plain = move |_: u32| stripe;
            let back: &dyn Fn(u32) -> Color = if chosen { &lit } else { &plain };
            let ink = if chosen { style.select_ink } else { INK };
            icons::draw(&mut inside, icon_for(&e), r.x + 8, r.y + 3, 16, back);
            inside.label(Rect::new(r.x + 30, r.y + 3, size_x.saturating_sub(r.x + 40), SMALL.h), e.name(), &SMALL, ink, None, false, back);
            let mut sz = [0u8; 24];
            let sn = if e.dir { 0 } else { size_text(e.size as u64, &mut sz) };
            inside.label(Rect::new(size_x, r.y + 3, 76, SMALL.h), &sz[..sn], &SMALL, ink, None, false, back);
            inside.label(Rect::new(kind_x, r.y + 3, 104, SMALL.h), kind(&e), &SMALL, ink, None, false, back);
        }

        let st = Rect::new(c.x, c.bottom().saturating_sub(STATUS), c.w, STATUS);
        painter.fill(st, FACE_BOTTOM);
        painter.fill(Rect::new(st.x, st.y, st.w, 1), SOFT_LINE);
        let mut info = [0u8; 200];
        let mut n = crate::web::format_number(self.count as i64, &mut info);
        n += copy(&mut info[n..], if self.count == 1 { b" item, " } else { b" items, " });
        n += size_text(self.free, &mut info[n..]);
        n += copy(&mut info[n..], b" free of ");
        n += size_text(self.total, &mut info[n..]);
        if self.message_len > 0 {
            n += copy(&mut info[n..], b"  |  ");
            n += copy(&mut info[n..], &self.message[..self.message_len]);
        }
        painter.text(Rect::new(st.x + 8, st.y + 2, st.w.saturating_sub(16), SMALL.h), &info[..n], &SMALL, 1, INK, FACE_BOTTOM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_create_open_and_delete() {
        let mut f = Files::new();
        f.go(b"/");
        let names: std::vec::Vec<_> = f.names().map(|n| std::string::String::from_utf8_lossy(n).into_owned()).collect();
        assert_eq!(names[..3], ["Documents", "Downloads", "Music"]);
        let c = Rect::new(0, 0, 700, 460);
        f.resized(c);
        // Click Documents twice to open it.
        let r = row(c, 0);
        f.click(c, r.x + 40, r.y + 5);
        f.click(c, r.x + 40, r.y + 5);
        assert_eq!(f.path(), b"/Documents");
        // New file opens in the editor.
        match f.create(false) {
            Open::Program(Program::Editor, path, n) => assert_eq!(&path[..n], b"/Documents/Untitled.txt"),
            _ => panic!("expected the editor"),
        }
        f.create(true);
        assert!(f.names().any(|n| n == b"New folder"));
        f.delete();
        assert!(!f.names().any(|n| n == b"New folder"));
        f.key(Key::Backspace);
        assert_eq!(f.path(), b"/");
    }
}
