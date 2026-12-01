//! Image Viewer: PNG and binary PPM pictures from the disk, shown fitted to
//! the window or at actual size (pannable), and set as the desktop
//! wallpaper. Pictures larger than the canvas are reduced while decoding.
use super::canvas::{Painter, Style};
use super::photo::Photo;
use super::theme::{FACE_BOTTOM, FACE_TOP, INK, LINE, SHEEN};
use crate::codec::{jpeg, png};
use super::chooser::{Chooser, Mode, Outcome};
use crate::graphics::{mix, Color, Rect, SMALL};
use crate::input::Key;
use crate::storage;

/// The largest picture kept in memory; bigger ones are reduced to fit.
pub const MAX_W: u32 = 1024;
pub const MAX_H: u32 = 768;
const FILE_MAX: usize = 4 << 20;
const SCRATCH_MAX: usize = 6 << 20;
pub const PIXELS: usize = (MAX_W * MAX_H * 3) as usize;
const BAR: u32 = 34;
const STATUS: u32 = 22;
/// Where "Set as wallpaper" remembers the picture for the next boot.
pub const WALL_PATH: &[u8] = b"/Settings/wallpaper.txt";

struct Buffers {
    file: [u8; FILE_MAX],
    scratch: [u8; SCRATCH_MAX],
    image: [u8; PIXELS],
    wall: [u8; PIXELS],
    wall_size: (u32, u32),
}

static mut BUFFERS: Buffers = Buffers {
    file: [0; FILE_MAX],
    scratch: [0; SCRATCH_MAX],
    image: [0; PIXELS],
    wall: [0; PIXELS],
    wall_size: (0, 0),
};

fn buffers() -> &'static mut Buffers {
    // SAFETY: the desktop runs on one core with no re-entry into the
    // viewer; nothing else touches these buffers.
    unsafe { &mut *core::ptr::addr_of_mut!(BUFFERS) }
}

/// The viewer's file and decode buffers, lent to Wander for page images.
/// Only one program decodes at a time on the single desktop thread.
pub fn decode_buffers() -> (&'static mut [u8], &'static mut [u8]) {
    let b = buffers();
    (&mut b.file[..], &mut b.scratch[..])
}

