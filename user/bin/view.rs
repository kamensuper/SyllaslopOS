//! view: the Image Viewer as a ring-3 program. PNG, baseline JPEG and
//! binary PPM, decoded here by the kernel's own codecs (kernel/codec,
//! built into the program). Pictures over 1024 x 768 are reduced while
//! decoding. A picture larger than the window is shown fitted, each
//! screen pixel the average of the picture pixels under it, or at actual
//! size, panned with the arrow keys or by dragging. o, Ctrl+O or Open
//! lists a folder's pictures; w or "Set as Wallpaper" asks the desktop to
//! use the picture (WALLPAPER call). q or Escape closes. Several can run
//! at once, each its own process.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;
#[path = "../../kernel/codec/inflate.rs"]
#[allow(dead_code)]
mod inflate;
#[path = "../../kernel/codec/jpeg.rs"]
#[allow(dead_code)]
mod jpeg;
#[path = "../../kernel/codec/png.rs"]
#[allow(dead_code)]
mod png;

const MAX_W: u32 = 1024;
const MAX_H: u32 = 768;
const FILE_MAX: usize = 4 << 20;
const SCRATCH_MAX: usize = 6 << 20;
const BAR: u32 = 34;
const STATUS: u32 = 22;
const ROW: u32 = 20;
const FACE: u32 = 0xedecea;
const FACE_LOW: u32 = 0xdcdad5;
const INK: u32 = 0x2e3436;
const MUTED: u32 = 0x888a85;
const EDGE: u32 = 0xb8b6b0;
const SELECT: u32 = 0x3465a4;
const LABELS: [&[u8]; 4] = [b"Fit", b"1:1", b"Set as Wallpaper", b"Open"];
const WIDTHS: [u32; 4] = [44, 44, 132, 56];

/// The heap as one bump region that is reset for each new picture: brk
/// never gives memory back, so the pages mapped for one picture are
/// reused by the next.
struct Heap {
    base: u64,
    top: u64,
    end: u64,
}

impl Heap {
    fn new() -> Self {
        let b = (syl::brk(0) + 15) & !15;
        Self { base: b, top: b, end: syl::brk(0) }
    }

    fn reset(&mut self) {
        self.top = self.base;
    }

    fn take(&mut self, n: usize) -> Option<&'static mut [u8]> {
        let start = (self.top + 15) & !15;
        let stop = start + n as u64;
        if stop > self.end {
            let got = syl::brk(stop);
            if got < stop {
                return None;
            }
            self.end = got;
        }
        self.top = stop;
        // SAFETY: [start, stop) is mapped heap that nothing else refers to
        // (the previous picture's buffers are dropped before a reset).
        Some(unsafe { core::slice::from_raw_parts_mut(start as *mut u8, n) })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Png,
    Jpeg,
    Ppm,
}

struct Picture {
    rgb: &'static [u8],
    w: u32,
    h: u32,
    original: (u32, u32),
    kind: Kind,
}

/// P6 header: (width, height, maxval, offset of the pixels).
fn ppm_header(data: &[u8]) -> Option<(u32, u32, u32, usize)> {
    let mut at = 2;
    let mut fields = [0u32; 3];
    for field in &mut fields {
        loop {
            match data.get(at) {
                Some(b'#') => {
                    while data.get(at).is_some_and(|&b| b != b'\n') {
                        at += 1
                    }
                }
                Some(b) if b.is_ascii_whitespace() => at += 1,
                _ => break,
            }
        }
        let start = at;
        while data.get(at).is_some_and(|b| b.is_ascii_digit()) {
            *field = field.saturating_mul(10).saturating_add((data[at] - b'0') as u32);
            at += 1;
        }
        if at == start {
            return None;
        }
    }
    Some((fields[0], fields[1], fields[2], at + 1))
}

