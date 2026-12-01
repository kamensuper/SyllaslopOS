//! PNG decoding (non-interlaced; every colour type and bit depth). The
//! compressed IDAT stream is inflated straight from the chunks into a
//! caller-provided scratch buffer, unfiltered in place, and handed out a
//! pixel at a time as RGBA.
use super::inflate::{self, Source};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotPng,
    /// IHDR is missing or describes something PNG does not allow.
    BadHeader,
    /// Adam7 interlacing, which this decoder does not implement.
    Interlaced,
    /// A palette image without a PLTE chunk, or an index outside it.
    BadPalette,
    /// A row filter type above 4.
    BadFilter,
    /// The scratch buffer is smaller than `Info::scratch_len`.
    TooLarge,
    Inflate(inflate::Error),
    /// The image data ended early.
    Short,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub depth: u8,
    pub kind: u8,
    interlace: u8,
}

impl Info {
    fn channels(&self) -> usize {
        match self.kind {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    fn stride(&self) -> usize {
        (self.width as usize * self.channels() * self.depth as usize).div_ceil(8)
    }

    /// Bytes of scratch `decode` needs: every row plus its filter byte.
    pub fn scratch_len(&self) -> usize {
        self.height as usize * (1 + self.stride())
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// The chunks after the signature: (type, data).
fn chunks(data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 8;
    core::iter::from_fn(move || {
        let len = be32(data.get(at..at + 4)?) as usize;
        let kind = data.get(at + 4..at + 8)?;
        let body = data.get(at + 8..at + 8 + len)?;
        at += 12 + len;
        Some((kind, body))
    })
}

pub fn info(data: &[u8]) -> Result<Info, Error> {
    if data.get(..8) != Some(b"\x89PNG\r\n\x1a\n".as_slice()) {
        return Err(Error::NotPng);
    }
    let (kind, h) = chunks(data).next().ok_or(Error::BadHeader)?;
    if kind != b"IHDR" || h.len() < 13 {
        return Err(Error::BadHeader);
    }
    let info = Info { width: be32(h), height: be32(&h[4..]), depth: h[8], kind: h[9], interlace: h[12] };
    let depth_ok = match info.kind {
        0 => matches!(info.depth, 1 | 2 | 4 | 8 | 16),
        3 => matches!(info.depth, 1 | 2 | 4 | 8),
        2 | 4 | 6 => matches!(info.depth, 8 | 16),
        _ => false,
    };
    if !depth_ok || info.width == 0 || info.height == 0 || info.width > 16384 || info.height > 16384 || h[10] != 0 || h[11] != 0 {
        return Err(Error::BadHeader);
    }
    Ok(info)
}

/// The IDAT chunks, read as one stream.
struct Idat<'a> {
    data: &'a [u8],
    at: usize,
    left: usize,
    done: bool,
}

impl Source for Idat<'_> {
    fn byte(&mut self) -> Option<u8> {
        while self.left == 0 {
            if self.done {
                return None;
            }
            // Skip the CRC of the chunk just finished, then find the next IDAT.
            loop {
                let len = be32(self.data.get(self.at..self.at + 4)?) as usize;
                let kind = self.data.get(self.at + 4..self.at + 8)?;
                if kind == b"IDAT" {
                    self.left = len;
                    self.at += 8;
                    break;
                }
                if kind == b"IEND" {
                    self.done = true;
                    return None;
                }
                self.at += 12 + len;
            }
            if self.left == 0 {
                self.at += 4;
            }
        }
        let b = *self.data.get(self.at)?;
        self.at += 1;
        self.left -= 1;
        if self.left == 0 {
            self.at += 4;
        }
        Some(b)
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Decode `data`, calling `put(x, y, [r, g, b, a])` for every pixel.
pub fn decode(data: &[u8], scratch: &mut [u8], mut put: impl FnMut(u32, u32, [u8; 4])) -> Result<Info, Error> {
    let info = info(data)?;
    if info.interlace != 0 {
        return Err(Error::Interlaced);
    }
    let need = info.scratch_len();
    if scratch.len() < need {
        return Err(Error::TooLarge);
    }
    let (mut palette, mut alpha): (&[u8], &[u8]) = (&[], &[]);
    let mut first_idat = 8;
    let mut at = 8;
    for (kind, body) in chunks(data) {
        match kind {
            b"PLTE" => palette = body,
            b"tRNS" => alpha = body,
            b"IDAT" => {
                first_idat = at;
                break;
            }
            _ => {}
        }
        at += 12 + body.len();
    }
    if info.kind == 3 && palette.is_empty() {
        return Err(Error::BadPalette);
    }
    let mut idat = Idat { data, at: first_idat, left: 0, done: false };
    let n = inflate::zlib(&mut idat, &mut scratch[..need]).map_err(Error::Inflate)?;
    if n < need {
        return Err(Error::Short);
    }

    let stride = info.stride();
    let bpp = (info.channels() * info.depth as usize).div_ceil(8);
    for y in 0..info.height as usize {
        let row = y * (stride + 1);
        let filter = scratch[row];
        if filter > 4 {
            return Err(Error::BadFilter);
        }
        for i in 0..stride {
            let a = if i >= bpp { scratch[row + 1 + i - bpp] } else { 0 };
            let b = if y > 0 { scratch[row - stride - 1 + 1 + i] } else { 0 };
            let c = if y > 0 && i >= bpp { scratch[row - stride - 1 + 1 + i - bpp] } else { 0 };
            let x = &mut scratch[row + 1 + i];
            *x = match filter {
                1 => x.wrapping_add(a),
                2 => x.wrapping_add(b),
                3 => x.wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => x.wrapping_add(paeth(a, b, c)),
                _ => *x,
            };
        }
        let line = &scratch[row + 1..row + 1 + stride];
        for x in 0..info.width as usize {
            let sample = |channel: usize| -> u16 {
                let d = info.depth as usize;
                if d == 16 {
                    let i = (x * info.channels() + channel) * 2;
                    return line[i] as u16;
                }
                let bit = (x * info.channels() + channel) * d;
                let v = (line[bit / 8] >> (8 - d - bit % 8)) & ((1u16 << d) - 1) as u8;
                v as u16
            };
            let scale = |v: u16| -> u8 {
                match info.depth {
                    1 => (v * 255) as u8,
                    2 => (v * 85) as u8,
                    4 => (v * 17) as u8,
                    _ => v as u8,
                }
            };
            let pixel = match info.kind {
                0 => {
                    let g = scale(sample(0));
                    [g, g, g, 255]
                }
                2 => [sample(0) as u8, sample(1) as u8, sample(2) as u8, 255],
                3 => {
                    let i = sample(0) as usize;
                    let rgb = palette.get(i * 3..i * 3 + 3).ok_or(Error::BadPalette)?;
                    [rgb[0], rgb[1], rgb[2], alpha.get(i).copied().unwrap_or(255)]
                }
                4 => {
                    let g = sample(0) as u8;
                    [g, g, g, sample(1) as u8]
                }
                _ => [sample(0) as u8, sample(1) as u8, sample(2) as u8, sample(3) as u8],
            };
            put(x as u32, y as u32, pixel);
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    fn run(data: &[u8]) -> (Info, std::vec::Vec<[u8; 4]>) {
        let info = info(data).unwrap();
        let mut scratch = vec![0u8; info.scratch_len()];
        let mut px = vec![[0u8; 4]; (info.width * info.height) as usize];
        decode(data, &mut scratch, |x, y, p| px[(y * info.width + x) as usize] = p).unwrap();
        (info, px)
    }

    #[test]
    fn decodes_rgba_rgb_palette_and_gray_images() {
        let (i, px) = run(include_bytes!("testdata/rgba.png"));
        assert_eq!((i.width, i.height, i.kind), (37, 23, 6));
        for y in 0..23u32 {
            for x in 0..37u32 {
                let want = [(x * 7) as u8, (y * 11) as u8, ((x * y) % 256) as u8, (255 - x * 3) as u8];
                assert_eq!(px[(y * 37 + x) as usize], want, "rgba {x},{y}");
            }
        }
        let (i, px) = run(include_bytes!("testdata/rgb.png"));
        assert_eq!(i.kind, 2);
        assert_eq!(px[(5 * 37 + 9) as usize], [63, 55, 45, 255]);
        let (i, px) = run(include_bytes!("testdata/pal4.png"));
        assert_eq!((i.kind, i.depth, i.width), (3, 4, 19));
        for y in 0..13u32 {
            for x in 0..19u32 {
                let v = (((x + y) % 16) * 16) as u8;
                assert_eq!(px[(y * 19 + x) as usize], [v, v, v, 255], "pal {x},{y}");
            }
        }
        let (i, px) = run(include_bytes!("testdata/gray.png"));
        assert_eq!((i.kind, i.width, i.height), (0, 9, 6));
        let g = ((4 * 28 + 3 * 3) % 256) as u8;
        assert_eq!(px[3 * 9 + 4], [g, g, g, 255]);
    }

    #[test]
    fn rejects_bad_input_without_panicking() {
        let good = include_bytes!("testdata/rgba.png");
        assert_eq!(info(b"GIF89a"), Err(Error::NotPng));
        let mut small = [0u8; 16];
        assert_eq!(decode(good, &mut small, |_, _, _| {}), Err(Error::TooLarge));
        // Truncate inside the image data.
        let cut = &good[..good.len() / 2];
        let mut scratch = vec![0u8; info(good).unwrap().scratch_len()];
        assert!(decode(cut, &mut scratch, |_, _, _| {}).is_err());
        // Flip a byte inside the compressed data: an error, never a panic.
        for i in 50..good.len() - 12 {
            let mut bad = good.to_vec();
            bad[i] ^= 0x5a;
            let _ = decode(&bad, &mut scratch, |_, _, _| {});
        }
    }

    #[test]
    fn inflates_a_dynamic_huffman_stream() {
        let z = include_bytes!("testdata/dynamic.z");
        let mut out = vec![0u8; 600];
        let n = inflate::zlib(&mut inflate::Slice::new(z), &mut out).unwrap();
        let mut want = std::vec::Vec::new();
        for _ in 0..20 {
            want.extend_from_slice(b"SyllaslopOS ");
        }
        want.extend(0..=255u8);
        assert_eq!(&out[..n], &want[..]);
    }
}
