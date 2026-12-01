//! files: the file manager as a ring-3 program. Places down the left, the
//! current folder as a list with icons, sizes and kinds, a toolbar for
//! Up, New Folder, New File and Delete, and a status line with the free
//! space. Click selects; clicking the selection (or Enter) opens it:
//! folders open in place, other files go to the desktop (OPEN_DOC), which
//! starts /bin/edit, /bin/view, Wander or Media for them. Backspace goes
//! up, Delete deletes, n makes a new folder. Several can run at once, each its own process.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 640;
const H: u32 = 480;
const BAR: u32 = 34;
const PATH: u32 = 26;
const SIDE: u32 = 150;
const ROW: u32 = 22;
const HEAD: u32 = 20;
const STATUS: u32 = 20;
const MAX: usize = 96;
const FACE: u32 = 0xedecea;
const FACE_LOW: u32 = 0xdcdad5;
const SIDE_BACK: u32 = 0xe4e2dc;
const INK: u32 = 0x2e3436;
const MUTED: u32 = 0x888a85;
const EDGE: u32 = 0xb8b6b0;
const SELECT: u32 = 0x3465a4;
const LABELS: [&[u8]; 4] = [b"Up", b"New Folder", b"New File", b"Delete"];
const WIDTHS: [u32; 4] = [44, 92, 78, 62];
const PLACES: [(&[u8], &[u8]); 5] = [
    (b"Disk", b"/"),
    (b"Documents", b"/Documents"),
    (b"Music", b"/Music"),
    (b"Sites", b"/Sites"),
    (b"Downloads", b"/Downloads"),
];

#[derive(Clone, Copy, Default)]
struct Item {
    at: u16,
    len: u16,
    dir: bool,
    size: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Folder,
    Text,
    Picture,
    Audio,
    Page,
}

struct Files {
    path: [u8; 256],
    path_len: usize,
    text: [u8; 2048],
    items: [Item; MAX],
    count: usize,
    selected: Option<usize>,
    top: usize,
    message: &'static [u8],
    free: u64,
    total: u64,
}

fn button(i: usize) -> (i32, i32, u32, u32) {
    let x = 6 + WIDTHS[..i].iter().sum::<u32>() + 4 * i as u32;
    (x as i32, 5, WIDTHS[i], 24)
}

fn place(i: usize) -> (i32, i32, u32, u32) {
    (6, (BAR + PATH + 26 + i as u32 * 24) as i32, SIDE - 12, 22)
}

fn list_y() -> i32 {
    (BAR + PATH + HEAD) as i32
}

fn rows() -> usize {
    ((H - BAR - PATH - HEAD - STATUS - 4) / ROW) as usize
}

fn inside(r: (i32, i32, u32, u32), x: i32, y: i32) -> bool {
    x >= r.0 && x < r.0 + r.2 as i32 && y >= r.1 && y < r.1 + r.3 as i32
}

fn ext(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b'.') {
        Some(i) if i > 0 => &name[i + 1..],
        _ => b"",
    }
}

fn kind_of(name: &[u8], dir: bool) -> Kind {
    if dir {
        return Kind::Folder;
    }
    let e = ext(name);
    let is = |x: &[u8]| e.eq_ignore_ascii_case(x);
    if is(b"wav") {
        Kind::Audio
    } else if is(b"html") || is(b"htm") {
        Kind::Page
    } else if is(b"png") || is(b"ppm") || is(b"jpg") || is(b"jpeg") {
        Kind::Picture
    } else {
        Kind::Text
    }
}

fn kind_text(name: &[u8], dir: bool) -> &'static [u8] {
    if dir {
        return b"Folder";
    }
    let e = ext(name);
    let is = |x: &[u8]| e.eq_ignore_ascii_case(x);
    if is(b"wav") {
        b"WAV audio"
    } else if is(b"html") || is(b"htm") {
        b"Web page"
    } else if is(b"txt") {
        b"Text"
    } else if is(b"md") {
        b"Markdown"
    } else if is(b"png") {
        b"PNG picture"
    } else if is(b"jpg") || is(b"jpeg") {
        b"JPEG picture"
    } else if is(b"ppm") {
        b"PPM picture"
    } else {
        b"File"
    }
}

