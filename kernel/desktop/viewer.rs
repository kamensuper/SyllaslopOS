//! Picture decoding for the desktop: PNG, baseline JPEG and binary PPM.
//! The Image Viewer itself is the ring-3 program /bin/view; the kernel
//! keeps the decoder for the wallpaper (set by /bin/view through the
//! WALLPAPER call, or restored at boot) and lends its buffers to Wander.
use super::photo::Photo;
use crate::codec::{jpeg, png};
use crate::storage;

/// The largest picture kept in memory; bigger ones are reduced to fit.
pub const MAX_W: u32 = 1024;
pub const MAX_H: u32 = 768;
const FILE_MAX: usize = 4 << 20;
const SCRATCH_MAX: usize = 6 << 20;
pub const PIXELS: usize = (MAX_W * MAX_H * 3) as usize;
/// Where the wallpaper picture's path is remembered for the next boot.
pub const WALL_PATH: &[u8] = b"/Settings/wallpaper.txt";

struct Buffers {
    file: [u8; FILE_MAX],
    scratch: [u8; SCRATCH_MAX],
    wall: [u8; PIXELS],
    wall_size: (u32, u32),
}

static mut BUFFERS: Buffers = Buffers {
    file: [0; FILE_MAX],
    scratch: [0; SCRATCH_MAX],
    wall: [0; PIXELS],
    wall_size: (0, 0),
};

fn buffers() -> &'static mut Buffers {
    // SAFETY: the desktop runs on one core with no re-entry into the
    // decoder; nothing else touches these buffers.
    unsafe { &mut *core::ptr::addr_of_mut!(BUFFERS) }
}

/// The file and decode buffers, lent to Wander for page images.
/// Only one decode runs at a time on the single desktop thread.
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
pub enum Kind {
    Png,
    Ppm,
    Jpeg,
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

/// Decode the picture at `path` into the wallpaper buffer. On failure the
/// wallpaper is left empty (the desktop falls back to its own).
fn load_wallpaper(path: &[u8]) -> Result<(), &'static str> {
    let b = buffers();
    let read = storage::with_fs(|fs| {
        let entry = fs.open(path).map_err(|e| e.message())?;
        if entry.dir {
            return Err("That is a folder.");
        }
        if entry.size as usize > FILE_MAX {
            return Err("This file is larger than the 4 MiB limit.");
        }
        fs.read(&entry, 0, &mut b.file[..entry.size as usize]).map_err(|e| e.message())
    });
    let len = match read {
        Some(Ok(n)) => n,
        Some(Err(e)) => return Err(e),
        None => return Err("There is no disk to read pictures from."),
    };
    b.wall_size = (0, 0);
    let (size, _, _) = decode(&b.file[..len], &mut b.scratch, &mut b.wall)?;
    b.wall_size = size;
    Ok(())
}

/// Make the picture at `path` the wallpaper and remember it for next boot.
pub fn set_wallpaper(path: &[u8]) -> Result<(), &'static str> {
    load_wallpaper(path)?;
    storage::with_fs(|fs| {
        let settings = match fs.open(b"/Settings") {
            Ok(e) => e,
            Err(_) => fs.mkdir(fs.root, b"Settings").ok()?,
        };
        fs.write_file(settings.cluster, b"wallpaper.txt", path).ok()
    });
    Ok(())
}

/// At startup: load the remembered wallpaper picture, if there is one.
pub fn restore_wallpaper() -> bool {
    let mut path = [0u8; 256];
    let n = storage::with_fs(|fs| {
        let entry = fs.open(WALL_PATH).ok()?;
        fs.read(&entry, 0, &mut path).ok()
    })
    .flatten()
    .unwrap_or(0);
    n > 0 && load_wallpaper(&path[..n]).is_ok()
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
    fn sets_and_restores_a_picture_wallpaper() {
        // One test: the buffers are shared statics.
        set_wallpaper(b"/Pictures/High Tatras.png").unwrap();
        let photo = wallpaper().unwrap();
        assert_eq!((photo.width(), photo.height()), (800, 600));
        assert!(restore_wallpaper());
        assert_eq!(wallpaper().unwrap().width(), 800);
        assert!(set_wallpaper(b"/Documents/To do.md").is_err());
        assert!(wallpaper().is_none());
        assert!(set_wallpaper(b"/Pictures").is_err());
    }
}