/// Read and decode `path`, its buffers taken from `heap` (reset first).
fn load(heap: &mut Heap, path: &[u8]) -> Result<Picture, &'static str> {
    heap.reset();
    let fd = syl::open(path);
    if fd < 0 {
        return Err(syl::error(fd));
    }
    let fd = fd as u64;
    let size = syl::seek(fd, 0, 2);
    syl::seek(fd, 0, 0);
    if size < 0 {
        syl::close(fd);
        return Err("cannot read this file");
    }
    if size as usize > FILE_MAX {
        syl::close(fd);
        return Err("larger than the 4 MiB limit");
    }
    let Some(data) = heap.take(size as usize) else {
        syl::close(fd);
        return Err("out of memory");
    };
    let mut got = 0;
    while got < data.len() {
        let n = syl::read(fd, &mut data[got..]);
        if n <= 0 {
            break;
        }
        got += n as usize;
    }
    syl::close(fd);
    let data = &data[..got];
    let (iw, ih, kind) = if data.starts_with(b"\x89PNG") {
        let i = png::info(data).map_err(|_| "damaged or unsupported PNG header")?;
        (i.width, i.height, Kind::Png)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        let i = jpeg::info(data).map_err(|e| match e {
            jpeg::Error::Progressive => "progressive JPEGs are not supported",
            jpeg::Error::Unsupported => "CMYK, 12-bit, lossless or arithmetic JPEGs are not supported",
            _ => "damaged JPEG header",
        })?;
        (i.width, i.height, Kind::Jpeg)
    } else if data.starts_with(b"P6") {
        let (w, h, max, _) = ppm_header(data).ok_or("damaged PPM header")?;
        if w == 0 || h == 0 || max == 0 || max > 255 || w > 16384 || h > 16384 {
            return Err("only 8-bit binary PPM is supported");
        }
        (w, h, Kind::Ppm)
    } else {
        return Err("not a PNG, JPEG or PPM picture");
    };
    if iw == 0 || ih == 0 {
        return Err("empty picture");
    }
    let k = iw.div_ceil(MAX_W).max(ih.div_ceil(MAX_H)).max(1);
    let (w, h) = (iw.div_ceil(k), ih.div_ceil(k));
    let rgb = heap.take((w * h * 3) as usize).ok_or("out of memory")?;
    match kind {
        Kind::Png => {
            let info = png::info(data).map_err(|_| "damaged PNG")?;
            if info.scratch_len() > SCRATCH_MAX {
                return Err("this PNG is too large");
            }
            let scratch = heap.take(info.scratch_len()).ok_or("out of memory")?;
            let backdrop = [46u32, 46, 52];
            png::decode(data, scratch, |x, y, p| {
                if x % k == 0 && y % k == 0 {
                    let i = (((y / k) * w + x / k) * 3) as usize;
                    let a = p[3] as u32;
                    for c in 0..3 {
                        rgb[i + c] = ((p[c] as u32 * a + backdrop[c] * (255 - a)) / 255) as u8;
                    }
                }
            })
            .map_err(|e| match e {
                png::Error::Interlaced => "interlaced PNGs are not supported",
                _ => "damaged PNG",
            })?;
        }
        Kind::Jpeg => {
            jpeg::decode(data, |x, y, p| {
                if x % k == 0 && y % k == 0 {
                    let i = (((y / k) * w + x / k) * 3) as usize;
                    rgb[i..i + 3].copy_from_slice(&p[..3]);
                }
            })
            .map_err(|_| "damaged JPEG")?;
        }
        Kind::Ppm => {
            let (_, _, max, at) = ppm_header(data).ok_or("damaged PPM header")?;
            let pixels = data.get(at..).unwrap_or(&[]);
            if (pixels.len() as u64) < iw as u64 * ih as u64 * 3 {
                return Err("this PPM ends early");
            }
            for y in 0..h {
                for x in 0..w {
                    let s = (((y * k) * iw + x * k) * 3) as usize;
                    let d = ((y * w + x) * 3) as usize;
                    for c in 0..3 {
                        rgb[d + c] = (pixels[s + c] as u32 * 255 / max) as u8;
                    }
                }
            }
        }
    }
    Ok(Picture { rgb, w, h, original: (iw, ih), kind })
}

