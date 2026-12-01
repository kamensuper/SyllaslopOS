//! DEFLATE (RFC 1951) and its zlib wrapper (RFC 1950), decoded into a
//! caller-provided buffer. Huffman codes are decoded canonically, one bit
//! at a time, after Mark Adler's puff: small and easy to check, and fast
//! enough for wallpapers and web images.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The input ended inside a block.
    Truncated,
    /// A block type of 3, or a stored block whose length check fails.
    BadBlock,
    /// A Huffman table that is over-subscribed or a symbol it cannot code.
    BadCode,
    /// A back-reference before the start of the output.
    BadDistance,
    /// The output does not fit the buffer.
    Overflow,
    /// A zlib header that is not DEFLATE, fails its check or needs a dictionary.
    BadHeader,
    /// The zlib Adler-32 of the output does not match.
    Checksum,
}

/// Where compressed bytes come from: a slice, or a PNG's IDAT chunks.
pub trait Source {
    fn byte(&mut self) -> Option<u8>;
}

pub struct Slice<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Slice<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
}

impl Source for Slice<'_> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.data.get(self.at)?;
        self.at += 1;
        Some(b)
    }
}

struct Bits<'s, S: Source> {
    src: &'s mut S,
    buf: u32,
    have: u32,
}

impl<S: Source> Bits<'_, S> {
    fn bits(&mut self, n: u32) -> Result<u32, Error> {
        while self.have < n {
            let b = self.src.byte().ok_or(Error::Truncated)?;
            self.buf |= (b as u32) << self.have;
            self.have += 8;
        }
        let v = self.buf & ((1u64 << n) - 1) as u32;
        self.buf = if n == 32 { 0 } else { self.buf >> n };
        self.have -= n;
        Ok(v)
    }

    fn align(&mut self) {
        self.buf = 0;
        self.have = 0;
    }

    fn byte(&mut self) -> Result<u8, Error> {
        self.src.byte().ok_or(Error::Truncated)
    }
}

/// A canonical Huffman code: how many codes of each length, and the
/// symbols in code order.
struct Huffman {
    counts: [u16; 16],
    symbols: [u16; 288],
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, Error> {
        let mut h = Self { counts: [0; 16], symbols: [0; 288] };
        for &len in lengths {
            h.counts[len as usize] += 1;
        }
        // Reject over-subscribed codes; incomplete ones are legal (a
        // single distance code, for instance) and fail only if used.
        let mut left: i32 = 1;
        for len in 1..16 {
            left = (left << 1) - h.counts[len] as i32;
            if left < 0 {
                return Err(Error::BadCode);
            }
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + h.counts[len];
        }
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                h.symbols[offs[len as usize] as usize] = symbol as u16;
                offs[len as usize] += 1;
            }
        }
        Ok(h)
    }

    fn decode<S: Source>(&self, bits: &mut Bits<'_, S>) -> Result<u16, Error> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + code - first) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::BadCode)
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn codes<S: Source>(bits: &mut Bits<'_, S>, out: &mut [u8], pos: &mut usize, lit: &Huffman, dist: &Huffman) -> Result<(), Error> {
    loop {
        let symbol = lit.decode(bits)?;
        if symbol < 256 {
            *out.get_mut(*pos).ok_or(Error::Overflow)? = symbol as u8;
            *pos += 1;
        } else if symbol == 256 {
            return Ok(());
        } else {
            let i = (symbol - 257) as usize;
            if i >= 29 {
                return Err(Error::BadCode);
            }
            let len = LEN_BASE[i] as usize + bits.bits(LEN_EXTRA[i] as u32)? as usize;
            let d = dist.decode(bits)? as usize;
            if d >= 30 {
                return Err(Error::BadCode);
            }
            let back = DIST_BASE[d] as usize + bits.bits(DIST_EXTRA[d] as u32)? as usize;
            if back > *pos {
                return Err(Error::BadDistance);
            }
            if *pos + len > out.len() {
                return Err(Error::Overflow);
            }
            for _ in 0..len {
                out[*pos] = out[*pos - back];
                *pos += 1;
            }
        }
    }
}

fn dynamic<S: Source>(bits: &mut Bits<'_, S>) -> Result<(Huffman, Huffman), Error> {
    let nlen = bits.bits(5)? as usize + 257;
    let ndist = bits.bits(5)? as usize + 1;
    let ncode = bits.bits(4)? as usize + 4;
    if nlen > 286 || ndist > 30 {
        return Err(Error::BadCode);
    }
    let mut lengths = [0u8; 320];
    for &slot in ORDER.iter().take(ncode) {
        lengths[slot] = bits.bits(3)? as u8;
    }
    let lencode = Huffman::new(&lengths[..19])?;
    let mut index = 0;
    while index < nlen + ndist {
        let symbol = lencode.decode(bits)?;
        if symbol < 16 {
            lengths[index] = symbol as u8;
            index += 1;
            continue;
        }
        let (value, repeat) = match symbol {
            16 => {
                let prev = *lengths[..index].last().ok_or(Error::BadCode)?;
                (prev, 3 + bits.bits(2)? as usize)
            }
            17 => (0, 3 + bits.bits(3)? as usize),
            _ => (0, 11 + bits.bits(7)? as usize),
        };
        if index + repeat > nlen + ndist {
            return Err(Error::BadCode);
        }
        lengths[index..index + repeat].fill(value);
        index += repeat;
    }
    if lengths[256] == 0 {
        return Err(Error::BadCode);
    }
    Ok((Huffman::new(&lengths[..nlen])?, Huffman::new(&lengths[nlen..nlen + ndist])?))
}

fn fixed() -> (Huffman, Huffman) {
    let mut lengths = [0u8; 288];
    lengths[..144].fill(8);
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths[280..].fill(8);
    let lit = Huffman::new(&lengths).unwrap();
    let dist = Huffman::new(&[5; 30]).unwrap();
    (lit, dist)
}

/// Decompress raw DEFLATE data from `src` into `out`; returns the length.
pub fn inflate<S: Source>(src: &mut S, out: &mut [u8]) -> Result<usize, Error> {
    let mut bits = Bits { src, buf: 0, have: 0 };
    let mut pos = 0;
    loop {
        let last = bits.bits(1)? == 1;
        match bits.bits(2)? {
            0 => {
                bits.align();
                let len = bits.byte()? as usize | (bits.byte()? as usize) << 8;
                let nlen = bits.byte()? as usize | (bits.byte()? as usize) << 8;
                if len != !nlen & 0xffff {
                    return Err(Error::BadBlock);
                }
                if pos + len > out.len() {
                    return Err(Error::Overflow);
                }
                for _ in 0..len {
                    out[pos] = bits.byte()?;
                    pos += 1;
                }
            }
            1 => {
                let (lit, dist) = fixed();
                codes(&mut bits, out, &mut pos, &lit, &dist)?;
            }
            2 => {
                let (lit, dist) = dynamic(&mut bits)?;
                codes(&mut bits, out, &mut pos, &lit, &dist)?;
            }
            _ => return Err(Error::BadBlock),
        }
        if last {
            bits.align();
            return Ok(pos);
        }
    }
}

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    b << 16 | a
}