/// The picture set as wallpaper, if any.
pub fn wallpaper() -> Option<Photo> {
    let b = buffers();
    let (w, h) = b.wall_size;
    (w > 0 && h > 0).then(|| Photo::rgb(&b.wall[..(w * h * 3) as usize], w, h))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Act {
    Ignored,
    Redraw,
    SetWallpaper,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Png,
    Ppm,
    Jpeg,
}

pub struct Viewer {
    path: [u8; 256],
    path_len: usize,
    /// Picture size as stored, and as the file declared it.
    size: (u32, u32),
    original: (u32, u32),
    kind: Option<Kind>,
    message: &'static str,
    pub fit: bool,
    pan: (u32, u32),
    /// The Open panel.
    chooser: Chooser,
    /// This window's decoded picture (PIXELS bytes in the arena); 0: the
    /// first window's, in the static buffers.
    img: usize,
}

/// The picture files the Viewer can read.
pub const PICTURES: &[&[u8]] = &[b"png", b"ppm", b"jpg", b"jpeg"];

/// Decode `data` into `image` (RGB, at most MAX_W x MAX_H, alpha blended
/// over the canvas tone). Returns (stored size, original size, kind).
pub fn decode(data: &[u8], scratch: &mut [u8], image: &mut [u8]) -> Result<((u32, u32), (u32, u32), Kind), &'static str> {
    let backdrop = [46u16, 46, 52];
    if data.starts_with(b"\x89PNG") {
        let info = png::info(data).map_err(|_| "This PNG's header is damaged or unsupported.")?;
        if info.scratch_len() > scratch.len() {
            return Err("This PNG is too large to open.");
        }
        let k = info.width.div_ceil(MAX_W).max(info.height.div_ceil(MAX_H)).max(1);
        let (w, h) = (info.width.div_ceil(k), info.height.div_ceil(k));
        png::decode(data, scratch, |x, y, p| {
            if x % k == 0 && y % k == 0 {
                let i = (((y / k) * w + x / k) * 3) as usize;
                for c in 0..3 {
                    let a = p[3] as u16;
                    image[i + c] = ((p[c] as u16 * a + backdrop[c] * (255 - a)) / 255) as u8;
                }
            }
        })
        .map_err(|e| match e {
            png::Error::Interlaced => "Interlaced PNGs are not supported yet.",
            _ => "This PNG is damaged and could not be decoded.",
        })?;
        return Ok(((w, h), (info.width, info.height), Kind::Png));
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        let info = jpeg::info(data).map_err(|e| match e {
            jpeg::Error::Progressive => "Progressive JPEGs are not supported yet.",
            jpeg::Error::Unsupported => "This kind of JPEG (CMYK, 12-bit, lossless or arithmetic) is not supported.",
            _ => "This JPEG's header is damaged.",
        })?;
        let k = info.width.div_ceil(MAX_W).max(info.height.div_ceil(MAX_H)).max(1);
        let (w, h) = (info.width.div_ceil(k), info.height.div_ceil(k));
        jpeg::decode(data, |x, y, p| {
            if x % k == 0 && y % k == 0 {
                let i = (((y / k) * w + x / k) * 3) as usize;
                image[i..i + 3].copy_from_slice(&p[..3]);
            }
        })
        .map_err(|_| "This JPEG is damaged and could not be decoded.")?;
        return Ok(((w, h), (info.width, info.height), Kind::Jpeg));
    }
    if data.starts_with(b"P6") {
        // Header: P6, width, height, maxval, separated by whitespace or comments.
        let mut at = 2;
        let mut fields = [0u32; 3];
        for field in &mut fields {
            loop {
                match data.get(at) {
                    Some(b'#') => while data.get(at).is_some_and(|&b| b != b'\n') { at += 1 },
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
                return Err("This PPM's header is damaged.");
            }
        }
        let [iw, ih, max] = fields;
        if iw == 0 || ih == 0 || max == 0 || max > 255 || iw > 16384 || ih > 16384 {
            return Err("Only 8-bit binary PPM pictures are supported.");
        }
        let pixels = data.get(at + 1..).unwrap_or(&[]);
        if pixels.len() < (iw * ih * 3) as usize {
            return Err("This PPM ends early.");
        }
        let k = iw.div_ceil(MAX_W).max(ih.div_ceil(MAX_H)).max(1);
        let (w, h) = (iw.div_ceil(k), ih.div_ceil(k));
        for y in 0..h {
            for x in 0..w {
                let s = (((y * k) * iw + x * k) * 3) as usize;
                let d = ((y * w + x) * 3) as usize;
                for c in 0..3 {
                    image[d + c] = (pixels[s + c] as u32 * 255 / max) as u8;
                }
            }
        }
        return Ok(((w, h), (iw, ih), Kind::Ppm));
    }
    Err("This is not a PNG or PPM picture.")
}

impl Viewer {
    pub const fn new() -> Self {
        Self { path: [0; 256], path_len: 0, size: (0, 0), original: (0, 0), kind: None, message: "Press Ctrl+O (or the Open button) to open a PNG, JPEG or PPM picture.", fit: true, pan: (0, 0), chooser: Chooser::new(PICTURES), img: 0 }
    }

    /// A Viewer for a second (third, ...) window, decoding into `image`.
    pub fn with_image(image: &'static mut [u8]) -> Self {
        let mut v = Self::new();
        if image.len() >= PIXELS {
            v.img = image.as_mut_ptr() as usize;
        }
        v
    }

    /// Back to an empty window, keeping its picture memory.
    pub fn reset(&mut self) {
        let img = self.img;
        *self = Self::new();
        self.img = img;
    }

    fn image(&self) -> &'static mut [u8] {
        if self.img != 0 {
            // SAFETY: PIXELS bytes of arena memory owned by this window.
            unsafe { core::slice::from_raw_parts_mut(self.img as *mut u8, PIXELS) }
        } else {
            // SAFETY: one desktop thread; the static picture of window 1.
            unsafe { &mut (*core::ptr::addr_of_mut!(BUFFERS)).image[..] }
        }
    }

    pub fn path(&self) -> &[u8] {
        &self.path[..self.path_len]
    }

    pub fn loaded(&self) -> bool {
        self.kind.is_some()
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Read and decode the picture at `path`.
    pub fn open_path(&mut self, path: &[u8]) {
        let n = path.len().min(self.path.len());
        self.path[..n].copy_from_slice(&path[..n]);
        self.path_len = n;
        self.kind = None;
        self.fit = true;
        self.pan = (0, 0);
        let b = buffers();
        let read = storage::with_fs(|fs| {
            let entry = fs.open(path).map_err(|e| e.message())?;
            if entry.size as usize > FILE_MAX {
                return Err("This file is larger than the viewer's 4 MiB limit.");
            }
            fs.read(&entry, 0, &mut b.file[..entry.size as usize]).map_err(|e| e.message())
        });
        let len = match read {
            Some(Ok(n)) => n,
            Some(Err(e)) => return self.message = e,
            None => return self.message = "There is no disk to read pictures from.",
        };
        match decode(&b.file[..len], &mut b.scratch, self.image()) {
            Ok((size, original, kind)) => {
                self.size = size;
                self.original = original;
                self.kind = Some(kind);
                self.message = "";
            }
            Err(e) => self.message = e,
        }
    }

    /// Make the open picture the wallpaper and remember it for next boot.
    pub fn set_wallpaper(&self) -> bool {
        if !self.loaded() {
            return false;
        }
        let b = buffers();
        let n = (self.size.0 * self.size.1 * 3) as usize;
        b.wall[..n].copy_from_slice(&self.image()[..n]);
        b.wall_size = self.size;
        let path = self.path();
        storage::with_fs(|fs| {
            let settings = match fs.open(b"/Settings") {
                Ok(e) => e,
                Err(_) => fs.mkdir(fs.root, b"Settings").ok()?,
            };
            fs.write_file(settings.cluster, b"wallpaper.txt", path).ok()
        });
        true
    }

    /// At startup: load the remembered wallpaper picture, if there is one.
    pub fn restore_wallpaper(&mut self) -> bool {
        let mut path = [0u8; 256];
        let n = storage::with_fs(|fs| {
            let entry = fs.open(WALL_PATH).ok()?;
            fs.read(&entry, 0, &mut path).ok()
        })
        .flatten()
        .unwrap_or(0);
        if n == 0 {
            return false;
        }
        self.open_path(&path[..n]);
        let ok = self.set_wallpaper();
        *self = Self::new();
        ok
    }

    fn canvas(c: Rect) -> Rect {
        Rect::new(c.x, c.y + BAR, c.w, c.h.saturating_sub(BAR + STATUS))
    }

    pub fn button(c: Rect, index: usize) -> Rect {
        let widths = [52, 52, 140, 60];
        let x = c.x + 8 + widths[..index].iter().sum::<u32>() + index as u32 * 6;
        Rect::new(x, c.y + 5, widths[index], 24)
    }

    /// Where the picture lands: (x, y, w, h) on screen, possibly
    /// overhanging the canvas when shown at actual size.
    fn placement(&self, area: Rect) -> (i64, i64, u32, u32) {
        let (w, h) = self.size;
        if self.fit && (w > area.w || h > area.h) {
            let (fw, fh) = if w as u64 * area.h as u64 > h as u64 * area.w as u64 {
                (area.w, (h as u64 * area.w as u64 / w as u64).max(1) as u32)
            } else {
                ((w as u64 * area.h as u64 / h as u64).max(1) as u32, area.h)
            };
            return (area.x as i64 + ((area.w - fw) / 2) as i64, area.y as i64 + ((area.h - fh) / 2) as i64, fw, fh);
        }
        let pan = (self.pan.0.min(w.saturating_sub(area.w)), self.pan.1.min(h.saturating_sub(area.h)));
        let x = if w <= area.w { area.x as i64 + ((area.w - w) / 2) as i64 } else { area.x as i64 - pan.0 as i64 };
        let y = if h <= area.h { area.y as i64 + ((area.h - h) / 2) as i64 } else { area.y as i64 - pan.1 as i64 };
        (x, y, w, h)
    }

    /// Pan at actual size. The far limit depends on the window, so drawing
    /// clamps it; here the offset only stays inside the picture.
    fn pan_by(&mut self, dx: i32, dy: i32) -> Act {
        if self.fit || !self.loaded() {
            return Act::Ignored;
        }
        let max = (self.size.0.saturating_sub(1), self.size.1.saturating_sub(1));
        let next = (
            (self.pan.0 as i32 + dx).clamp(0, max.0 as i32) as u32,
            (self.pan.1 as i32 + dy).clamp(0, max.1 as i32) as u32,
        );
        if next == self.pan {
            return Act::Ignored;
        }
        self.pan = next;
        Act::Redraw
    }

    /// Show the Open panel on the current picture's folder (or /Pictures).
    fn choose(&mut self) -> Act {
        let mut dir = [0u8; 256];
        let n = if self.path_len > 0 {
            let path = &self.path[..self.path_len];
            let parent = storage::parent(path);
            dir[..parent.len()].copy_from_slice(parent);
            parent.len()
        } else {
            dir[..9].copy_from_slice(b"/Pictures");
            9
        };
        self.chooser.start(Mode::Open, &dir[..n], b"");
        Act::Redraw
    }

    fn chooser_done(&mut self, outcome: Outcome) -> Act {
        if outcome == Outcome::Chosen {
            let mut path = [0u8; 256];
            let chosen = self.chooser.chosen();
            path[..chosen.len()].copy_from_slice(chosen);
            self.open_path(&path[..chosen.len()]);
        }
        Act::Redraw
    }

    pub fn key(&mut self, key: Key) -> Act {
        if self.chooser.active {
            let outcome = self.chooser.key(key);
            return self.chooser_done(outcome);
        }
        match key {
            Key::Open | Key::Char(b'o') | Key::Char(b'O') => self.choose(),
            Key::Char(b'f') | Key::Char(b'F') => self.zoom(true),
            Key::Char(b'1') => self.zoom(false),
            Key::Char(b'w') | Key::Char(b'W') => self.wallpaper_act(),
            Key::Left => self.pan_by(-48, 0),
            Key::Right => self.pan_by(48, 0),
            Key::Up => self.pan_by(0, -48),
            Key::Down => self.pan_by(0, 48),
            _ => Act::Ignored,
        }
    }

    fn zoom(&mut self, fit: bool) -> Act {
        if self.fit == fit {
            return Act::Ignored;
        }
        self.fit = fit;
        self.pan = (0, 0);
        Act::Redraw
    }

    fn wallpaper_act(&self) -> Act {
        if self.loaded() {
            Act::SetWallpaper
        } else {
            Act::Ignored
        }
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Act {
        if self.chooser.active {
            let outcome = self.chooser.click(c, x, y);
            return self.chooser_done(outcome);
        }
        if Self::button(c, 3).contains(x, y) {
            return self.choose();
        }
        if Self::button(c, 0).contains(x, y) {
            self.zoom(true)
        } else if Self::button(c, 1).contains(x, y) {
            self.zoom(false)
        } else if Self::button(c, 2).contains(x, y) {
            self.wallpaper_act()
        } else {
            Act::Ignored
        }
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
        painter.fill(Rect::new(c.x, c.y + BAR - 1, c.w, 1), LINE);
        for (i, label) in [b"Fit".as_slice(), b"1:1", b"Set as Wallpaper", b"Open"].iter().enumerate() {
            let on = (i == 0 && self.fit) || (i == 1 && !self.fit);
            let face = if on { style.select } else { FACE_TOP };
            let ink = if on { style.select_ink } else if i == 2 && !self.loaded() { mix(INK, FACE_TOP, 140) } else { INK };
            painter.button(Self::button(c, i), label, face, ink, on);
        }

        // The canvas: a dark, faintly checkered stage.
        let area = Self::canvas(c);
        let clip = painter.clip.intersect(area);
        let mut row = [Color(0, 0, 0); 256];
        let place = self.placement(area);
        let image = self.image();
        for y in clip.y..clip.bottom() {
            let mut x = clip.x;
            while x < clip.right() {
                let n = (clip.right() - x).min(256);
                for i in 0..n {
                    let (px, py) = (x + i, y);
                    let (dx, dy) = (px as i64 - place.0, py as i64 - place.1);
                    row[i as usize] = if self.loaded() && dx >= 0 && dy >= 0 && dx < place.2 as i64 && dy < place.3 as i64 {
                        let sx = (dx as u64 * self.size.0 as u64 / place.2 as u64) as u32;
                        let sy = (dy as u64 * self.size.1 as u64 / place.3 as u64) as u32;
                        let at = ((sy * self.size.0 + sx) * 3) as usize;
                        Color(image[at], image[at + 1], image[at + 2])
                    } else if ((px / 12) + (py / 12)) % 2 == 0 {
                        Color(40, 40, 46)
                    } else {
                        Color(46, 46, 52)
                    };
                }
                painter.pixels(x, y, &row[..n as usize]);
                x += n;
            }
        }
        if !self.loaded() {
            let text = self.message.as_bytes();
            let at = super::canvas::centred(area, text, &SMALL);
            painter.text(at, text, &SMALL, 1, Color(214, 214, 222), Color(43, 43, 49));
        }

        // Status: name, size, format, zoom.
        let status = Rect::new(c.x, c.bottom().saturating_sub(STATUS), c.w, STATUS);
        painter.gradient(status, FACE_TOP, FACE_BOTTOM);
        painter.fill(Rect::new(c.x, status.y, c.w, 1), SHEEN);
        let mut line = crate::console::Line::format(crate::console::Tone::Text, format_args!(""));
        if self.loaded() {
            let name = self.path().rsplit(|&b| b == b'/').next().unwrap_or(b"");
            let name = core::str::from_utf8(name).unwrap_or("picture");
            let kind = match self.kind {
                Some(Kind::Png) => "PNG",
                Some(Kind::Jpeg) => "JPEG",
                _ => "PPM",
            };
            let percent = place.2 as u64 * 100 / self.original.0.max(1) as u64;
            line = crate::console::Line::format(
                crate::console::Tone::Text,
                format_args!("{name}   {} x {}   {kind}   {percent}%", self.original.0, self.original.1),
            );
        } else if !self.message.is_empty() && self.path_len > 0 {
            line = crate::console::Line::format(crate::console::Tone::Text, format_args!("Could not open this file"));
        }
        let text = line.bytes();
        painter.text(Rect::new(c.x + 8, status.y + 3, c.w.saturating_sub(16), SMALL.h), text, &SMALL, 1, INK, mix(FACE_TOP, FACE_BOTTOM, 128));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    #[test]
    fn decodes_png_and_ppm_and_reduces_big_pictures() {
        let mut scratch = vec![0u8; SCRATCH_MAX];
        let mut image = vec![0u8; PIXELS];
        let png = include_bytes!("../codec/testdata/rgb.png");
        let (size, original, kind) = decode(png, &mut scratch, &mut image).unwrap();
        assert_eq!((size, original, kind), ((37, 23), (37, 23), Kind::Png));
        assert_eq!(&image[(5 * 37 + 9) * 3..][..3], &[63, 55, 45]);
        // A 2050 x 4 PPM is reduced by 3 to 684 x 2.
        let mut ppm = b"P6\n# made by a test\n2050 4\n255\n".to_vec();
        for y in 0..4u32 {
            for x in 0..2050u32 {
                ppm.extend_from_slice(&[(x % 256) as u8, y as u8, 7]);
            }
        }
        let (size, original, kind) = decode(&ppm, &mut scratch, &mut image).unwrap();
        assert_eq!((size, original, kind), ((684, 2), (2050, 4), Kind::Ppm));
        assert_eq!(&image[(684 + 2) * 3..][..3], &[6, 3, 7]);
        let jpg = include_bytes!("../codec/testdata/q420.jpg");
        let (size, original, kind) = decode(jpg, &mut scratch, &mut image).unwrap();
        assert_eq!((size, original, kind), ((37, 29), (37, 29), Kind::Jpeg));
        let progressive = include_bytes!("../codec/testdata/progressive.jpg");
        assert_eq!(decode(progressive, &mut scratch, &mut image).err(), Some("Progressive JPEGs are not supported yet."));
        assert!(decode(b"GIF89a", &mut scratch, &mut image).is_err());
        assert!(decode(&ppm[..40], &mut scratch, &mut image).is_err());
    }

    #[test]
    fn opens_a_sample_picture_from_the_disk_and_sets_it_as_wallpaper() {
        // One test, not two: the Viewer's picture buffers are shared statics,
        // so parallel test threads opening files would trample each other.
        let mut viewer = Viewer::new();
        viewer.open_path(b"/Pictures/High Tatras (JPEG).jpg");
        assert!(viewer.loaded(), "{}", viewer.message);
        assert_eq!(viewer.size(), (640, 480));
        assert_eq!(viewer.kind, Some(Kind::Jpeg));
        // Ctrl+O opens the shared chooser on the picture's folder.
        assert_eq!(viewer.key(Key::Open), Act::Redraw);
        assert!(viewer.chooser.active);
        assert_eq!(viewer.chooser.dir(), b"/Pictures");
        viewer.key(Key::Char(b'o'));
        assert_eq!(viewer.chooser.selected(), Some(&b"Orion Nebula.png"[..]));
        assert_eq!(viewer.key(Key::Enter), Act::Redraw);
        assert!(!viewer.chooser.active);
        assert_eq!(viewer.path(), b"/Pictures/Orion Nebula.png");
        assert!(viewer.loaded(), "{}", viewer.message);
        assert_eq!(viewer.kind, Some(Kind::Png));
        viewer.open_path(b"/Pictures/High Tatras.png");
        assert!(viewer.loaded(), "{}", viewer.message);
        assert_eq!(viewer.size(), (800, 600));
        let c = Rect::new(0, 0, 640, 480);
        assert_eq!(viewer.key(Key::Char(b'1')), Act::Redraw);
        assert_eq!(viewer.key(Key::Right), Act::Redraw);
        assert_eq!(viewer.click(c, Viewer::button(c, 0).x + 2, Viewer::button(c, 0).y + 2), Act::Redraw);
        assert!(viewer.fit);
        assert_eq!(viewer.click(c, Viewer::button(c, 2).x + 2, Viewer::button(c, 2).y + 2), Act::SetWallpaper);
        assert!(viewer.set_wallpaper());
        let photo = wallpaper().unwrap();
        assert_eq!((photo.width(), photo.height()), (800, 600));
        let mut back = Viewer::new();
        assert!(back.restore_wallpaper());
        viewer.open_path(b"/Documents/To do.md");
        assert!(!viewer.loaded());
    }
}
