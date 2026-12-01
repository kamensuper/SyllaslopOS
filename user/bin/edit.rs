//! edit: the Text Editor as a ring-3 program. One file of up to 128 KiB,
//! line numbers, the current line highlighted, Save (button or F2), Save
//! As (button or Ctrl+S) and Open (button or Ctrl+O) through a folder
//! list in the window. Ctrl+C / Ctrl+X copy or cut the cursor's line and
//! Ctrl+V pastes, through the desktop clipboard (CLIP_GET / CLIP_SET), so
//! text moves between editors, the Terminal and Wander. A click puts the
//! cursor there. Several can run at once, each its own process.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 640;
const H: u32 = 480;
const TEXT: usize = 128 * 1024;
const BAR: u32 = 34;
const STATUS: u32 = 20;
const LH: u32 = 16;
const GUTTER: u32 = 5 * syl::FONT_W + 10;
const FACE: u32 = 0xedecea;
const FACE_LOW: u32 = 0xdcdad5;
const INK: u32 = 0x2e3436;
const MUTED: u32 = 0x888a85;
const EDGE: u32 = 0xb8b6b0;
const SELECT: u32 = 0x3465a4;
const CURRENT: u32 = 0xe8edf4;
const GUTTER_BACK: u32 = 0xf4f2ec;
const CLIP: usize = 8192;
const BUTTONS: [(i32, u32, &[u8]); 3] = [(6, 56, b"Save"), (68, 72, b"Save As"), (146, 56, b"Open")];


#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Open,
    Save,
}

#[derive(Clone, Copy, Default)]
struct Item {
    at: u16,
    len: u16,
    dir: bool,
}

/// The Open / Save As panel: a folder listing, and a name for Save As.
struct Panel {
    active: bool,
    mode: Mode,
    dir: [u8; 256],
    dir_len: usize,
    text: [u8; 2048],
    items: [Item; 97],
    count: usize,
    selected: usize,
    top: usize,
    name: [u8; 64],
    name_len: usize,
}

impl Panel {
    fn item(&self, i: usize) -> &[u8] {
        let it = self.items[i];
        &self.text[usize::from(it.at)..usize::from(it.at) + usize::from(it.len)]
    }

    fn enter(&mut self, dir: &[u8]) -> bool {
        let mut z = [0u8; 257];
        let n = dir.len().min(255);
        z[..n].copy_from_slice(&dir[..n]);
        let mut raw = [0u8; 2048];
        let got = syl::syscall(1008, z.as_ptr() as u64, raw.as_mut_ptr() as u64, raw.len() as u64);
        if got < 0 {
            return false;
        }
        self.dir[..n].copy_from_slice(&dir[..n]);
        self.dir_len = n;
        self.count = 0;
        let mut out = 0usize;
        let mut push = |p: &mut Self, name: &[u8], dir: bool| {
            if p.count < p.items.len() && out + name.len() <= p.text.len() {
                p.text[out..out + name.len()].copy_from_slice(name);
                p.items[p.count] = Item { at: out as u16, len: name.len() as u16, dir };
                out += name.len();
                p.count += 1;
            }
        };
        if n > 1 {
            push(self, b"..", true);
        }
        for pass in 0..2 {
            for line in raw[..got as usize].split(|&b| b == b'\n') {
                if line.is_empty() {
                    continue;
                }
                let dir = line.ends_with(b"/");
                let name = if dir { &line[..line.len() - 1] } else { line };
                if (pass == 0) == dir {
                    push(self, name, dir);
                }
            }
        }
        self.selected = 0;
        self.top = 0;
        true
    }

