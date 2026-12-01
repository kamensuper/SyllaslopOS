//! Baseline JPEG decoding (SOF0/SOF1, Huffman-coded, 8-bit samples):
//! grayscale or YCbCr with any baseline chroma subsampling, and restart
//! markers. Progressive, arithmetic-coded, lossless, 12-bit and CMYK files
//! are refused with an error. The image is decoded one MCU at a time and
//! handed out a pixel at a time as RGBA, so no allocator or large scratch
//! buffer is needed. Chroma is upsampled by replication (libjpeg smooths
//! it), so colour edges can differ slightly from other decoders.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotJpeg,
    /// Progressive JPEG, which this decoder does not implement.
    Progressive,
    /// Arithmetic coding, lossless, 12-bit, CMYK, separate colour scans or
    /// a height given later in a DNL marker.
    Unsupported,
    /// A quantisation or Huffman table is missing or malformed.
    BadTable,
    /// The frame header is missing or malformed.
    BadHeader,
    /// The compressed data does not decode.
    Corrupt,
    /// The file ended early.
    Short,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub components: u8,
}

/// Natural (row-major) position of the n-th coefficient in zigzag order.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47,
    55, 62, 63,
];

/// IDCT basis, `c(u)/2 * cos((2x+1)u*pi/16)` scaled by 2^12, indexed [x][u].
const BASIS: [[i32; 8]; 8] = [
    [1448, 2009, 1892, 1703, 1448, 1138, 784, 400],
    [1448, 1703, 784, -400, -1448, -2009, -1892, -1138],
    [1448, 1138, -784, -2009, -1448, 400, 1892, 1703],
    [1448, 400, -1892, -1138, 1448, 1703, -784, -2009],
    [1448, -400, -1892, 1138, 1448, -1703, -784, 2009],
    [1448, -1138, -784, 2009, -1448, -400, 1892, -1703],
    [1448, -1703, 784, 400, -1448, 2009, -1892, 1138],
    [1448, -2009, 1892, -1703, 1448, -1138, 784, -400],
];

fn be16(b: &[u8]) -> usize {
    (b[0] as usize) << 8 | b[1] as usize
}

/// Markers from SOI onward: (marker, segment body). Stops at SOS, whose
/// body is followed by entropy-coded data rather than another marker.
struct Segments<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Segments<'a> {
    fn new(data: &'a [u8]) -> Result<Self, Error> {
        if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
            return Err(Error::NotJpeg);
        }
        Ok(Self { data, at: 2 })
    }

    fn next(&mut self) -> Result<(u8, &'a [u8]), Error> {
        let d = self.data;
        // Skip anything that is not a marker (some writers leave junk) and fill bytes.
        while self.at < d.len() && d[self.at] != 0xFF {
            self.at += 1;
        }
        while self.at < d.len() && d[self.at] == 0xFF {
            self.at += 1;
        }
        let marker = *d.get(self.at).ok_or(Error::Short)?;
        self.at += 1;
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            return Ok((marker, &[]));
        }
        let len = be16(d.get(self.at..self.at + 2).ok_or(Error::Short)?);
        if len < 2 {
            return Err(Error::Corrupt);
        }
        let body = d.get(self.at + 2..self.at + len).ok_or(Error::Short)?;
        self.at += len;
        Ok((marker, body))
    }
}

fn frame_kind(marker: u8) -> Option<Result<(), Error>> {
    match marker {
        0xC0 | 0xC1 => Some(Ok(())),
        0xC2 | 0xC6 | 0xCA | 0xCE => Some(Err(Error::Progressive)),
        0xC3 | 0xC5 | 0xC7 | 0xC9 | 0xCB | 0xCD | 0xCF => Some(Err(Error::Unsupported)),
        _ => None,
    }
}

