//! The WAD archive: a directory of named lumps, read in place from the
//! boot module without copying.

#[derive(Clone, Copy)]
pub struct Wad {
    data: &'static [u8],
    count: usize,
    directory: usize,
}

pub fn u16le(bytes: &[u8], at: usize) -> u16 {
    match bytes.get(at..at + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]),
        None => 0,
    }
}

pub fn i16le(bytes: &[u8], at: usize) -> i16 {
    u16le(bytes, at) as i16
}

pub fn u32le(bytes: &[u8], at: usize) -> u32 {
    match bytes.get(at..at + 4) {
        Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    }
}

pub fn i32le(bytes: &[u8], at: usize) -> i32 {
    u32le(bytes, at) as i32
}

/// A lump or texture name as eight uppercase bytes, zero padded.
pub fn name8(name: &[u8]) -> [u8; 8] {
    let mut out = [0u8; 8];
    for (slot, &byte) in out.iter_mut().zip(name.iter().take_while(|&&b| b != 0)) {
        *slot = byte.to_ascii_uppercase();
    }
    out
}

impl Wad {
    pub fn parse(data: &'static [u8]) -> Option<Self> {
        if data.len() < 12 || !(data[..4] == *b"IWAD" || data[..4] == *b"PWAD") {
            return None;
        }
        let count = usize::try_from(i32le(data, 4)).ok()?;
        let directory = usize::try_from(i32le(data, 8)).ok()?;
        if count == 0 || count > 65_000 || directory.checked_add(count.checked_mul(16)?)? > data.len() {
            return None;
        }
        let wad = Self {
            data,
            count,
            directory,
        };
        for index in 0..count {
            let (start, size) = wad.extent(index);
            start.checked_add(size).filter(|&end| end <= data.len())?;
        }
        Some(wad)
    }

    fn extent(&self, index: usize) -> (usize, usize) {
        let entry = self.directory + index * 16;
        (u32le(self.data, entry) as usize, u32le(self.data, entry + 4) as usize)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }

    pub fn name(&self, index: usize) -> [u8; 8] {
        if index >= self.count {
            return [0; 8];
        }
        let entry = self.directory + index * 16 + 8;
        name8(&self.data[entry..entry + 8])
    }

    pub fn lump(&self, index: usize) -> &'static [u8] {
        if index >= self.count {
            return &[];
        }
        let (start, size) = self.extent(index);
        &self.data[start..start + size]
    }

    /// The last lump called `name`, as later lumps override earlier ones.
    pub fn find(&self, name: &[u8]) -> Option<usize> {
        self.find_in(name, 0, self.count)
    }

    /// The last lump called `name` with an index in `first..last`.
    pub fn find_in(&self, name: &[u8], first: usize, last: usize) -> Option<usize> {
        let wanted = name8(name);
        (first..last.min(self.count)).rev().find(|&index| self.name(index) == wanted)
    }

    /// The lumps strictly between the markers `start` and `end`.
    pub fn section(&self, start: &[u8], end: &[u8]) -> Option<(usize, usize)> {
        let first = self.find(start)? + 1;
        let last = self.find_in(end, first, self.count)?;
        Some((first, last))
    }
}

#[cfg(test)]
pub fn build(lumps: &[(&[u8], &[u8])]) -> &'static [u8] {
    let mut data = Vec::new();
    data.extend_from_slice(b"PWAD");
    data.extend_from_slice(&(lumps.len() as u32).to_le_bytes());
    data.extend_from_slice(&0u32.to_le_bytes());
    let mut entries = Vec::new();
    for (name, body) in lumps {
        entries.push((data.len() as u32, body.len() as u32, name8(name)));
        data.extend_from_slice(body);
    }
    let directory = data.len() as u32;
    data[8..12].copy_from_slice(&directory.to_le_bytes());
    for (start, size, name) in entries {
        data.extend_from_slice(&start.to_le_bytes());
        data.extend_from_slice(&size.to_le_bytes());
        data.extend_from_slice(&name);
    }
    Vec::leak(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lumps_are_found_by_name_and_sections_by_markers() {
        let data = build(&[
            (b"PLAYPAL", &[1, 2, 3]),
            (b"F_START", b""),
            (b"FLOOR1", &[9; 4]),
            (b"F_END", b""),
            (b"flat9", &[7]),
            (b"FLOOR1", &[8; 2]),
        ]);
        let wad = Wad::parse(data).unwrap();
        assert_eq!(wad.len(), 6);
        assert_eq!(wad.lump(wad.find(b"PLAYPAL").unwrap()), &[1, 2, 3]);
        assert_eq!(wad.find(b"FLOOR1"), Some(5));
        assert_eq!(wad.section(b"F_START", b"F_END"), Some((2, 3)));
        assert_eq!(wad.find_in(b"FLOOR1", 2, 3), Some(2));
        assert_eq!(wad.find(b"FLAT9"), Some(4));
        assert!(Wad::parse(&[0; 8]).is_none());
        let mut broken = data.to_vec();
        let directory = broken.len() - 6 * 16;
        broken[directory + 3] = 0x7f;
        assert!(Wad::parse(Vec::leak(broken)).is_none());
    }
}