/// One line of a folder listing: offset and length in the listing text.
#[derive(Clone, Copy, Default)]
struct Item {
    at: u16,
    len: u16,
    dir: bool,
}

struct Lister {
    dir: [u8; 256],
    dir_len: usize,
    text: [u8; 2048],
    items: [Item; 96],
    count: usize,
    selected: usize,
    top: usize,
}

fn is_picture(name: &[u8]) -> bool {
    let ext = name.rsplit(|&b| b == b'.').next().unwrap_or(b"");
    [b"png".as_slice(), b"jpg", b"jpeg", b"ppm"].iter().any(|e| ext.eq_ignore_ascii_case(e)) && ext.len() < name.len()
}

impl Lister {
    fn name(&self, i: usize) -> &[u8] {
        let it = self.items[i];
        &self.text[usize::from(it.at)..usize::from(it.at) + usize::from(it.len)]
    }

    /// List `dir`; false (and the old listing kept) if it is no folder.
    fn enter(&mut self, dir: &[u8]) -> bool {
        let mut z = [0u8; 257];
        let n = dir.len().min(255);
        z[..n].copy_from_slice(&dir[..n]);
        let mut text = [0u8; 2048];
        let got = syl::syscall(1008, z.as_ptr() as u64, text.as_mut_ptr() as u64, text.len() as u64);
        if got < 0 {
            return false;
        }
        self.dir[..n].copy_from_slice(&dir[..n]);
        self.dir_len = n;
        // ".." first (unless at /), then folders, then pictures.
        let mut out = 0usize;
        self.count = 0;
        let mut push = |s: &mut Self, name: &[u8], dir: bool| {
            if s.count < s.items.len() && out + name.len() <= s.text.len() {
                s.text[out..out + name.len()].copy_from_slice(name);
                s.items[s.count] = Item { at: out as u16, len: name.len() as u16, dir };
                out += name.len();
                s.count += 1;
            }
        };
        if n > 1 {
            push(self, b"..", true);
        }
        for pass in 0..2 {
            for line in text[..got as usize].split(|&b| b == b'\n') {
                if line.is_empty() {
                    continue;
                }
                let dir = line.ends_with(b"/");
                let name = if dir { &line[..line.len() - 1] } else { line };
                if (pass == 0 && dir) || (pass == 1 && !dir && is_picture(name)) {
                    push(self, name, dir);
                }
            }
        }
        self.selected = 0;
        self.top = 0;
        true
    }

    /// The full path of item `i` in `out`.
    fn path<'a>(&self, i: usize, out: &'a mut [u8; 256]) -> &'a [u8] {
        let name = self.name(i);
        let dir = &self.dir[..self.dir_len];
        if name == b".." {
            let cut = dir.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
            out[..cut].copy_from_slice(&dir[..cut]);
            return &out[..cut];
        }
        let mut n = dir.len().min(255);
        out[..n].copy_from_slice(&dir[..n]);
        if n > 0 && out[n - 1] != b'/' && n < 256 {
            out[n] = b'/';
            n += 1;
        }
        let m = name.len().min(256 - n);
        out[n..n + m].copy_from_slice(&name[..m]);
        &out[..n + m]
    }
}

struct App {
    path: [u8; 256],
    path_len: usize,
    picture: Option<Picture>,
    message: &'static str,
    fit: bool,
    pan: (i32, i32),
    listing: bool,
    lister: Lister,
    drag: Option<(i32, i32)>,
    w: u32,
    h: u32,
}

fn button(i: usize) -> (i32, i32, u32, u32) {
    let x = 8 + WIDTHS[..i].iter().sum::<u32>() + i as u32 * 6;
    (x as i32, 5, WIDTHS[i], 24)
}

fn frame(cv: &mut syl::Canvas, x: i32, y: i32, w: u32, h: u32, color: u32) {
    cv.fill_rect(x, y, w, 1, color);
    cv.fill_rect(x, y + h as i32 - 1, w, 1, color);
    cv.fill_rect(x, y, 1, h, color);
    cv.fill_rect(x + w as i32 - 1, y, 1, h, color);
}