pub fn info(data: &[u8]) -> Result<Info, Error> {
    let mut segments = Segments::new(data)?;
    loop {
        let (marker, body) = segments.next()?;
        if let Some(kind) = frame_kind(marker) {
            kind?;
            return Ok(Frame::parse(body)?.info());
        }
        if marker == 0xDA || marker == 0xD9 {
            return Err(Error::BadHeader);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Component {
    id: u8,
    h: usize,
    v: usize,
    table: usize,
}

struct Frame {
    width: usize,
    height: usize,
    count: usize,
    comps: [Component; 3],
    hmax: usize,
    vmax: usize,
}

impl Frame {
    fn parse(b: &[u8]) -> Result<Self, Error> {
        if b.len() < 6 {
            return Err(Error::BadHeader);
        }
        if b[0] != 8 {
            return Err(Error::Unsupported);
        }
        let (height, width, count) = (be16(&b[1..]), be16(&b[3..]), b[5] as usize);
        if height == 0 {
            return Err(Error::Unsupported);
        }
        if width == 0 || b.len() < 6 + 3 * count {
            return Err(Error::BadHeader);
        }
        if count != 1 && count != 3 {
            return Err(Error::Unsupported);
        }
        let mut comps = [Component::default(); 3];
        let (mut hmax, mut vmax, mut blocks) = (1, 1, 0);
        for (i, c) in comps.iter_mut().take(count).enumerate() {
            let s = &b[6 + 3 * i..];
            *c = Component { id: s[0], h: (s[1] >> 4) as usize, v: (s[1] & 15) as usize, table: s[2] as usize };
            if !(1..=4).contains(&c.h) || !(1..=4).contains(&c.v) || c.table > 3 {
                return Err(Error::BadHeader);
            }
            hmax = hmax.max(c.h);
            vmax = vmax.max(c.v);
            blocks += c.h * c.v;
        }
        if count > 1 && blocks > 10 {
            return Err(Error::BadHeader);
        }
        Ok(Self { width, height, count, comps, hmax, vmax })
    }

    fn info(&self) -> Info {
        Info { width: self.width as u32, height: self.height as u32, components: self.count as u8 }
    }
}

/// A canonical Huffman table with an 8-bit lookahead for short codes.
#[derive(Clone, Copy)]
struct Huffman {
    /// (code length << 8 | symbol) for codes of up to 8 bits, else 0.
    fast: [u16; 256],
    maxcode: [i32; 18],
    valptr: [i32; 17],
    values: [u8; 256],
    present: bool,
}

impl Huffman {
    const EMPTY: Self = Self { fast: [0; 256], maxcode: [-1; 18], valptr: [0; 17], values: [0; 256], present: false };

    fn build(counts: &[u8], values: &[u8]) -> Result<Self, Error> {
        let mut t = Self::EMPTY;
        if values.len() > 256 {
            return Err(Error::BadTable);
        }
        t.values[..values.len()].copy_from_slice(values);
        let (mut code, mut k) = (0i32, 0usize);
        for len in 1..=16 {
            let n = counts[len - 1] as usize;
            t.valptr[len] = k as i32 - code;
            for _ in 0..n {
                if len <= 8 {
                    let shift = 8 - len;
                    let first = (code << shift) as usize;
                    for slot in &mut t.fast[first..first + (1 << shift)] {
                        *slot = (len as u16) << 8 | values[k] as u16;
                    }
                }
                code += 1;
                k += 1;
            }
            t.maxcode[len] = if n > 0 { code - 1 } else { -1 };
            if code > 1 << len {
                return Err(Error::BadTable);
            }
            code <<= 1;
        }
        t.maxcode[17] = i32::MAX;
        t.present = true;
        Ok(t)
    }
}

/// Reads entropy-coded bits, undoing 0xFF00 stuffing. At a marker it
/// stops consuming and feeds zero bits, as the standard asks.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    acc: u32,
    count: u32,
    marker: bool,
}

impl<'a> Bits<'a> {
    fn fill(&mut self) {
        while self.count <= 24 {
            let mut byte = 0;
            if !self.marker && self.at < self.data.len() {
                byte = self.data[self.at];
                if byte == 0xFF {
                    match self.data.get(self.at + 1) {
                        Some(0) => self.at += 2,
                        _ => {
                            self.marker = true;
                            byte = 0;
                        }
                    }
                } else {
                    self.at += 1;
                }
            } else {
                self.marker = true;
            }
            self.acc |= (byte as u32) << (24 - self.count);
            self.count += 8;
        }
    }

    fn take(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        self.fill();
        let v = self.acc >> (32 - n);
        self.acc <<= n;
        self.count -= n;
        v
    }

    fn decode(&mut self, t: &Huffman) -> Result<u8, Error> {
        self.fill();
        let fast = t.fast[(self.acc >> 24) as usize];
        if fast != 0 {
            let len = (fast >> 8) as u32;
            self.acc <<= len;
            self.count -= len;
            return Ok(fast as u8);
        }
        let mut code = 0i32;
        for len in 1..=16 {
            code = code << 1 | self.take(1) as i32;
            if code <= t.maxcode[len] {
                let index = t.valptr[len] + code;
                return t.values.get(index as usize).copied().ok_or(Error::Corrupt);
            }
        }
        Err(Error::Corrupt)
    }

    /// RECEIVE and EXTEND: an `n`-bit signed magnitude.
    fn signed(&mut self, n: u32) -> i32 {
        if n == 0 {
            return 0;
        }
        let v = self.take(n) as i32;
        if v < 1 << (n - 1) { v - (1 << n) + 1 } else { v }
    }

    /// After a restart interval: drop leftover bits and step over RSTn.
    fn restart(&mut self) {
        self.acc = 0;
        self.count = 0;
        self.marker = false;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            self.at += 1;
        }
    }
}

/// Decode one 8x8 block and transform it to pixels.
fn block(bits: &mut Bits, dc: &Huffman, ac: &Huffman, q: &[u16; 64], pred: &mut i32, out: &mut [u8; 64]) -> Result<(), Error> {
    let mut coef = [0i32; 64];
    let size = bits.decode(dc)? as u32;
    if size > 11 {
        return Err(Error::Corrupt);
    }
    *pred += bits.signed(size);
    coef[0] = *pred * q[0] as i32;
    let mut k = 1;
    while k < 64 {
        let rs = bits.decode(ac)?;
        let (run, size) = ((rs >> 4) as usize, (rs & 15) as u32);
        if size == 0 {
            if run == 15 {
                k += 16;
                continue;
            }
            break;
        }
        k += run;
        if k > 63 {
            return Err(Error::Corrupt);
        }
        coef[ZIGZAG[k] as usize] = bits.signed(size) * q[k] as i32;
        k += 1;
    }
    idct(&coef, out);
    Ok(())
}

/// Separable integer inverse DCT; the level shift and clamp are included.
fn idct(coef: &[i32; 64], out: &mut [u8; 64]) {
    let mut rows = [0i64; 64];
    for v in 0..8 {
        let f = &coef[v * 8..v * 8 + 8];
        if f[1..].iter().all(|&c| c == 0) {
            let dc = (f[0] as i64 * BASIS[0][0] as i64) >> 8;
            rows[v * 8..v * 8 + 8].fill(dc);
            continue;
        }
        for x in 0..8 {
            let s: i64 = (0..8).map(|u| BASIS[x][u] as i64 * f[u] as i64).sum();
            rows[v * 8 + x] = s >> 8;
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            let s: i64 = (0..8).map(|v| BASIS[y][v] as i64 * rows[v * 8 + x]).sum();
            let p = ((s + (1 << 15)) >> 16) + 128;
            out[y * 8 + x] = p.clamp(0, 255) as u8;
        }
    }
}

fn ycc(y: u8, cb: u8, cr: u8) -> [u8; 4] {
    let (y, cb, cr) = ((y as i32) << 16, cb as i32 - 128, cr as i32 - 128);
    let half = 1 << 15;
    let r = (y + 91881 * cr + half) >> 16;
    let g = (y - 22554 * cb - 46802 * cr + half) >> 16;
    let b = (y + 116130 * cb + half) >> 16;
    [r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8, 255]
}

/// Decode `data`, calling `put(x, y, rgba)` once for every pixel.
pub fn decode(data: &[u8], mut put: impl FnMut(u32, u32, [u8; 4])) -> Result<Info, Error> {
    let mut segments = Segments::new(data)?;
    let mut quant = [[0u16; 64]; 4];
    let mut have_quant = [false; 4];
    let mut dc_tables = [Huffman::EMPTY; 4];
    let mut ac_tables = [Huffman::EMPTY; 4];
    let mut interval = 0usize;
    let mut frame: Option<Frame> = None;
    loop {
        let (marker, body) = segments.next()?;
        match marker {
            0xDB => {
                let mut b = body;
                while !b.is_empty() {
                    let (precision, id) = (b[0] >> 4, (b[0] & 15) as usize);
                    let size = if precision == 0 { 64 } else { 128 };
                    if id > 3 || precision > 1 || b.len() < 1 + size {
                        return Err(Error::BadTable);
                    }
                    for k in 0..64 {
                        quant[id][k] = if precision == 0 { b[1 + k] as u16 } else { be16(&b[1 + 2 * k..]) as u16 };
                    }
                    have_quant[id] = true;
                    b = &b[1 + size..];
                }
            }
            0xC4 => {
                let mut b = body;
                while !b.is_empty() {
                    if b.len() < 17 {
                        return Err(Error::BadTable);
                    }
                    let (class, id) = (b[0] >> 4, (b[0] & 15) as usize);
                    let n: usize = b[1..17].iter().map(|&c| c as usize).sum();
                    if id > 3 || class > 1 || b.len() < 17 + n {
                        return Err(Error::BadTable);
                    }
                    let table = Huffman::build(&b[1..17], &b[17..17 + n])?;
                    if class == 0 {
                        dc_tables[id] = table;
                    } else {
                        ac_tables[id] = table;
                    }
                    b = &b[17 + n..];
                }
            }
            0xDD => interval = be16(body.get(..2).ok_or(Error::Corrupt)?),
            0xDA => {
                let f = frame.as_ref().ok_or(Error::BadHeader)?;
                let n = *body.first().ok_or(Error::Corrupt)? as usize;
                if n != f.count {
                    return Err(Error::Unsupported);
                }
                if body.len() < 1 + 2 * n + 3 {
                    return Err(Error::Corrupt);
                }
                // Map scan order to frame components and their tables.
                let mut order = [0usize; 3];
                let mut tables = [(0usize, 0usize); 3];
                for i in 0..n {
                    let (id, t) = (body[1 + 2 * i], body[2 + 2 * i]);
                    order[i] = (0..f.count).find(|&c| f.comps[c].id == id).ok_or(Error::Corrupt)?;
                    tables[i] = ((t >> 4) as usize & 3, (t & 15) as usize & 3);
                    if !dc_tables[tables[i].0].present || !ac_tables[tables[i].1].present {
                        return Err(Error::BadTable);
                    }
                    if !have_quant[f.comps[order[i]].table] {
                        return Err(Error::BadTable);
                    }
                }
                let start = segments.at;
                let mut bits = Bits { data, at: start, acc: 0, count: 0, marker: false };
                scan(f, &order[..n], &tables, &dc_tables, &ac_tables, &quant, interval, &mut bits, &mut put)?;
                return Ok(f.info());
            }
            0xD9 => return Err(Error::Short),
            m => {
                if let Some(kind) = frame_kind(m) {
                    kind?;
                    frame = Some(Frame::parse(body)?);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn scan(
    f: &Frame,
    order: &[usize],
    tables: &[(usize, usize); 3],
    dc: &[Huffman; 4],
    ac: &[Huffman; 4],
    quant: &[[u16; 64]; 4],
    interval: usize,
    bits: &mut Bits,
    put: &mut impl FnMut(u32, u32, [u8; 4]),
) -> Result<(), Error> {
    let mut pred = [0i32; 3];
    let mut pixels = [[0u8; 64]; 10];
    // A lone component is coded block by block, whatever its sampling.
    let (hmax, vmax) = if f.count == 1 { (1, 1) } else { (f.hmax, f.vmax) };
    let (mw, mh) = (8 * hmax, 8 * vmax);
    let (across, down) = (f.width.div_ceil(mw), f.height.div_ceil(mh));
    // First pixel block of each frame component within `pixels`.
    let mut first = [0usize; 3];
    let mut next = 0;
    for (i, &c) in order.iter().enumerate() {
        first[c] = next;
        next += if f.count == 1 { 1 } else { f.comps[c].h * f.comps[c].v };
        let _ = i;
    }
    let mut done = 0usize;
    for my in 0..down {
        for mx in 0..across {
            if interval > 0 && done > 0 && done % interval == 0 {
                bits.restart();
                pred = [0; 3];
            }
            for (i, &c) in order.iter().enumerate() {
                let comp = &f.comps[c];
                let (h, v) = if f.count == 1 { (1, 1) } else { (comp.h, comp.v) };
                for b in 0..h * v {
                    let q = &quant[comp.table];
                    block(bits, &dc[tables[i].0], &ac[tables[i].1], q, &mut pred[i], &mut pixels[first[c] + b])?;
                }
            }
            done += 1;
            let (x0, y0) = (mx * mw, my * mh);
            for py in 0..mh.min(f.height - y0) {
                for px in 0..mw.min(f.width - x0) {
                    let mut s = [0u8; 3];
                    for c in 0..f.count {
                        let comp = &f.comps[c];
                        let (h, v) = if f.count == 1 { (1, 1) } else { (comp.h, comp.v) };
                        let (sx, sy) = (px * h / hmax, py * v / vmax);
                        s[c] = pixels[first[c] + (sy / 8) * h + sx / 8][(sy % 8) * 8 + sx % 8];
                    }
                    let rgba = if f.count == 1 { [s[0], s[0], s[0], 255] } else { ycc(s[0], s[1], s[2]) };
                    put((x0 + px) as u32, (y0 + py) as u32, rgba);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn run(data: &[u8]) -> (Info, Vec<u8>) {
        let info = info(data).unwrap();
        let mut px = std::vec![0u8; (info.width * info.height * 3) as usize];
        let seen = core::cell::Cell::new(0usize);
        let got = decode(data, |x, y, p| {
            let at = ((y * info.width + x) * 3) as usize;
            px[at..at + 3].copy_from_slice(&p[..3]);
            seen.set(seen.get() + 1);
        })
        .unwrap();
        assert_eq!(got, info);
        assert_eq!(seen.get(), (info.width * info.height) as usize, "every pixel exactly once");
        (info, px)
    }

    /// Compare with the pixels Pillow (libjpeg) produced for the same file.
    fn close(name: &str, data: &[u8], reference: &[u8], mean_limit: f64, max_limit: u8) {
        let (info, px) = run(data);
        assert_eq!((info.width, info.height), (37, 29), "{name}");
        assert_eq!(px.len(), reference.len());
        let diffs: Vec<u8> = px.iter().zip(reference).map(|(a, b)| a.abs_diff(*b)).collect();
        let mean = diffs.iter().map(|&d| d as f64).sum::<f64>() / diffs.len() as f64;
        let max = *diffs.iter().max().unwrap();
        assert!(mean <= mean_limit && max <= max_limit, "{name}: mean {mean:.2} max {max}");
    }

    #[test]
    fn matches_libjpeg_on_pillow_fixtures() {
        // Full-resolution chroma and grayscale: only IDCT rounding differs.
        close("444", include_bytes!("testdata/q444.jpg"), include_bytes!("testdata/q444.rgb"), 0.6, 4);
        close("gray", include_bytes!("testdata/gray.jpg"), include_bytes!("testdata/gray.rgb"), 0.6, 4);
        // Subsampled chroma: these references are libjpeg-turbo with fancy
        // upsampling off (simplejpeg, fastupsample=True), which replicates
        // chroma as this decoder does. With smoothing on, libjpeg differs
        // from both by a mean of 6-8 levels at sharp colour edges.
        close("422", include_bytes!("testdata/q422.jpg"), include_bytes!("testdata/q422.rgb"), 0.6, 4);
        close("420", include_bytes!("testdata/q420.jpg"), include_bytes!("testdata/q420.rgb"), 0.6, 4);
        close("restart", include_bytes!("testdata/restart.jpg"), include_bytes!("testdata/restart.rgb"), 0.6, 4);
    }

    #[test]
    fn refuses_what_it_cannot_decode() {
        let progressive = include_bytes!("testdata/progressive.jpg");
        assert_eq!(info(progressive), Err(Error::Progressive));
        assert_eq!(decode(progressive, |_, _, _| {}), Err(Error::Progressive));
        assert_eq!(info(b"\x89PNG\r\n\x1a\n"), Err(Error::NotJpeg));
        // Cut off halfway through the entropy-coded data: no panic, an error
        // or a partial image, never a read past the end.
        let whole = include_bytes!("testdata/q420.jpg");
        for cut in [3, 20, 200, whole.len() / 2, whole.len() - 3] {
            let _ = decode(&whole[..cut], |x, y, _| assert!(x < 37 && y < 29));
        }
        // Garbage after the header must not panic either.
        let mut bad = whole.to_vec();
        for i in (whole.len() / 2..whole.len() - 2).step_by(7) {
            bad[i] ^= 0x5A;
        }
        let _ = decode(&bad, |x, y, _| assert!(x < 37 && y < 29));
    }

    #[test]
    fn idct_of_a_flat_block_is_flat() {
        let mut coef = [0i32; 64];
        coef[0] = 8 * 50; // DC of a block whose samples are all 128 + 50
        let mut out = [0u8; 64];
        idct(&coef, &mut out);
        assert!(out.iter().all(|&p| p == 178), "{out:?}");
    }
}