fn num(mut v: u64, out: &mut [u8; 20]) -> &[u8] {
    let mut i = out.len();
    loop {
        i -= 1;
        out[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 || i == 0 {
            break;
        }
    }
    &out[i..]
}

/// `n` bytes as "512 B", "12 KB" or "3.4 MB".
fn size_text(n: u64, out: &mut [u8; 24]) -> usize {
    let mut k = 0;
    let mut put = |s: &[u8], k: &mut usize| {
        for &b in s {
            if *k < out.len() {
                out[*k] = b;
                *k += 1;
            }
        }
    };
    let mut d = [0u8; 20];
    if n < 1024 {
        put(num(n, &mut d), &mut k);
        put(b" B", &mut k);
    } else if n < 1024 * 1024 {
        put(num(n.div_ceil(1024), &mut d), &mut k);
        put(b" KB", &mut k);
    } else {
        let t = n * 10 / (1024 * 1024);
        put(num(t / 10, &mut d), &mut k);
        put(b".", &mut k);
        put(num(t % 10, &mut d), &mut k);
        put(b" MB", &mut k);
    }
    k
}

/// A 16 x 16 icon at (x, y), drawn smooth at its own size.
fn icon(cv: &mut syl::Canvas, x: i32, y: i32, k: Kind) {
    let page = |cv: &mut syl::Canvas| {
        cv.fill_rect(x + 2, y, 12, 16, 0x888a85);
        cv.fill_rect(x + 3, y + 1, 10, 14, 0xffffff);
    };
    match k {
        Kind::Folder => {
            cv.fill_rect(x, y + 2, 7, 3, 0xc4a000);
            cv.fill_rect(x, y + 4, 16, 11, 0xc4a000);
            cv.fill_rect(x + 1, y + 5, 14, 9, 0xfce94f);
            cv.fill_rect(x + 1, y + 5, 14, 2, 0xedd400);
        }
        Kind::Text => {
            page(cv);
            for i in 0..5 {
                cv.fill_rect(x + 5, y + 3 + i * 2, 6, 1, 0x9a9c97);
            }
        }
        Kind::Picture => {
            page(cv);
            cv.fill_rect(x + 4, y + 3, 8, 6, 0x729fcf);
            cv.fill_rect(x + 4, y + 9, 8, 3, 0x73d216);
            cv.disk(x as f32 + 10.0, y as f32 + 5.0, 1.4, 0xfce94f, 0xfce94f);
        }
        Kind::Audio => {
            page(cv);
            cv.disk(x as f32 + 7.0, y as f32 + 11.5, 2.2, 0x5c3566, 0x5c3566);
            cv.fill_rect(x + 8, y + 3, 1, 9, 0x5c3566);
            cv.fill_rect(x + 8, y + 3, 3, 2, 0x5c3566);
        }
        Kind::Page => {
            cv.disk(x as f32 + 8.0, y as f32 + 8.0, 7.5, 0x729fcf, 0x3465a4);
            cv.fill_rect(x + 1, y + 7, 14, 1, 0xd3e2f2);
            cv.fill_rect(x + 7, y + 1, 1, 14, 0xd3e2f2);
        }
    }
}

impl Files {
    fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    fn name(&self, i: usize) -> &[u8] {
        let it = self.items[i];
        &self.text[usize::from(it.at)..usize::from(it.at) + usize::from(it.len)]
    }

    fn refresh(&mut self) {
        let mut z = [0u8; 257];
        z[..self.path_len].copy_from_slice(self.path());
        let mut raw = [0u8; 2048];
        let got = syl::syscall(1015, z.as_ptr() as u64, raw.as_mut_ptr() as u64, raw.len() as u64);
        self.count = 0;
        if got < 0 {
            self.message = syl::error(got).as_bytes();
            return;
        }
        let mut out = 0usize;
        for line in raw[..got as usize].split(|&b| b == b'\n') {
            if line.is_empty() || self.count >= MAX {
                continue;
            }
            let tab = line.iter().rposition(|&b| b == b'\t').unwrap_or(line.len());
            let (mut name, rest) = (&line[..tab], line.get(tab + 1..).unwrap_or(b""));
            let dir = name.ends_with(b"/");
            if dir {
                name = &name[..name.len() - 1];
            }
            let size = rest.iter().fold(0u32, |v, &d| v.saturating_mul(10).saturating_add(u32::from(d.wrapping_sub(b'0')).min(9)));
            if out + name.len() > self.text.len() {
                break;
            }
            self.text[out..out + name.len()].copy_from_slice(name);
            self.items[self.count] = Item { at: out as u16, len: name.len() as u16, dir, size };
            out += name.len();
            self.count += 1;
        }
        let mut fs = [0u8; 16];
        if syl::syscall(1016, fs.as_mut_ptr() as u64, 0, 0) == 0 {
            self.free = u64::from_le_bytes(fs[..8].try_into().unwrap());
            self.total = u64::from_le_bytes(fs[8..].try_into().unwrap());
        }
        if self.selected.is_some_and(|s| s >= self.count) {
            self.selected = None;
        }
    }

    fn go(&mut self, path: &[u8]) {
        let p = if path.is_empty() { &b"/"[..] } else { path };
        let n = p.len().min(256);
        let mut tmp = [0u8; 256];
        tmp[..n].copy_from_slice(&p[..n]);
        self.path[..n].copy_from_slice(&tmp[..n]);
        self.path_len = n;
        self.selected = None;
        self.top = 0;
        self.message = b"";
        self.refresh();
    }

    fn up(&mut self) {
        let p = self.path();
        let cut = match p.iter().rposition(|&b| b == b'/') {
            Some(0) | None => 1,
            Some(i) => i,
        };
        let mut tmp = [0u8; 256];
        tmp[..cut].copy_from_slice(&p[..cut]);
        if cut == 1 {
            tmp[0] = b'/';
        }
        self.go(&tmp[..cut]);
    }

    fn join(&self, name: &[u8], out: &mut [u8; 257]) -> usize {
        let mut n = self.path_len.min(255);
        out[..n].copy_from_slice(&self.path[..n]);
        if n == 0 || out[n - 1] != b'/' {
            out[n] = b'/';
            n += 1;
        }
        let m = name.len().min(256 - n);
        out[n..n + m].copy_from_slice(&name[..m]);
        n + m
    }

    fn open_selected(&mut self) {
        let Some(i) = self.selected else { return };
        let mut full = [0u8; 257];
        let mut name = [0u8; 256];
        let k = self.items[i].len as usize;
        name[..k].copy_from_slice(self.name(i));
        let n = self.join(&name[..k], &mut full);
        if self.items[i].dir {
            self.go(&full[..n]);
            return;
        }
        full[n] = 0;
        self.message = if syl::syscall(1012, full.as_ptr() as u64, 0, 0) == 0 { b"Opening." } else { b"The desktop is busy; try again." };
    }

    fn create(&mut self, folder: bool) {
        let base: &[u8] = if folder { b"New folder" } else { b"Untitled" };
        let ext: &[u8] = if folder { b"" } else { b".txt" };
        for i in 1..100u64 {
            let mut name = [0u8; 40];
            let mut k = base.len();
            name[..k].copy_from_slice(base);
            if i > 1 {
                name[k] = b' ';
                k += 1;
                let mut d = [0u8; 20];
                let s = num(i, &mut d);
                name[k..k + s.len()].copy_from_slice(s);
                k += s.len();
            }
            name[k..k + ext.len()].copy_from_slice(ext);
            k += ext.len();
            if (0..self.count).any(|j| self.name(j).eq_ignore_ascii_case(&name[..k])) {
                continue;
            }
            let mut full = [0u8; 257];
            let n = self.join(&name[..k], &mut full);
            let r = if folder {
                full[n] = 0;
                syl::syscall(1013, full.as_ptr() as u64, 0, 0)
            } else {
                let fd = syl::create(&full[..n]);
                if fd >= 0 {
                    syl::close(fd as u64);
                    0
                } else {
                    fd
                }
            };
            if r < 0 {
                self.message = syl::error(r).as_bytes();
                return;
            }
            self.refresh();
            self.selected = (0..self.count).find(|&j| self.name(j) == &name[..k]);
            self.message = if folder { b"Folder made." } else { b"File made." };
            if !folder {
                self.open_selected();
            }
            return;
        }
        self.message = b"Too many with that name.";
    }

    fn delete(&mut self) {
        let Some(i) = self.selected else {
            self.message = b"Select something to delete first.";
            return;
        };
        let mut full = [0u8; 257];
        let mut name = [0u8; 256];
        let k = self.items[i].len as usize;
        name[..k].copy_from_slice(self.name(i));
        let n = self.join(&name[..k], &mut full);
        full[n] = 0;
        let r = syl::syscall(1014, full.as_ptr() as u64, 0, 0);
        if r < 0 {
            self.message = syl::error(r).as_bytes();
        } else {
            self.message = b"Deleted.";
            self.refresh();
        }
    }

    fn follow(&mut self) {
        if let Some(s) = self.selected {
            if s < self.top {
                self.top = s;
            } else if s >= self.top + rows() {
                self.top = s + 1 - rows();
            }
        }
    }

    fn key(&mut self, k: i32) {
        let last = self.count.saturating_sub(1);
        match k {
            0x12 if self.count > 0 => self.selected = Some(self.selected.map_or(0, |s| (s + 1).min(last))),
            0x11 if self.count > 0 => self.selected = Some(self.selected.map_or(0, |s| s.saturating_sub(1))),
            0x1c if self.count > 0 => self.selected = Some(0),
            0x1d if self.count > 0 => self.selected = Some(last),
            13 => self.open_selected(),
            8 => self.up(),
            127 => self.delete(),
            0x6e => self.create(true),
            _ => {}
        }
        self.follow();
    }

    fn click(&mut self, x: i32, y: i32) {
        if let Some(i) = (0..4).find(|&i| inside(button(i), x, y)) {
            match i {
                0 => self.up(),
                1 => self.create(true),
                2 => self.create(false),
                _ => self.delete(),
            }
        } else if let Some(i) = (0..PLACES.len()).find(|&i| inside(place(i), x, y)) {
            self.go(PLACES[i].1);
        } else if x >= SIDE as i32 && y >= list_y() && y < (H - STATUS) as i32 {
            let i = self.top + ((y - list_y() - 2).max(0) as u32 / ROW) as usize;
            if i >= self.count {
                self.selected = None;
            } else if self.selected == Some(i) {
                self.open_selected();
            } else {
                self.selected = Some(i);
            }
        }
    }

    fn draw(&self, cv: &mut syl::Canvas) {
        cv.clear(0xffffff);
        cv.fill_rect(0, 0, W, BAR, FACE);
        cv.fill_rect(0, BAR as i32 - 1, W, 1, EDGE);
        for i in 0..4 {
            let (x, y, w, h) = button(i);
            cv.fill_rect(x, y, w, h, FACE_LOW);
            cv.fill_rect(x, y, w, 1, EDGE);
            cv.fill_rect(x, y + h as i32 - 1, w, 1, EDGE);
            cv.fill_rect(x, y, 1, h, EDGE);
            cv.fill_rect(x + w as i32 - 1, y, 1, h, EDGE);
            let ink = if i == 3 && self.selected.is_none() { MUTED } else { INK };
            let tw = syl::Canvas::text_width(LABELS[i], 1) as i32;
            cv.text(x + (w as i32 - tw) / 2, y + 5, LABELS[i], ink, 1);
        }
        // Path bar.
        cv.fill_rect(0, BAR as i32, W, PATH, 0xf6f5f2);
        cv.fill_rect(0, (BAR + PATH) as i32 - 1, W, 1, EDGE);
        cv.text(10, BAR as i32 + 6, self.path(), INK, 1);
        // Places.
        let top = (BAR + PATH) as i32;
        cv.fill_rect(0, top, SIDE, H - BAR - PATH - STATUS, SIDE_BACK);
        cv.fill_rect(SIDE as i32 - 1, top, 1, H - BAR - PATH - STATUS, EDGE);
        cv.text(10, top + 6, b"Places", MUTED, 1);
        for (i, (label, path)) in PLACES.iter().enumerate() {
            let (x, y, w, h) = place(i);
            let here = self.path() == *path;
            if here {
                cv.fill_rect(x, y, w, h, SELECT);
            }
            icon(cv, x + 4, y + 3, Kind::Folder);
            cv.text(x + 26, y + 4, label, if here { 0xffffff } else { INK }, 1);
        }
        // Column heads.
        let lx = SIDE as i32;
        cv.fill_rect(lx, top, W - SIDE, HEAD, FACE);
        cv.fill_rect(lx, top + HEAD as i32 - 1, W - SIDE, 1, EDGE);
        cv.text(lx + 30, top + 3, b"Name", MUTED, 1);
        cv.text(lx + 300, top + 3, b"Size", MUTED, 1);
        cv.text(lx + 370, top + 3, b"Kind", MUTED, 1);
        // Rows.
        if self.count == 0 {
            let m = if self.message.is_empty() { &b"This folder is empty."[..] } else { self.message };
            cv.text(lx + 30, list_y() + 8, m, MUTED, 1);
        }
        for r in 0..rows() {
            let i = self.top + r;
            if i >= self.count {
                break;
            }
            let y = list_y() + 2 + (r as u32 * ROW) as i32;
            let on = self.selected == Some(i);
            if on {
                cv.fill_rect(lx, y, W - SIDE, ROW, SELECT);
            }
            let it = self.items[i];
            let name = self.name(i);
            icon(cv, lx + 8, y + 3, kind_of(name, it.dir));
            let ink = if on { 0xffffff } else { INK };
            let sub = if on { 0xd3e2f2 } else { MUTED };
            // The name, cut short before the size column.
            let fit = ((300 - 36) / syl::FONT_W) as usize;
            let shown = &name[..name.len().min(fit)];
            let x = cv.text(lx + 30, y + 4, shown, ink, 1);
            if name.len() > fit {
                cv.text(x, y + 4, b"...", ink, 1);
            }
            if !it.dir {
                let mut s = [0u8; 24];
                let k = size_text(u64::from(it.size), &mut s);
                cv.text(lx + 300, y + 4, &s[..k], sub, 1);
            }
            cv.text(lx + 370, y + 4, kind_text(name, it.dir), sub, 1);
        }
        // Status line.
        let sy = (H - STATUS) as i32;
        cv.fill_rect(0, sy, W, STATUS, FACE);
        cv.fill_rect(0, sy, W, 1, EDGE);
        let mut d = [0u8; 20];
        let mut x = cv.text(8, sy + 3, num(self.count as u64, &mut d), INK, 1);
        x = cv.text(x, sy + 3, if self.count == 1 { b" item" } else { b" items" }, INK, 1);
        if self.total > 0 {
            let mut s = [0u8; 24];
            x = cv.text(x, sy + 3, b"   ", INK, 1);
            let k = size_text(self.free, &mut s);
            x = cv.text(x, sy + 3, &s[..k], INK, 1);
            x = cv.text(x, sy + 3, b" free of ", INK, 1);
            let k = size_text(self.total, &mut s);
            x = cv.text(x, sy + 3, &s[..k], INK, 1);
        }
        if !self.message.is_empty() && self.count > 0 {
            x = cv.text(x, sy + 3, b"   |   ", MUTED, 1);
            cv.text(x, sy + 3, self.message, INK, 1);
        }
    }
}

fn main(args: syl::Args) -> i32 {
    let px_len = (W * H) as usize;
    let base = (syl::brk(0) + 15) & !15;
    let end = base + px_len as u64 * 4;
    if syl::brk(end) < end {
        eprintln!("files: out of memory");
        return 1;
    }
    // SAFETY: fresh heap used only through this slice.
    let px = unsafe { core::slice::from_raw_parts_mut(base as *mut u32, px_len) };
    let mut f = Files { path: [0; 256], path_len: 0, text: [0; 2048], items: [Item::default(); MAX], count: 0, selected: None, top: 0, message: b"", free: 0, total: 0 };
    let mut start = [0u8; 256];
    let mut n = 1;
    start[0] = b'/';
    if let Some(arg) = args.get(1) {
        n = 0;
        if !arg.starts_with(b"/") {
            if let Some(c) = syl::getcwd(&mut start) {
                n = c.len().min(200);
                if n > 1 {
                    start[n] = b'/';
                    n += 1;
                }
            }
        }
        let m = arg.len().min(256 - n);
        start[n..n + m].copy_from_slice(&arg[..m]);
        n += m;
    }
    f.go(&start[..n]);
    let win = syl::win_create(W, H, b"Files");
    if win < 0 {
        eprintln!("files: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut ev = syl::Event::default();
    loop {
        {
            let mut cv = syl::Canvas::new(&mut px[..], W, H);
            f.draw(&mut cv);
        }
        syl::win_blit(win, &px[..]);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        match ev.kind {
            syl::EV_KEY => f.key(ev.a),
            syl::EV_DOWN if ev.c == 1 => f.click(ev.a, ev.b),
            _ => {}
        }
    }
}