impl App {
    fn canvas(&self) -> (i32, i32, u32, u32) {
        (0, BAR as i32, self.w, self.h - BAR - STATUS)
    }

    fn name(&self) -> &[u8] {
        let p = &self.path[..self.path_len];
        p.rsplit(|&b| b == b'/').next().unwrap_or(p)
    }

    /// Where the picture lands in the canvas: (x, y, w, h).
    fn placement(&self, p: &Picture) -> (i32, i32, u32, u32) {
        let (ax, ay, aw, ah) = self.canvas();
        if self.fit && (p.w > aw || p.h > ah) {
            let (fw, fh) = if p.w as u64 * ah as u64 > p.h as u64 * aw as u64 {
                (aw, ((p.h as u64 * aw as u64 / p.w as u64) as u32).max(1))
            } else {
                (((p.w as u64 * ah as u64 / p.h as u64) as u32).max(1), ah)
            };
            return (ax + ((aw - fw) / 2) as i32, ay + ((ah - fh) / 2) as i32, fw, fh);
        }
        let x = if p.w <= aw { ax + ((aw - p.w) / 2) as i32 } else { ax - self.pan.0 };
        let y = if p.h <= ah { ay + ((ah - p.h) / 2) as i32 } else { ay - self.pan.1 };
        (x, y, p.w, p.h)
    }

    fn clamp_pan(&mut self) {
        let (_, _, aw, ah) = self.canvas();
        if let Some(p) = &self.picture {
            self.pan.0 = self.pan.0.clamp(0, p.w.saturating_sub(aw) as i32);
            self.pan.1 = self.pan.1.clamp(0, p.h.saturating_sub(ah) as i32);
        }
    }

    fn draw(&self, cv: &mut syl::Canvas) {
        cv.fill_rect(0, 0, self.w, BAR, FACE);
        cv.fill_rect(0, BAR as i32 - 1, self.w, 1, EDGE);
        for i in 0..4 {
            let (x, y, w, h) = button(i);
            let on = !self.listing && ((i == 0 && self.fit) || (i == 1 && !self.fit)) || (i == 3 && self.listing);
            cv.fill_rect(x, y, w, h, if on { SELECT } else { FACE_LOW });
            frame(cv, x, y, w, h, if on { SELECT } else { EDGE });
            let ink = if on {
                0xffffff
            } else if i == 2 && self.picture.is_none() {
                MUTED
            } else {
                INK
            };
            let tw = syl::Canvas::text_width(LABELS[i], 1) as i32;
            cv.text(x + (w as i32 - tw) / 2, y + 5, LABELS[i], ink, 1);
        }
        let (ax, ay, aw, ah) = self.canvas();
        // The stage: a dark, faintly checkered ground.
        for y in 0..ah {
            for x in 0..aw {
                let c = if ((x / 12) + (y / 12)) % 2 == 0 { 0x28282e } else { 0x2e2e34 };
                cv.px[((ay as u32 + y) * self.w + ax as u32 + x) as usize] = c;
            }
        }
        if self.listing {
            self.draw_list(cv);
        } else if let Some(p) = &self.picture {
            self.draw_picture(cv, p);
        } else {
            let tw = syl::Canvas::text_width(self.message.as_bytes(), 1) as i32;
            cv.text(ax + (aw as i32 - tw).max(8) / 2, ay + ah as i32 / 2 - 7, self.message.as_bytes(), 0xd6d6de, 1);
        }
        // Status line.
        let sy = (self.h - STATUS) as i32;
        cv.fill_rect(0, sy, self.w, STATUS, FACE);
        cv.fill_rect(0, sy, self.w, 1, EDGE);
        let mut line = [0u8; 160];
        let mut n = 0;
        let mut put = |s: &[u8]| {
            let m = s.len().min(line.len() - n);
            line[n..n + m].copy_from_slice(&s[..m]);
            n += m;
        };
        let mut num = [0u8; 12];
        if self.listing {
            put(b"Open: ");
            put(&self.lister.dir[..self.lister.dir_len]);
            put(b"   Enter opens, Escape cancels");
        } else if let Some(p) = &self.picture {
            let shown = self.placement(p).2;
            put(self.name());
            put(b"   ");
            put(fmt(p.original.0 as u64, &mut num));
            put(b" x ");
            put(fmt(p.original.1 as u64, &mut num));
            put(match p.kind {
                Kind::Png => b"   PNG   ",
                Kind::Jpeg => b"   JPEG   ",
                Kind::Ppm => b"   PPM   ",
            });
            put(fmt(shown as u64 * 100 / p.original.0.max(1) as u64, &mut num));
            put(b"%");
            if !self.message.is_empty() {
                put(b"   ");
                put(self.message.as_bytes());
            }
        } else if self.path_len > 0 {
            put(self.name());
            put(b": could not open");
        }
        cv.text(8, sy + 4, &line[..n], INK, 1);
    }

