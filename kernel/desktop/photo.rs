//! Photographic wallpapers. `tools/bake-wallpapers.py` turns each source
//! photo into a 1024x768, 256-colour image (see docs/ASSETS.md), so drawing
//! one is a palette lookup per pixel and nothing is decoded at boot.
use super::canvas::Painter;
use crate::graphics::{mix, Color, Rect};

#[derive(Clone, Copy)]
pub struct Photo {
    data: &'static [u8],
    /// Plain RGB pixels of this size (a picture from the disk), instead
    /// of a baked 256-colour wallpaper.
    rgb: Option<(u32, u32)>,
}

pub static ORION: Photo = Photo { data: include_bytes!("assets/wall-orion.bin"), rgb: None };
pub static TATRA: Photo = Photo { data: include_bytes!("assets/wall-tatra.bin"), rgb: None };
pub static BOUNDARY: Photo = Photo { data: include_bytes!("assets/wall-boundary.bin"), rgb: None };

/// How a photo meets a screen of another shape or size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scale {
    /// Cover the screen, cropping the overflow evenly.
    Fill,
    /// Show the whole photo, with bars of its darkest tone.
    Fit,
    /// Cover the screen exactly, ignoring the photo's shape.
    Stretch,
    /// Actual size, centred.
    Center,
    /// Actual size, repeated from the top left.
    Tile,
}

impl Scale {
    pub const ALL: [Self; 5] = [Self::Fill, Self::Fit, Self::Stretch, Self::Center, Self::Tile];

    pub fn name(self) -> &'static str {
        match self {
            Self::Fill => "Fill",
            Self::Fit => "Fit",
            Self::Stretch => "Stretch",
            Self::Center => "Center",
            Self::Tile => "Tile",
        }
    }

    pub fn of(index: u8) -> Self {
        Self::ALL[index as usize % Self::ALL.len()]
    }
}

/// Where the photo lands: destination origin and size on screen, and the
/// source window it shows. Signed, because Center may overhang the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mapping {
    pub dx: i32,
    pub dy: i32,
    pub dw: u32,
    pub dh: u32,
    pub sx: u32,
    pub sy: u32,
    pub sw: u32,
    pub sh: u32,
    pub tile: bool,
}

impl Photo {
    pub fn rgb(data: &'static [u8], w: u32, h: u32) -> Self {
        Self { data, rgb: Some((w, h)) }
    }

    pub fn width(&self) -> u32 {
        if let Some((w, _)) = self.rgb {
            return w;
        }
        u16::from_le_bytes([self.data[4], self.data[5]]) as u32
    }

    pub fn height(&self) -> u32 {
        if let Some((_, h)) = self.rgb {
            return h;
        }
        u16::from_le_bytes([self.data[6], self.data[7]]) as u32
    }

    fn entry(&self, index: u8) -> Color {
        let p = 8 + 3 * index as usize;
        Color(self.data[p], self.data[p + 1], self.data[p + 2])
    }

    /// The pixel at (x, y) of the photo itself (clamped to its edges).
    pub fn pixel(&self, x: u32, y: u32) -> Color {
        let (w, h) = (self.width(), self.height());
        let (x, y) = (x.min(w - 1), y.min(h - 1));
        if self.rgb.is_some() {
            let i = ((y * w + x) * 3) as usize;
            return Color(self.data[i], self.data[i + 1], self.data[i + 2]);
        }
        self.entry(self.data[8 + 768 + (y * w + x) as usize])
    }

    /// The tone behind letterbox bars: the photo's corners, darkened.
    pub fn matte(&self) -> Color {
        let (w, h) = (self.width() - 1, self.height() - 1);
        let a = mix(self.pixel(0, 0), self.pixel(w, 0), 128);
        let b = mix(self.pixel(0, h), self.pixel(w, h), 128);
        mix(mix(a, b, 128), Color(0, 0, 0), 120)
    }

    pub fn mapping(&self, area: Rect, scale: Scale) -> Mapping {
        let (iw, ih) = (self.width(), self.height());
        let (aw, ah) = (area.w.max(1), area.h.max(1));
        let wide = aw as u64 * ih as u64 >= ah as u64 * iw as u64;
        let full = Mapping { dx: area.x as i32, dy: area.y as i32, dw: aw, dh: ah, sx: 0, sy: 0, sw: iw, sh: ih, tile: false };
        match scale {
            Scale::Stretch => full,
            Scale::Fill => {
                if wide {
                    let sh = ((iw as u64 * ah as u64) / aw as u64).max(1) as u32;
                    Mapping { sy: (ih - sh.min(ih)) / 2, sh: sh.min(ih), ..full }
                } else {
                    let sw = ((ih as u64 * aw as u64) / ah as u64).max(1) as u32;
                    Mapping { sx: (iw - sw.min(iw)) / 2, sw: sw.min(iw), ..full }
                }
            }
            Scale::Fit => {
                let (dw, dh) = if wide {
                    (((iw as u64 * ah as u64) / ih as u64).max(1) as u32, ah)
                } else {
                    (aw, ((ih as u64 * aw as u64) / iw as u64).max(1) as u32)
                };
                Mapping { dx: area.x as i32 + ((aw - dw) / 2) as i32, dy: area.y as i32 + ((ah - dh) / 2) as i32, dw, dh, ..full }
            }
            Scale::Center => Mapping {
                dx: area.x as i32 + (aw as i32 - iw as i32) / 2,
                dy: area.y as i32 + (ah as i32 - ih as i32) / 2,
                dw: iw,
                dh: ih,
                ..full
            },
            Scale::Tile => Mapping { dw: iw, dh: ih, tile: true, ..full },
        }
    }