    /// The path of item `i` (or of `name` in this folder).
    fn join<'a>(&self, name: &[u8], out: &'a mut [u8; 256]) -> &'a [u8] {
        let dir = &self.dir[..self.dir_len];
        if name == b".." {
            let cut = dir.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
            out[..cut].copy_from_slice(&dir[..cut]);
            return &out[..cut];
        }
        let mut n = dir.len().min(255);
        out[..n].copy_from_slice(&dir[..n]);
        if n > 0 && out[n - 1] != b'/' {
            out[n] = b'/';
            n += 1;
        }
        let m = name.len().min(256 - n);
        out[n..n + m].copy_from_slice(&name[..m]);
        &out[..n + m]
    }
}

struct Ed {
    text: &'static mut [u8; TEXT],
    len: usize,
    cursor: usize,
    top: usize,
    path: [u8; 256],
    path_len: usize,
    dirty: bool,
    message: &'static [u8],
    panel: Panel,
}

fn parent(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(0) => b"/",
        Some(i) => &path[..i],
        None => b"/",
    }
}

fn fmt(mut v: usize, out: &mut [u8; 12]) -> &[u8] {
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

fn rows() -> usize {
    ((H - BAR - STATUS - 8) / LH) as usize
}

impl Ed {
    fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    fn name(&self) -> &[u8] {
        let p = self.path();
        &p[p.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1)..]
    }

    fn set_path(&mut self, p: &[u8]) {
        let n = p.len().min(256);
        self.path[..n].copy_from_slice(&p[..n]);
        self.path_len = n;
    }

    /// Open `path` (a missing file starts empty).
    fn load(&mut self, path: &[u8]) {
        self.set_path(path);
        self.cursor = 0;
        self.top = 0;
        self.dirty = false;
        self.len = 0;
        let fd = syl::open(path);
        if fd == -2 {
            self.message = b"New file.";
            return;
        }
        if fd < 0 {
            self.message = syl::error(fd).as_bytes();
            return;
        }
        let fd = fd as u64;
        let size = syl::seek(fd, 0, 2);
        syl::seek(fd, 0, 0);
        while self.len < TEXT {
            let n = syl::read(fd, &mut self.text[self.len..]);
            if n <= 0 {
                break;
            }
            self.len += n as usize;
        }
        syl::close(fd);
        self.message = if size > self.len as i64 { b"The file is too big; only the start is shown." } else { b"Opened." };
    }

    fn save(&mut self) {
        let mut path = [0u8; 256];
        let n = self.path_len;
        path[..n].copy_from_slice(self.path());
        let fd = syl::create(&path[..n]);
        if fd < 0 {
            self.message = syl::error(fd).as_bytes();
            return;
        }
        let ok = syl::write_all(fd as u64, &self.text[..self.len]);
        let closed = syl::close(fd as u64);
        if ok && closed >= 0 {
            self.dirty = false;
            self.message = b"Saved.";
        } else {
            self.message = b"Could not write the file.";
        }
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].iter().rposition(|&b| b == b'\n').map_or(0, |p| p + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..self.len].iter().position(|&b| b == b'\n').map_or(self.len, |p| at + p)
    }

    fn line_of(&self, at: usize) -> usize {
        self.text[..at].iter().filter(|&&b| b == b'\n').count()
    }

    fn insert(&mut self, bytes: &[u8]) {
        if self.len + bytes.len() > TEXT {
            self.message = b"The file is full.";
            return;
        }
        self.text.copy_within(self.cursor..self.len, self.cursor + bytes.len());
        self.text[self.cursor..self.cursor + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        self.cursor += bytes.len();
        self.dirty = true;
    }

    fn delete(&mut self, at: usize) {
        if at >= self.len {
            return;
        }
        self.text.copy_within(at + 1..self.len, at);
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

    fn follow(&mut self) {
        let line = self.line_of(self.cursor);
        if line < self.top {
            self.top = line;
        } else if line >= self.top + rows() {
            self.top = line + 1 - rows();
        }
    }

    fn choose(&mut self, mode: Mode) {
        let mut dir = [0u8; 256];
        let p = if self.path_len == 0 { &b"/Documents"[..] } else { parent(self.path()) };
        let n = p.len();
        dir[..n].copy_from_slice(p);
        if !self.panel.enter(&dir[..n]) && !self.panel.enter(b"/") {
            self.message = b"Cannot list the folder.";
            return;
        }
        self.panel.active = true;
        self.panel.mode = mode;
        self.panel.name_len = 0;
        if mode == Mode::Save {
            let name = self.name();
            let k = name.len().min(64);
            let mut tmp = [0u8; 64];
            tmp[..k].copy_from_slice(&name[..k]);
            self.panel.name[..k].copy_from_slice(&tmp[..k]);
            self.panel.name_len = k;
        }
        self.message = if mode == Mode::Open && self.dirty { b"Unsaved changes will be lost." } else { b"" };
    }

    /// The panel picked `path`: open it, or save under it.
    fn chosen(&mut self, path: &[u8]) {
        self.panel.active = false;
        let mut p = [0u8; 256];
        let n = path.len();
        p[..n].copy_from_slice(path);
        match self.panel.mode {
            Mode::Open => self.load(&p[..n]),
            Mode::Save => {
                self.set_path(&p[..n]);
                self.save();
            }
        }
    }

    /// Activate panel item `i`: enter a folder, or pick a file.
    fn activate(&mut self, i: usize) -> bool {
        if i >= self.panel.count {
            return false;
        }
        let mut buf = [0u8; 256];
        let name_len = self.panel.items[i].len as usize;
        let mut name = [0u8; 256];
        name[..name_len].copy_from_slice(self.panel.item(i));
        let n = self.panel.join(&name[..name_len], &mut buf).len();
        if self.panel.items[i].dir {
            let target = buf;
            self.panel.enter(&target[..n]);
            return false;
        }
        if self.panel.mode == Mode::Save {
            let k = name_len.min(64);
            self.panel.name[..k].copy_from_slice(&name[..k]);
            self.panel.name_len = k;
            return false;
        }
        self.chosen(&buf[..n]);
        true
    }

    fn panel_key(&mut self, k: i32) -> bool {
        let p = &mut self.panel;
        match k {
            27 => p.active = false,
            0x11 => p.selected = p.selected.saturating_sub(1),
            0x12 if p.count > 0 => p.selected = (p.selected + 1).min(p.count - 1),
            13 => {
                if p.mode == Mode::Save && p.name_len > 0 {
                    let mut name = [0u8; 64];
                    let n = p.name_len;
                    name[..n].copy_from_slice(&p.name[..n]);
                    let mut buf = [0u8; 256];
                    let m = p.join(&name[..n], &mut buf).len();
                    self.chosen(&buf[..m]);
                    return true;
                }
                return self.activate(self.panel.selected);
            }
            8 if p.mode == Mode::Save => p.name_len = p.name_len.saturating_sub(1),
            8 if p.count > 0 && p.item(0) == b".." => return self.activate(0),
            32..=126 if p.mode == Mode::Save => {
                if p.name_len < p.name.len() && k != b'/' as i32 {
                    p.name[p.name_len] = k as u8;
                    p.name_len += 1;
                }
            }
            32..=126 => {
                let c = (k as u8).to_ascii_lowercase();
                if let Some(i) = (0..p.count).find(|&i| p.item(i).first().map(|b| b.to_ascii_lowercase()) == Some(c)) {
                    p.selected = i;
                }
            }
            _ => {}
        }
        let rows = rows().saturating_sub(3).max(1);
        let p = &mut self.panel;
        if p.selected < p.top {
            p.top = p.selected;
        } else if p.selected >= p.top + rows {
            p.top = p.selected + 1 - rows;
        }
        false
    }

    /// A key; true when the file (and so the window title) changed.
    fn key(&mut self, k: i32) -> bool {
        if self.panel.active {
            return self.panel_key(k);
        }
        match k {
            15 => self.choose(Mode::Open),
            0x0b => self.choose(Mode::Save),
            32..=126 => self.insert(&[k as u8]),
            13 => self.insert(b"\n"),
            9 => self.insert(b"    "),
            8 => {
                if self.cursor > 0 {
                    self.cursor -= 1;
                    self.delete(self.cursor);
                }
            }
            127 => self.delete(self.cursor),
            0x13 => self.cursor = self.cursor.saturating_sub(1),
            0x14 => self.cursor = (self.cursor + 1).min(self.len),
            0x11 => self.vertical(-1),
            0x12 => self.vertical(1),
            0x1e => self.vertical(-(rows() as isize - 1)),
            0x1f => self.vertical(rows() as isize - 1),
            0x1c => self.cursor = self.line_start(self.cursor),
            0x1d => self.cursor = self.line_end(self.cursor),
            0x0e => self.save(),
            // No selection yet: copy and cut work on the cursor's line.
            3 | 24 => {
                let (start, end) = (self.line_start(self.cursor), self.line_end(self.cursor));
                let end = if end < self.len { end + 1 } else { end };
                syl::syscall(1011, self.text[start..].as_ptr() as u64, (end - start).min(CLIP) as u64, 0);
                if k == 24 {
                    for _ in start..end {
                        self.delete(start);
                    }
                    self.cursor = start.min(self.len);
                }
            }
            22 => {
                let mut clip = [0u8; CLIP];
                let n = syl::syscall(1010, clip.as_mut_ptr() as u64, CLIP as u64, 0).clamp(0, CLIP as i64) as usize;
                for &b in &clip[..n] {
                    match b {
                        b'\n' => self.insert(b"\n"),
                        b'\t' => self.insert(b"    "),
                        b' '..=b'~' => self.insert(&[b]),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.follow();
        false
    }

    fn click(&mut self, x: i32, y: i32) -> bool {
        for (i, &(bx, bw, _)) in BUTTONS.iter().enumerate() {
            if x >= bx && x < bx + bw as i32 && (5..29).contains(&y) {
                match i {
                    0 if !self.panel.active => self.save(),
                    0 => {}
                    1 => self.choose(Mode::Save),
                    _ => self.choose(Mode::Open),
                }
                return false;
            }
        }
        let body_y = BAR as i32;
        if y < body_y + 4 || y >= (H - STATUS) as i32 {
            return false;
        }
        let row = ((y - body_y - 4) as u32 / LH) as usize;
        if self.panel.active {
            // Row 0 is the folder line; items start at row 1.
            if row >= 1 {
                let i = self.panel.top + row - 1;
                self.panel.selected = i.min(self.panel.count.saturating_sub(1));
                return self.activate(i);
            }
            return false;
        }
        let row = row + self.top;
        let col = ((x - (GUTTER + 6) as i32).max(0) as u32 / syl::FONT_W) as usize;
        let mut at = 0;
        for _ in 0..row {
            let end = self.line_end(at);
            if end >= self.len {
                break;
            }
            at = end + 1;
        }
        self.cursor = (at + col).min(self.line_end(at));
        false
    }

    fn draw(&self, cv: &mut syl::Canvas) {
        cv.fill_rect(0, 0, W, BAR, FACE);
        cv.fill_rect(0, BAR as i32 - 1, W, 1, EDGE);
        for &(bx, bw, label) in &BUTTONS {
            cv.fill_rect(bx, 5, bw, 24, FACE_LOW);
            cv.fill_rect(bx, 5, bw, 1, EDGE);
            cv.fill_rect(bx, 28, bw, 1, EDGE);
            cv.fill_rect(bx, 5, 1, 24, EDGE);
            cv.fill_rect(bx + bw as i32 - 1, 5, 1, 24, EDGE);
            let tw = syl::Canvas::text_width(label, 1) as i32;
            cv.text(bx + (bw as i32 - tw) / 2, 10, label, INK, 1);
        }
        let x = cv.text(212, 10, self.path(), INK, 1);
        if self.dirty {
            cv.text(x, 10, b"  (modified)", MUTED, 1);
        }
        let body_h = H - BAR - STATUS;
        cv.fill_rect(0, BAR as i32, W, body_h, 0xffffff);
        if self.panel.active {
            self.draw_panel(cv);
        } else {
            self.draw_text(cv);
        }
        let sy = (H - STATUS) as i32;
        cv.fill_rect(0, sy, W, STATUS, FACE);
        cv.fill_rect(0, sy, W, 1, EDGE);
        let mut num = [0u8; 12];
        let mut x = cv.text(8, sy + 3, b"Line ", INK, 1);
        x = cv.text(x, sy + 3, fmt(self.line_of(self.cursor) + 1, &mut num), INK, 1);
        x = cv.text(x, sy + 3, b"  Col ", INK, 1);
        x = cv.text(x, sy + 3, fmt(self.cursor - self.line_start(self.cursor) + 1, &mut num), INK, 1);
        x = cv.text(x, sy + 3, b"  |  ", MUTED, 1);
        x = cv.text(x, sy + 3, self.message, INK, 1);
        cv.text(x, sy + 3, b"  |  F2 saves", MUTED, 1);
    }

    fn draw_text(&self, cv: &mut syl::Canvas) {
        let body_y = BAR as i32;
        let body_h = H - BAR - STATUS;
        cv.fill_rect(0, body_y, GUTTER, body_h, GUTTER_BACK);
        cv.fill_rect(GUTTER as i32, body_y, 1, body_h, EDGE);
        let current = self.line_of(self.cursor);
        let mut at = 0;
        let mut line = 0;
        while line < self.top + rows() + 1 {
            let end = self.line_end(at);
            if line >= self.top {
                let y = body_y + 4 + ((line - self.top) as u32 * LH) as i32;
                if y + LH as i32 > (H - STATUS) as i32 {
                    break;
                }
                let tx = (GUTTER + 6) as i32;
                if line == current {
                    cv.fill_rect(GUTTER as i32 + 1, y, W - GUTTER - 1, LH, CURRENT);
                }
                let mut num = [0u8; 12];
                let digits = fmt(line + 1, &mut num);
                let nx = 4 + ((5 - digits.len().min(5)) as u32 * syl::FONT_W) as i32;
                cv.text(nx, y + 1, digits, MUTED, 1);
                cv.text(tx, y + 1, &self.text[at..end], INK, 1);
                if line == current {
                    let col = (self.cursor - at) as u32;
                    cv.fill_rect(tx + (col * syl::FONT_W) as i32, y + 1, 2, LH - 2, SELECT);
                }
            }
            if end >= self.len {
                break;
            }
            at = end + 1;
            line += 1;
        }
    }

    fn draw_panel(&self, cv: &mut syl::Canvas) {
        let p = &self.panel;
        let body_y = BAR as i32;
        let mut x = cv.text(12, body_y + 5, if p.mode == Mode::Open { b"Open: " } else { b"Save As: " }, INK, 1);
        x = cv.text(x, body_y + 5, &p.dir[..p.dir_len], INK, 1);
        let _ = x;
        cv.fill_rect(0, body_y + LH as i32 + 3, W, 1, EDGE);
        let list_rows = rows().saturating_sub(3).max(1);
        for r in 0..list_rows {
            let i = p.top + r;
            if i >= p.count {
                break;
            }
            let y = body_y + 4 + ((r as u32 + 1) * LH) as i32;
            let on = i == p.selected;
            if on {
                cv.fill_rect(0, y, W, LH, SELECT);
            }
            let ink = if on { 0xffffff } else if p.items[i].dir { SELECT } else { INK };
            let x = cv.text(16, y + 1, p.item(i), ink, 1);
            if p.items[i].dir && p.item(i) != b".." {
                cv.text(x, y + 1, b"/", ink, 1);
            }
        }
        let fy = (H - STATUS - LH - 10) as i32;
        cv.fill_rect(0, fy - 4, W, 1, EDGE);
        if p.mode == Mode::Save {
            let x = cv.text(12, fy, b"Name: ", INK, 1);
            let x = cv.text(x, fy, &p.name[..p.name_len], INK, 1);
            cv.fill_rect(x + 1, fy, 2, LH - 2, SELECT);
            cv.text(x + 12, fy, b"  Enter saves, Escape cancels", MUTED, 1);
        } else {
            cv.text(12, fy, b"Enter opens, Backspace goes up, Escape cancels", MUTED, 1);
        }
    }
}

fn open_window(ed: &Ed) -> i64 {
    let name = ed.name();
    let mut title = [0u8; 31];
    let name = if name.is_empty() { &b"Text Editor"[..] } else { name };
    let n = name.len().min(31);
    title[..n].copy_from_slice(&name[..n]);
    syl::win_create(W, H, &title[..n])
}

fn main(args: syl::Args) -> i32 {
    // The text and the window's pixels live on the heap (brk), not in the
    // program file.
    let base = (syl::brk(0) + 15) & !15;
    let px_bytes = (W * H * 4) as u64;
    let end = base + px_bytes + TEXT as u64;
    if syl::brk(end) < end {
        eprintln!("edit: out of memory");
        return 1;
    }
    // SAFETY: [base, end) is fresh heap used only through these two slices.
    let (px, text) = unsafe {
        (
            core::slice::from_raw_parts_mut(base as *mut u32, (W * H) as usize),
            &mut *((base + px_bytes) as *mut [u8; TEXT]),
        )
    };
    let mut ed = Ed {
        text,
        len: 0,
        cursor: 0,
        top: 0,
        path: [0; 256],
        path_len: 0,
        dirty: false,
        message: b"",
        panel: Panel { active: false, mode: Mode::Open, dir: [0; 256], dir_len: 0, text: [0; 2048], items: [Item::default(); 97], count: 0, selected: 0, top: 0, name: [0; 64], name_len: 0 },
    };
    let mut path = [0u8; 256];
    let mut n = 0;
    match args.get(1) {
        Some(arg) => {
            if !arg.starts_with(b"/") {
                if let Some(c) = syl::getcwd(&mut path) {
                    n = c.len().min(200);
                    if n > 1 {
                        path[n] = b'/';
                        n += 1;
                    }
                }
            }
            let m = arg.len().min(256 - n);
            path[n..n + m].copy_from_slice(&arg[..m]);
            n += m;
        }
        None => {
            let d = b"/Documents/Untitled.txt";
            path[..d.len()].copy_from_slice(d);
            n = d.len();
        }
    }
    ed.load(&path[..n]);
    let mut win = open_window(&ed);
    if win < 0 {
        eprintln!("edit: {}", syl::error(win));
        return 1;
    }
    let mut ev = syl::Event::default();
    loop {
        {
            let mut cv = syl::Canvas::new(&mut px[..], W, H);
            ed.draw(&mut cv);
        }
        syl::win_blit(win as u64, &px[..]);
        if syl::win_event(win as u64, &mut ev) <= 0 {
            return 0;
        }
        let before = ed.path_len;
        let mut same = true;
        let old = ed.path;
        let renamed = match ev.kind {
            syl::EV_KEY => ed.key(ev.a),
            syl::EV_DOWN if ev.c == 1 => ed.click(ev.a, ev.b),
            _ => false,
        };
        if ed.path_len != before || ed.path[..before] != old[..before] {
            same = false;
        }
        // A file under another name gets a window titled for it.
        if renamed || !same {
            syl::win_close(win as u64);
            win = open_window(&ed);
            if win < 0 {
                return 1;
            }
        }
    }
}