    /// Fitted pictures are reduced with a box filter: each screen pixel
    /// is the average of the picture pixels it covers.
    fn draw_picture(&self, cv: &mut syl::Canvas, p: &Picture) {
        let (ax, ay, aw, ah) = self.canvas();
        let (px, py, pw, ph) = self.placement(p);
        let x0 = px.max(ax);
        let y0 = py.max(ay);
        let x1 = (px + pw as i32).min(ax + aw as i32);
        let y1 = (py + ph as i32).min(ay + ah as i32);
        let scaled = pw != p.w;
        for y in y0..y1 {
            let dy = (y - py) as u32;
            let (sy0, sy1) = if scaled {
                let a = dy * p.h / ph;
                (a, ((dy + 1) * p.h / ph).max(a + 1).min(p.h))
            } else {
                (dy, dy + 1)
            };
            for x in x0..x1 {
                let dx = (x - px) as u32;
                let (sx0, sx1) = if scaled {
                    let a = dx * p.w / pw;
                    (a, ((dx + 1) * p.w / pw).max(a + 1).min(p.w))
                } else {
                    (dx, dx + 1)
                };
                let mut sum = [0u32; 3];
                for sy in sy0..sy1 {
                    let row = (sy * p.w * 3) as usize;
                    for sx in sx0..sx1 {
                        let i = row + (sx * 3) as usize;
                        sum[0] += p.rgb[i] as u32;
                        sum[1] += p.rgb[i + 1] as u32;
                        sum[2] += p.rgb[i + 2] as u32;
                    }
                }
                let count = (sy1 - sy0) * (sx1 - sx0);
                let c = ((sum[0] / count) << 16) | ((sum[1] / count) << 8) | (sum[2] / count);
                cv.px[(y as u32 * self.w + x as u32) as usize] = c;
            }
        }
    }

    fn rows(&self) -> usize {
        (self.canvas().3 / ROW) as usize
    }

    fn draw_list(&self, cv: &mut syl::Canvas) {
        let (ax, ay, aw, _) = self.canvas();
        let l = &self.lister;
        if l.count == 0 {
            cv.text(ax + 12, ay + 8, b"No pictures here.", 0xd6d6de, 1);
        }
        for r in 0..self.rows() {
            let i = l.top + r;
            if i >= l.count {
                break;
            }
            let y = ay + (r as u32 * ROW) as i32;
            if i == l.selected {
                cv.fill_rect(ax, y, aw, ROW, SELECT);
            }
            let ink = if i == l.selected { 0xffffff } else { 0xd6d6de };
            let mut x = cv.text(ax + 12, y + 3, l.name(i), ink, 1);
            if l.items[i].dir && l.name(i) != b".." {
                x = cv.text(x, y + 3, b"/", ink, 1);
            }
            let _ = x;
        }
    }