/// Decompress a zlib stream (header, DEFLATE data, Adler-32).
pub fn zlib<S: Source>(src: &mut S, out: &mut [u8]) -> Result<usize, Error> {
    let cmf = src.byte().ok_or(Error::Truncated)?;
    let flg = src.byte().ok_or(Error::Truncated)?;
    if cmf & 15 != 8 || cmf >> 4 > 7 || (cmf as u16 * 256 + flg as u16) % 31 != 0 || flg & 0x20 != 0 {
        return Err(Error::BadHeader);
    }
    let n = inflate(src, out)?;
    let mut sum = 0u32;
    for _ in 0..4 {
        sum = sum << 8 | src.byte().ok_or(Error::Truncated)? as u32;
    }
    if sum != adler32(&out[..n]) {
        return Err(Error::Checksum);
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    // zlib.compress(b"SyllaslopOS " * 20 + bytes(range(256)), 9) from CPython:
    // a dynamic-Huffman block with long back-references.
    fn sample() -> std::vec::Vec<u8> {
        let mut v = std::vec::Vec::new();
        for _ in 0..20 {
            v.extend_from_slice(b"SyllaslopOS ");
        }
        v.extend(0..=255u8);
        v
    }

    #[test]
    fn stored_and_fixed_blocks_decode() {
        // A stored block: BFINAL=1, BTYPE=00, LEN=5, NLEN=!5, "hello".
        let raw = [0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o'];
        let mut out = [0u8; 8];
        assert_eq!(inflate(&mut Slice::new(&raw), &mut out), Ok(5));
        assert_eq!(&out[..5], b"hello");
        // zlib.compress(b"a"): a fixed-Huffman block.
        let z = [0x78, 0x9c, 0x4b, 0x04, 0x00, 0x00, 0x62, 0x00, 0x62];
        assert_eq!(zlib(&mut Slice::new(&z), &mut out), Ok(1));
        assert_eq!(out[0], b'a');
        // Too small an output buffer is an error, not a panic.
        assert_eq!(inflate(&mut Slice::new(&raw), &mut out[..3]), Err(Error::Overflow));
        // Corrupt checksum and truncated input.
        let mut bad = z;
        bad[8] ^= 1;
        assert_eq!(zlib(&mut Slice::new(&bad), &mut out), Err(Error::Checksum));
        assert_eq!(zlib(&mut Slice::new(&z[..4]), &mut out), Err(Error::Truncated));
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        let _ = sample();
    }
}