    /// The colour at screen point (x, y) under `map`, or None in a bar.
    pub fn at(&self, map: &Mapping, x: u32, y: u32) -> Option<Color> {
        let (rx, ry) = (x as i64 - map.dx as i64, y as i64 - map.dy as i64);
        if map.tile {
            return Some(self.pixel((rx.rem_euclid(map.dw as i64)) as u32, (ry.rem_euclid(map.dh as i64)) as u32));
        }
        if rx < 0 || ry < 0 || rx >= map.dw as i64 || ry >= map.dh as i64 {
            return None;
        }
        let sx = map.sx as u64 + rx as u64 * map.sw as u64 / map.dw as u64;
        let sy = map.sy as u64 + ry as u64 * map.sh as u64 / map.dh as u64;
        Some(self.pixel(sx as u32, sy as u32))
    }

    /// An average of row `y` (16 samples), for text and icons that blend
    /// their edges against the backdrop.
    pub fn row_tone(&self, map: &Mapping, area: Rect, y: u32) -> Color {
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        for i in 0..16 {
            let x = area.x + area.w * (2 * i + 1) / 32;
            let c = self.at(map, x, y).unwrap_or_else(|| self.matte());
            r += c.0 as u32;
            g += c.1 as u32;
            b += c.2 as u32;
        }
        Color((r / 16) as u8, (g / 16) as u8, (b / 16) as u8)
    }

    /// Paint the rows `top..bottom` of `area` that fall inside the clip.
    pub fn paint(&self, painter: &mut Painter<'_>, area: Rect, scale: Scale, top: u32, bottom: u32) {
        let map = self.mapping(area, scale);
        let matte = self.matte();
        let clip = painter.clip.intersect(area);
        let y0 = clip.y.max(top);
        let y1 = clip.bottom().min(bottom);
        if clip.is_empty() || y0 >= y1 {
            return;
        }
        let mut row = [Color(0, 0, 0); 256];
        // Fast path: 1:1 unscaled 256-colour baked wallpaper (zero divides per pixel).
        if self.rgb.is_none()
            && !map.tile
            && map.dw == map.sw
            && map.dh == map.sh
            && clip.x as i32 >= map.dx
            && clip.right() as i32 <= map.dx + map.dw as i32
            && y0 as i32 >= map.dy
            && y1 as i32 <= map.dy + map.dh as i32
        {
            let mut pal = [Color(0, 0, 0); 256];
            for (i, c) in pal.iter_mut().enumerate() {
                let p = 8 + i * 3;
                *c = Color(self.data[p], self.data[p + 1], self.data[p + 2]);
            }
            let iw = self.width() as usize;
            let pixels = &self.data[8 + 768..];
            for y in y0..y1 {
                let sy = (map.sy as i32 + (y as i32 - map.dy)) as usize;
                let row_base = sy * iw;
                let mut x = clip.x;
                while x < clip.right() {
                    let n = (clip.right() - x).min(row.len() as u32) as usize;
                    let sx = (map.sx as i32 + (x as i32 - map.dx)) as usize;
                    let src = &pixels[row_base + sx..row_base + sx + n];
                    for (out, &idx) in row[..n].iter_mut().zip(src) {
                        *out = pal[idx as usize];
                    }
                    painter.pixels(x, y, &row[..n]);
                    x += n as u32;
                }
            }
            return;
        }
        for y in y0..y1 {
            let mut x = clip.x;
            while x < clip.right() {
                let n = (clip.right() - x).min(row.len() as u32);
                for i in 0..n {
                    row[i as usize] = self.at(&map, x + i, y).unwrap_or(matte);
                }
                painter.pixels(x, y, &row[..n as usize]);
                x += n;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_wallpapers_are_well_formed() {
        for photo in [&ORION, &TATRA, &BOUNDARY] {
            assert_eq!(&photo.data[..4], b"SWP1");
            assert_eq!((photo.width(), photo.height()), (1024, 768));
            assert_eq!(photo.data.len(), 8 + 768 + 1024 * 768);
        }
    }

    #[test]
    fn every_scale_covers_or_letterboxes_sensibly() {
        for area in [Rect::new(0, 0, 640, 480), Rect::new(0, 0, 800, 600), Rect::new(0, 0, 1024, 768), Rect::new(0, 0, 1280, 720)] {
            for scale in Scale::ALL {
                let map = ORION.mapping(area, scale);
                assert!(map.sx + map.sw <= 1024 && map.sy + map.sh <= 768, "{scale:?} {area:?}");
                // Fill, Stretch and Tile leave no bars; Fit leaves bars only on one axis.
                let corner = ORION.at(&map, area.x, area.y);
                let centre = ORION.at(&map, area.x + area.w / 2, area.y + area.h / 2);
                assert!(centre.is_some(), "{scale:?} {area:?}");
                if matches!(scale, Scale::Fill | Scale::Stretch | Scale::Tile) {
                    assert!(corner.is_some(), "{scale:?} {area:?}");
                }
            }
        }
        // Fill on a 16:9 screen crops the top and bottom, keeping the middle.
        let map = TATRA.mapping(Rect::new(0, 0, 1280, 720), Scale::Fill);
        assert_eq!((map.sw, map.sh, map.sy), (1024, 576, 96));
        // Fit on 16:9 leaves bars at the sides.
        let map = TATRA.mapping(Rect::new(0, 0, 1280, 720), Scale::Fit);
        assert_eq!((map.dw, map.dh, map.dx), (960, 720, 160));
        assert_eq!(TATRA.at(&map, 10, 300), None);
    }
}