    fn move_selection(&mut self, by: i32) {
        let l = &mut self.lister;
        if l.count == 0 {
            return;
        }
        l.selected = (l.selected as i32 + by).clamp(0, l.count as i32 - 1) as usize;
        let rows = (self.h - BAR - STATUS) / ROW;
        let rows = rows.max(1) as usize;
        let l = &mut self.lister;
        if l.selected < l.top {
            l.top = l.selected;
        } else if l.selected >= l.top + rows {
            l.top = l.selected + 1 - rows;
        }
    }

    fn start_list(&mut self) {
        let mut dir = [0u8; 256];
        let path = &self.path[..self.path_len];
        let n = match path.iter().rposition(|&b| b == b'/') {
            Some(0) => 1,
            Some(i) => i,
            None => 0,
        };
        let ok = if n > 0 {
            dir[..n].copy_from_slice(&path[..n]);
            self.lister.enter(&dir[..n])
        } else {
            false
        };
        if ok || self.lister.enter(b"/Pictures") || self.lister.enter(b"/") {
            self.listing = true;
        } else {
            self.message = "cannot list the folder";
        }
    }
}

fn fmt(mut v: u64, out: &mut [u8; 12]) -> &[u8] {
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

/// The window's content size for `p` (or the empty viewer).
fn window_size(p: Option<&Picture>) -> (u32, u32) {
    match p {
        Some(p) => (p.w.clamp(400, 640), p.h.clamp(200, 480 - BAR - STATUS) + BAR + STATUS),
        None => (480, 360),
    }
}

fn open_window(app: &App) -> i64 {
    let mut title = [0u8; 31];
    let name = if app.path_len > 0 && app.picture.is_some() { app.name() } else { b"Image Viewer".as_slice() };
    let n = name.len().min(title.len());
    title[..n].copy_from_slice(&name[..n]);
    syl::win_create(app.w, app.h, &title[..n])
}

fn main(args: syl::Args) -> i32 {
    let mut heap = Heap::new();
    let px_len = (640 * 480 * 4) as usize;
    let Some(px) = heap.take(px_len) else {
        eprintln!("view: out of memory");
        return 1;
    };
    // The window buffer stays below the picture region: later resets
    // start after it.
    heap.base = heap.top;
    // SAFETY: px is 4-byte aligned heap of px_len bytes, used only here.
    let px = unsafe { core::slice::from_raw_parts_mut(px.as_mut_ptr() as *mut u32, px_len / 4) };
    let mut app = App {
        path: [0; 256],
        path_len: 0,
        picture: None,
        message: "Press o (or Open) to open a PNG, JPEG or PPM picture.",
        fit: true,
        pan: (0, 0),
        listing: false,
        lister: Lister { dir: [0; 256], dir_len: 0, text: [0; 2048], items: [Item::default(); 96], count: 0, selected: 0, top: 0 },
        drag: None,
        w: 0,
        h: 0,
    };
    if let Some(arg) = args.get(1) {
        // Relative paths are kept absolute so the Open list finds the folder.
        let mut n = 0;
        if !arg.starts_with(b"/") {
            let mut cwd = [0u8; 256];
            if let Some(c) = syl::getcwd(&mut cwd) {
                n = c.len().min(200);
                app.path[..n].copy_from_slice(&c[..n]);
                if n > 1 {
                    app.path[n] = b'/';
                    n += 1;
                }
            }
        }
        let m = arg.len().min(256 - n);
        app.path[n..n + m].copy_from_slice(&arg[..m]);
        app.path_len = n + m;
        match load(&mut heap, &app.path[..app.path_len]) {
            Ok(p) => {
                app.picture = Some(p);
                app.message = "";
            }
            Err(e) => {
                eprintln!("view: {}: {}", syl::text(arg), e);
                app.message = e;
            }
        }
    }
    (app.w, app.h) = window_size(app.picture.as_ref());
    let mut win = open_window(&app);
    if win < 0 {
        eprintln!("view: {}", syl::error(win));
        return 1;
    }
    let mut ev = syl::Event::default();
    loop {
        {
            let mut cv = syl::Canvas::new(&mut px[..(app.w * app.h) as usize], app.w, app.h);
            app.draw(&mut cv);
        }
        syl::win_blit(win as u64, &px[..(app.w * app.h) as usize]);
        if syl::win_event(win as u64, &mut ev) <= 0 {
            return 0;
        }
        let mut open: Option<usize> = None;
        let mut act: Option<usize> = None;
        match ev.kind {
            syl::EV_KEY if app.listing => match ev.a {
                27 => app.listing = false,
                0x11 => app.move_selection(-1),
                0x12 => app.move_selection(1),
                13 => open = Some(app.lister.selected),
                8 if app.lister.dir_len > 1 => {
                    if app.lister.count > 0 && app.lister.name(0) == b".." {
                        open = Some(0);
                    }
                }
                _ => {}
            },
            syl::EV_KEY => match ev.a {
                27 | 0x71 => return 0,
                0x66 | 0x46 => act = Some(0),
                0x31 => act = Some(1),
                0x77 | 0x57 => act = Some(2),
                0x6f | 0x4f | 15 => act = Some(3),
                0x13 => app.pan.0 -= 48,
                0x14 => app.pan.0 += 48,
                0x11 => app.pan.1 -= 48,
                0x12 => app.pan.1 += 48,
                _ => {}
            },
            syl::EV_DOWN if ev.c == 1 => {
                if let Some(i) = (0..4).find(|&i| {
                    let (x, y, w, h) = button(i);
                    ev.a >= x && ev.a < x + w as i32 && ev.b >= y && ev.b < y + h as i32
                }) {
                    act = Some(i);
                } else if app.listing {
                    let (_, ay, _, ah) = app.canvas();
                    if ev.b >= ay && ev.b < ay + ah as i32 {
                        let i = app.lister.top + ((ev.b - ay) as u32 / ROW) as usize;
                        if i < app.lister.count {
                            open = Some(i);
                        }
                    }
                } else if !app.fit || app.picture.is_some() {
                    app.drag = Some((ev.a, ev.b));
                }
            }
            syl::EV_MOVE if ev.c == 1 => {
                if let Some((x, y)) = app.drag {
                    app.pan.0 -= ev.a - x;
                    app.pan.1 -= ev.b - y;
                    app.drag = Some((ev.a, ev.b));
                }
            }
            syl::EV_UP => app.drag = None,
            _ => {}
        }
        match act {
            Some(0) => {
                app.listing = false;
                app.fit = true;
                app.pan = (0, 0);
            }
            Some(1) => {
                app.listing = false;
                app.fit = false;
                app.pan = (0, 0);
            }
            Some(2) if app.picture.is_some() => {
                let mut z = [0u8; 257];
                z[..app.path_len].copy_from_slice(&app.path[..app.path_len]);
                app.message = if syl::syscall(1009, z.as_ptr() as u64, 0, 0) == 0 { "set as wallpaper" } else { "the wallpaper could not be set" };
            }
            Some(3) => {
                if app.listing {
                    app.listing = false;
                } else {
                    app.start_list();
                }
            }
            _ => {}
        }
        if let Some(i) = open {
            let mut buf = [0u8; 256];
            let n = app.lister.path(i, &mut buf).len();
            if app.lister.items[i].dir {
                let target = buf;
                app.lister.enter(&target[..n]);
            } else {
                app.listing = false;
                app.path[..n].copy_from_slice(&buf[..n]);
                app.path_len = n;
                app.picture = None;
                app.fit = true;
                app.pan = (0, 0);
                app.message = "";
                match load(&mut heap, &buf[..n]) {
                    Ok(p) => app.picture = Some(p),
                    Err(e) => app.message = e,
                }
                // A new picture gets a window sized and titled for it.
                let size = window_size(app.picture.as_ref());
                if app.picture.is_some() {
                    syl::win_close(win as u64);
                    (app.w, app.h) = size;
                    win = open_window(&app);
                    if win < 0 {
                        return 1;
                    }
                }
            }
        }
        app.clamp_pan();
    }
}
