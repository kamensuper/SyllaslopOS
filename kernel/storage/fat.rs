//! FAT32: mount, list, read, write, create directories, delete, and
//! format. Long file names are read and written (ASCII; anything else
//! reads as '?'). There is no heap: callers pass buffers, and one sector
//! of FAT is cached.
//!
//! This file depends on nothing else in the kernel, so `tools/mkdisk.rs`
//! builds the boot disk image with the very same code.

pub const SECTOR: usize = 512;
const EOC: u32 = 0x0fff_fff8;
const FREE: u32 = 0;
const ATTR_DIR: u8 = 0x10;
const ATTR_VOLUME: u8 = 0x08;
const ATTR_LFN: u8 = 0x0f;
pub const NAME_MAX: usize = 96;

/// A block device of 512-byte sectors.
pub trait Disk {
    fn read(&mut self, lba: u32, buf: &mut [u8; SECTOR]) -> bool;
    fn write(&mut self, lba: u32, buf: &[u8; SECTOR]) -> bool;
    /// Flush volatile drive write caches at a filesystem commit barrier.
    fn sync(&mut self) -> bool {
        true
    }
    fn sectors(&self) -> u32;
}

/// A file or directory.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub name: [u8; NAME_MAX],
    pub name_len: u8,
    pub dir: bool,
    pub size: u32,
    pub cluster: u32,
    /// The directory holding it, and the index of its short entry there.
    parent: u32,
    slot: u32,
    /// How many long-name entries come before the short one.
    lfn: u8,
}

impl Entry {
    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }

    /// The extension, lowercase-insensitive, without the dot.
    pub fn extension(&self) -> &[u8] {
        let n = self.name();
        match n.iter().rposition(|&b| b == b'.') {
            Some(dot) if dot > 0 => &n[dot + 1..],
            _ => b"",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    Io,
    NotFound,
    Exists,
    Full,
    BadName,
    NotEmpty,
    NotADirectory,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Error::Io => "The disk could not be read or written.",
            Error::NotFound => "No such file or folder.",
            Error::Exists => "Something with that name already exists.",
            Error::Full => "The disk is full.",
            Error::BadName => "That name cannot be used.",
            Error::NotEmpty => "The folder is not empty.",
            Error::NotADirectory => "That is not a folder.",
        }
    }
}

pub struct Fs<D: Disk> {
    pub disk: D,
    spc: u32,
    fat_start: u32,
    fats: u32,
    fat_size: u32,
    data: u32,
    pub root: u32,
    clusters: u32,
    cache: [u8; SECTOR],
    cache_lba: u32,
    hint: u32,
    pub label: [u8; 11],
}

fn le16(b: &[u8]) -> u32 {
    u16::from_le_bytes([b[0], b[1]]) as u32
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// The checksum of an 8.3 name that long-name entries carry.
fn lfn_checksum(short: &[u8]) -> u8 {
    short.iter().fold(0u8, |sum, &b| (sum >> 1 | sum << 7).wrapping_add(b))
}

fn valid_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'()-@^_`{}~ +,;=[].".contains(&b)
}

/// Format `disk` as one FAT32 volume with no partition table.
pub fn format<D: Disk>(disk: &mut D, label: &[u8]) -> bool {
    let total = disk.sectors();
    if total < 8192 {
        return false;
    }
    let spc: u32 = if total >= 1_048_576 { 8 } else { 1 };
    let reserved = 32u32;
    // Solve for the FAT size: each FAT sector maps 128 clusters.
    let mut fat_size = 1;
    loop {
        let clusters = (total - reserved - 2 * fat_size) / spc;
        let needed = (clusters + 2).div_ceil(128);
        if needed <= fat_size {
            break;
        }
        fat_size = needed;
    }
    let mut s = [0u8; SECTOR];
    s[..3].copy_from_slice(&[0xeb, 0x58, 0x90]);
    s[3..11].copy_from_slice(b"SYLLASLP");
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = spc as u8;
    s[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    s[16] = 2;
    s[21] = 0xf8;
    s[24..26].copy_from_slice(&63u16.to_le_bytes());
    s[26..28].copy_from_slice(&255u16.to_le_bytes());
    s[32..36].copy_from_slice(&total.to_le_bytes());
    s[36..40].copy_from_slice(&fat_size.to_le_bytes());
    s[44..48].copy_from_slice(&2u32.to_le_bytes());
    s[48..50].copy_from_slice(&1u16.to_le_bytes());
    s[50..52].copy_from_slice(&6u16.to_le_bytes());
    s[64] = 0x80;
    s[66] = 0x29;
    s[67..71].copy_from_slice(&0x5359_4c53u32.to_le_bytes());
    let mut name = [b' '; 11];
    for (d, &b) in name.iter_mut().zip(label) {
        *d = b.to_ascii_uppercase();
    }
    s[71..82].copy_from_slice(&name);
    s[82..90].copy_from_slice(b"FAT32   ");
    s[510] = 0x55;
    s[511] = 0xaa;
    if !disk.write(0, &s) || !disk.write(6, &s) {
        return false;
    }
    let mut info = [0u8; SECTOR];
    info[..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    info[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    info[488..492].copy_from_slice(&u32::MAX.to_le_bytes());
    info[492..496].copy_from_slice(&u32::MAX.to_le_bytes());
    info[510] = 0x55;
    info[511] = 0xaa;
    if !disk.write(1, &info) {
        return false;
    }
    let zero = [0u8; SECTOR];
    for fat in 0..2 {
        let start = reserved + fat * fat_size;
        for i in 0..fat_size {
            let mut sector = zero;
            if i == 0 {
                sector[..4].copy_from_slice(&0x0fff_fff8u32.to_le_bytes());
                sector[4..8].copy_from_slice(&0x0fff_ffffu32.to_le_bytes());
                sector[8..12].copy_from_slice(&0x0fff_ffffu32.to_le_bytes());
            }
            if !disk.write(start + i, &sector) {
                return false;
            }
        }
    }
    let data = reserved + 2 * fat_size;
    for i in 0..spc {
        let mut sector = zero;
        if i == 0 {
            sector[..11].copy_from_slice(&name);
            sector[11] = ATTR_VOLUME;
        }
        if !disk.write(data + i, &sector) {
            return false;
        }
    }
    true
}

impl<D: Disk> Fs<D> {
    /// Mount the FAT32 volume at the start of `disk`, or in the first
    /// partition of its MBR.
    pub fn mount(mut disk: D) -> Option<Self> {
        let mut s = [0u8; SECTOR];
        if !disk.read(0, &mut s) || s[510..512] != [0x55, 0xaa] {
            return None;
        }
        let mut base = 0;
        if &s[82..87] != b"FAT32" {
            // An MBR: take the first FAT32 partition.
            let part = (0..4).map(|i| &s[446 + i * 16..462 + i * 16]).find(|p| matches!(p[4], 0x0b | 0x0c))?;
            base = le32(&part[8..]);
            if !disk.read(base, &mut s) || &s[82..87] != b"FAT32" {
                return None;
            }
        }
        if le16(&s[11..]) != 512 || s[13] == 0 {
            return None;
        }
        let spc = s[13] as u32;
        let reserved = le16(&s[14..]);
        let fats = s[16] as u32;
        let total = le32(&s[32..]);
        let fat_size = le32(&s[36..]);
        let root = le32(&s[44..]);
        let fat_start = base + reserved;
        let data = fat_start + fats * fat_size;
        let clusters = (total.saturating_sub(reserved + fats * fat_size)) / spc;
        let mut label = [0u8; 11];
        label.copy_from_slice(&s[71..82]);
        Some(Self {
            disk,
            spc,
            fat_start,
            fats,
            fat_size,
            data,
            root,
            clusters,
            cache: [0; SECTOR],
            cache_lba: u32::MAX,
            hint: 2,
            label,
        })
    }

    pub fn cluster_bytes(&self) -> u32 {
        self.spc * SECTOR as u32
    }

    fn lba(&self, cluster: u32) -> u32 {
        self.data + (cluster - 2) * self.spc
    }

    fn fat_get(&mut self, cluster: u32) -> Result<u32, Error> {
        let lba = self.fat_start + cluster / 128;
        if self.cache_lba != lba {
            if !self.disk.read(lba, &mut self.cache) {
                self.cache_lba = u32::MAX;
                return Err(Error::Io);
            }
            self.cache_lba = lba;
        }
        let at = (cluster % 128) as usize * 4;
        Ok(le32(&self.cache[at..]) & 0x0fff_ffff)
    }

    fn fat_set(&mut self, cluster: u32, value: u32) -> Result<(), Error> {
        self.fat_get(cluster)?;
        let at = (cluster % 128) as usize * 4;
        let old = le32(&self.cache[at..]);
        let new = (old & 0xf000_0000) | (value & 0x0fff_ffff);
        self.cache[at..at + 4].copy_from_slice(&new.to_le_bytes());
        for fat in 0..self.fats {
            let lba = self.cache_lba - self.fat_start + self.fat_start + fat * self.fat_size;
            if !self.disk.write(lba, &self.cache) {
                return Err(Error::Io);
            }
        }
        Ok(())
    }

    fn next(&mut self, cluster: u32) -> Result<Option<u32>, Error> {
        let n = self.fat_get(cluster)?;
        Ok((2..EOC).contains(&n).then_some(n).filter(|&n| n < self.clusters + 2))
    }

    /// Take a free cluster, zero it, and link it after `previous`.
    fn allocate(&mut self, previous: Option<u32>) -> Result<u32, Error> {
        let limit = self.clusters + 2;
        let start = self.hint.clamp(2, limit - 1);
        let mut c = start;
        loop {
            if self.fat_get(c)? == FREE {
                break;
            }
            c += 1;
            if c >= limit {
                c = 2;
            }
            if c == start {
                return Err(Error::Full);
            }
        }
        self.fat_set(c, 0x0fff_ffff)?;
        if let Some(p) = previous {
            self.fat_set(p, c)?;
        }
        let zero = [0u8; SECTOR];
        for i in 0..self.spc {
            if !self.disk.write(self.lba(c) + i, &zero) {
                return Err(Error::Io);
            }
        }
        self.hint = c + 1;
        Ok(c)
    }

    fn free_chain(&mut self, mut cluster: u32) -> Result<(), Error> {
        while (2..self.clusters + 2).contains(&cluster) {
            let next = self.fat_get(cluster)?;
            self.fat_set(cluster, FREE)?;
            if cluster < self.hint {
                self.hint = cluster;
            }
            if !(2..EOC).contains(&next) {
                break;
            }
            cluster = next;
        }
        Ok(())
    }

    /// Free bytes on the volume (counts the FAT).
    pub fn free_bytes(&mut self) -> u64 {
        let mut free = 0u64;
        for c in 2..self.clusters + 2 {
            if self.fat_get(c) == Ok(FREE) {
                free += 1;
            }
        }
        free * self.cluster_bytes() as u64
    }

    pub fn total_bytes(&self) -> u64 {
        self.clusters as u64 * self.cluster_bytes() as u64
    }

    /// The sector and byte offset of entry `index` in directory `dir`,
    /// growing the directory when `grow` is set.
    fn slot(&mut self, dir: u32, index: u32, grow: bool) -> Result<Option<(u32, usize)>, Error> {
        let per_cluster = self.cluster_bytes() / 32;
        let mut cluster = dir;
        for _ in 0..index / per_cluster {
            cluster = match self.next(cluster)? {
                Some(n) => n,
                None if grow => self.allocate(Some(cluster))?,
                None => return Ok(None),
            };
        }
        let within = index % per_cluster;
        Ok(Some((self.lba(cluster) + within / 16, (within % 16) as usize * 32)))
    }

    fn read_slot(&mut self, dir: u32, index: u32) -> Result<Option<[u8; 32]>, Error> {
        let Some((lba, off)) = self.slot(dir, index, false)? else {
            return Ok(None);
        };
        let mut s = [0u8; SECTOR];
        if !self.disk.read(lba, &mut s) {
            return Err(Error::Io);
        }
        let mut e = [0u8; 32];
        e.copy_from_slice(&s[off..off + 32]);
        Ok(Some(e))
    }

    fn write_slot(&mut self, dir: u32, index: u32, entry: &[u8; 32]) -> Result<(), Error> {
        let (lba, off) = self.slot(dir, index, true)?.ok_or(Error::Io)?;
        let mut s = [0u8; SECTOR];
        if !self.disk.read(lba, &mut s) {
            return Err(Error::Io);
        }
        s[off..off + 32].copy_from_slice(entry);
        if self.disk.write(lba, &s) {
            Ok(())
        } else {
            Err(Error::Io)
        }
    }

    /// Call `each` for every entry in `dir`, in order; stop when it returns
    /// false. Skips `.`, `..`, deleted entries and the volume label.
    pub fn walk(&mut self, dir: u32, each: &mut dyn FnMut(&Entry) -> bool) -> Result<(), Error> {
        let mut long = [0u8; NAME_MAX];
        let mut long_len = 0usize;
        let mut long_sum: Option<u8> = None;
        let mut lfn = 0u8;
        let mut index = 0u32;
        loop {
            let Some(e) = self.read_slot(dir, index)? else {
                return Ok(());
            };
            if e[0] == 0 {
                return Ok(());
            }
            index += 1;
            if e[0] == 0xe5 {
                long_sum = None;
                lfn = 0;
                continue;
            }
            if e[11] == ATTR_LFN {
                let seq = (e[0] & 0x1f) as usize;
                if e[0] & 0x40 != 0 {
                    long = [0; NAME_MAX];
                    long_len = 0;
                    long_sum = Some(e[13]);
                    lfn = 0;
                }
                lfn += 1;
                if seq == 0 || long_sum != Some(e[13]) {
                    long_sum = None;
                    continue;
                }
                let at = (seq - 1) * 13;
                for (k, off) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30].iter().enumerate() {
                    let ch = u16::from_le_bytes([e[*off], e[off + 1]]);
                    if ch == 0 || ch == 0xffff {
                        continue;
                    }
                    if at + k < NAME_MAX {
                        long[at + k] = if ch < 128 { ch as u8 } else { b'?' };
                        long_len = long_len.max(at + k + 1);
                    }
                }
                continue;
            }
            if e[11] & ATTR_VOLUME != 0 || e[0] == b'.' {
                long_sum = None;
                lfn = 0;
                continue;
            }
            let mut entry = Entry {
                name: [0; NAME_MAX],
                name_len: 0,
                dir: e[11] & ATTR_DIR != 0,
                size: le32(&e[28..]),
                cluster: le16(&e[26..]) | le16(&e[20..]) << 16,
                parent: dir,
                slot: index - 1,
                lfn: 0,
            };
            if long_sum == Some(lfn_checksum(&e[..11])) && long_len > 0 {
                entry.name[..long_len].copy_from_slice(&long[..long_len]);
                entry.name_len = long_len as u8;
                entry.lfn = lfn;
            } else {
                // 8.3, shown in lower case like most systems do.
                let lower = |b: u8, flag: u8| if e[12] & flag != 0 { b.to_ascii_lowercase() } else { b };
                let mut n = 0;
                for &b in e[..8].iter().filter(|&&b| b != b' ') {
                    entry.name[n] = lower(b, 0x08);
                    n += 1;
                }
                if e[8] != b' ' {
                    entry.name[n] = b'.';
                    n += 1;
                    for &b in e[8..11].iter().filter(|&&b| b != b' ') {
                        entry.name[n] = lower(b, 0x10);
                        n += 1;
                    }
                }
                entry.name_len = n as u8;
            }
            long_sum = None;
            lfn = 0;
            if !each(&entry) {
                return Ok(());
            }
        }
    }

    /// Up to `out.len()` entries of `dir`, folders first then by name.
    pub fn list(&mut self, dir: u32, out: &mut [Entry]) -> Result<usize, Error> {
        let mut n = 0;
        self.walk(dir, &mut |e| {
            if n < out.len() {
                out[n] = *e;
                n += 1;
            }
            n < out.len()
        })?;
        let items = &mut out[..n];
        // Insertion sort: folders first, then case-insensitive names.
        for i in 1..items.len() {
            let mut j = i;
            while j > 0 && before(&items[j], &items[j - 1]) {
                items.swap(j, j - 1);
                j -= 1;
            }
        }
        Ok(n)
    }

    pub fn find(&mut self, dir: u32, name: &[u8]) -> Result<Entry, Error> {
        let mut found = None;
        self.walk(dir, &mut |e| {
            if e.name().eq_ignore_ascii_case(name) {
                found = Some(*e);
                false
            } else {
                true
            }
        })?;
        found.ok_or(Error::NotFound)
    }

    /// The root as an `Entry`.
    pub fn root_entry(&self) -> Entry {
        let mut name = [0; NAME_MAX];
        name[0] = b'/';
        Entry {
            name,
            name_len: 1,
            dir: true,
            size: 0,
            cluster: self.root,
            parent: 0,
            slot: 0,
            lfn: 0,
        }
    }

    /// Look up a `/`-separated path from the root.
    pub fn open(&mut self, path: &[u8]) -> Result<Entry, Error> {
        let mut entry = self.root_entry();
        for part in path.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            if !entry.dir {
                return Err(Error::NotADirectory);
            }
            entry = self.find(entry.cluster, part)?;
        }
        Ok(entry)
    }

    /// Read from `entry` at `offset` into `buf`; returns the bytes read.
    pub fn read(&mut self, entry: &Entry, offset: u32, buf: &mut [u8]) -> Result<usize, Error> {
        if entry.dir || offset >= entry.size {
            return Ok(0);
        }
        let want = buf.len().min((entry.size - offset) as usize);
        let cb = self.cluster_bytes();
        let mut cluster = entry.cluster;
        for _ in 0..offset / cb {
            cluster = self.next(cluster)?.ok_or(Error::Io)?;
        }
        let mut pos = offset;
        let mut done = 0;
        let mut s = [0u8; SECTOR];
        while done < want {
            let within = pos % cb;
            let lba = self.lba(cluster) + within / SECTOR as u32;
            if !self.disk.read(lba, &mut s) {
                return Err(Error::Io);
            }
            let off = within as usize % SECTOR;
            let take = (SECTOR - off).min(want - done);
            buf[done..done + take].copy_from_slice(&s[off..off + take]);
            done += take;
            pos += take as u32;
            if pos % cb == 0 && done < want {
                cluster = self.next(cluster)?.ok_or(Error::Io)?;
            }
        }
        Ok(done)
    }

    /// The 8.3 name for `name` in `dir`: the name itself when it fits,
    /// otherwise `BASE~N.EXT`. Returns (short name, needs a long name).
    fn short_name(&mut self, dir: u32, name: &[u8]) -> Result<([u8; 11], bool), Error> {
        let dot = name.iter().rposition(|&b| b == b'.').filter(|&d| d > 0);
        let (base, ext) = match dot {
            Some(d) => (&name[..d], &name[d + 1..]),
            None => (name, &b""[..]),
        };
        let fits = !base.is_empty()
            && base.len() <= 8
            && ext.len() <= 3
            && name.iter().filter(|&&b| b == b'.').count() <= 1
            && name.iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b"_-~!#$%&'()@^{}".contains(&b) || b == b'.');
        let mut short = [b' '; 11];
        let clean = |b: u8| if b.is_ascii_alphanumeric() || b"_-~!#$%&'()@^{}".contains(&b) { b.to_ascii_uppercase() } else { b'_' };
        let mut n = 0;
        for &b in base.iter().filter(|&&b| b != b' ' && b != b'.') {
            if n < 8 {
                short[n] = clean(b);
                n += 1;
            }
        }
        if n == 0 {
            short[0] = b'_';
            n = 1;
        }
        for (k, &b) in ext.iter().filter(|&&b| b != b' ').take(3).enumerate() {
            short[8 + k] = clean(b);
        }
        if fits {
            return Ok((short, false));
        }
        for tail in 1..100u32 {
            let mut candidate = short;
            let digits: &[u8] = &[b'0' + (tail / 10) as u8, b'0' + (tail % 10) as u8];
            let digits = if tail < 10 { &digits[1..] } else { digits };
            let keep = (8 - 1 - digits.len()).min(n);
            candidate[keep] = b'~';
            candidate[keep + 1..keep + 1 + digits.len()].copy_from_slice(digits);
            for b in &mut candidate[keep + 1 + digits.len()..8] {
                *b = b' ';
            }
            let mut taken = false;
            let mut index = 0;
            loop {
                let Some(e) = self.read_slot(dir, index)? else { break };
                if e[0] == 0 {
                    break;
                }
                if e[0] != 0xe5 && e[11] != ATTR_LFN && e[..11] == candidate {
                    taken = true;
                    break;
                }
                index += 1;
            }
            if !taken {
                return Ok((candidate, true));
            }
        }
        Err(Error::Exists)
    }

    /// Find `count` consecutive free slots in `dir`.
    fn free_slots(&mut self, dir: u32, count: u32) -> Result<u32, Error> {
        let mut run_start = 0;
        let mut run = 0;
        let mut index = 0;
        loop {
            let e = self.read_slot(dir, index)?;
            match e {
                Some(e) if e[0] == 0xe5 => {}
                Some(e) if e[0] != 0 => {
                    run = 0;
                    index += 1;
                    continue;
                }
                // The end of the directory: everything after is free.
                _ => {
                    if run == 0 {
                        run_start = index;
                    }
                    return Ok(run_start);
                }
            }
            if run == 0 {
                run_start = index;
            }
            run += 1;
            index += 1;
            if run == count {
                return Ok(run_start);
            }
        }
    }

    fn create(&mut self, dir: u32, name: &[u8], attr: u8, cluster: u32, size: u32) -> Result<Entry, Error> {
        if name.is_empty() || name.len() > NAME_MAX - 1 || !name.iter().all(|&b| valid_char(b)) || name == b"." || name == b".." {
            return Err(Error::BadName);
        }
        if self.find(dir, name).is_ok() {
            return Err(Error::Exists);
        }
        let (short, long) = self.short_name(dir, name)?;
        let parts = if long { name.len().div_ceil(13) as u32 } else { 0 };
        let start = self.free_slots(dir, parts + 1)?;
        let sum = lfn_checksum(&short);
        for p in 0..parts {
            // Long entries are stored last part first.
            let seq = parts - p;
            let mut e = [0u8; 32];
            e[0] = seq as u8 | if p == 0 { 0x40 } else { 0 };
            e[11] = ATTR_LFN;
            e[13] = sum;
            for (k, off) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30].iter().enumerate() {
                let i = (seq as usize - 1) * 13 + k;
                let ch: u16 = match i.cmp(&name.len()) {
                    core::cmp::Ordering::Less => name[i] as u16,
                    core::cmp::Ordering::Equal => 0,
                    core::cmp::Ordering::Greater => 0xffff,
                };
                e[*off..off + 2].copy_from_slice(&ch.to_le_bytes());
            }
            self.write_slot(dir, start + p, &e)?;
        }
        let mut e = [0u8; 32];
        e[..11].copy_from_slice(&short);
        e[11] = attr;
        // 2026-01-01 00:00 for every stamp.
        let date: u16 = (46 << 9) | (1 << 5) | 1;
        for at in [16, 18, 24] {
            e[at..at + 2].copy_from_slice(&date.to_le_bytes());
        }
        e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        self.write_slot(dir, start + parts, &e)?;
        self.find(dir, name)
    }

    fn write_chain(&mut self, data: &[u8]) -> Result<u32, Error> {
        if data.is_empty() {
            return Ok(0);
        }
        let cb = self.cluster_bytes() as usize;
        let mut first = 0;
        let mut previous = None;
        for chunk in data.chunks(cb) {
            let c = match self.allocate(previous) {
                Ok(c) => c,
                Err(e) => {
                    if first != 0 {
                        let _ = self.free_chain(first);
                    }
                    return Err(e);
                }
            };
            if first == 0 {
                first = c;
            }
            for (i, part) in chunk.chunks(SECTOR).enumerate() {
                let mut s = [0u8; SECTOR];
                s[..part.len()].copy_from_slice(part);
                if !self.disk.write(self.lba(c) + i as u32, &s) {
                    if first != 0 {
                        let _ = self.free_chain(first);
                    }
                    return Err(Error::Io);
                }
            }
            previous = Some(c);
        }
        Ok(first)
    }

    /// Create or replace the file `name` in `dir` with `data`.
    pub fn write_file(&mut self, dir: u32, name: &[u8], data: &[u8]) -> Result<Entry, Error> {
        if let Ok(old) = self.find(dir, name) {
            if old.dir {
                return Err(Error::Exists);
            }
            let first = self.write_chain(data)?;
            let update = (|| -> Result<(), Error> {
                let mut e = self.read_slot(dir, old.slot)?.ok_or(Error::Io)?;
                e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
                e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
                e[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
                self.write_slot(dir, old.slot, &e)
            })();
            if let Err(err) = update {
                if first != 0 {
                    let _ = self.free_chain(first);
                }
                return Err(err);
            }
            if old.cluster >= 2 {
                self.free_chain(old.cluster)?;
            }
            if !self.disk.sync() {
                return Err(Error::Io);
            }
            return self.find(dir, name);
        }
        let first = self.write_chain(data)?;
        match self.create(dir, name, 0x20, first, data.len() as u32) {
            Ok(e) => {
                if !self.disk.sync() {
                    return Err(Error::Io);
                }
                Ok(e)
            }
            Err(e) => {
                if first != 0 {
                    let _ = self.free_chain(first);
                }
                Err(e)
            }
        }
    }

    pub fn mkdir(&mut self, dir: u32, name: &[u8]) -> Result<Entry, Error> {
        if self.find(dir, name).is_ok() {
            return Err(Error::Exists);
        }
        let c = self.allocate(None)?;
        let mut dot = [b' '; 32];
        dot[11..].fill(0);
        dot[0] = b'.';
        dot[11] = ATTR_DIR;
        dot[26..28].copy_from_slice(&(c as u16).to_le_bytes());
        dot[20..22].copy_from_slice(&((c >> 16) as u16).to_le_bytes());
        let mut dotdot = dot;
        dotdot[1] = b'.';
        let parent = if dir == self.root { 0 } else { dir };
        dotdot[26..28].copy_from_slice(&(parent as u16).to_le_bytes());
        dotdot[20..22].copy_from_slice(&((parent >> 16) as u16).to_le_bytes());
        let res = (|| -> Result<Entry, Error> {
            self.write_slot(c, 0, &dot)?;
            self.write_slot(c, 1, &dotdot)?;
            self.create(dir, name, ATTR_DIR, c, 0)
        })();
        match res {
            Ok(e) => {
                if !self.disk.sync() {
                    return Err(Error::Io);
                }
                Ok(e)
            }
            Err(err) => {
                let _ = self.free_chain(c);
                Err(err)
            }
        }
    }

    /// Delete a file, or a folder that is empty.
    pub fn remove(&mut self, entry: &Entry) -> Result<(), Error> {
        if entry.dir {
            let mut empty = true;
            self.walk(entry.cluster, &mut |_| {
                empty = false;
                false
            })?;
            if !empty {
                return Err(Error::NotEmpty);
            }
        }
        let first = entry.slot - entry.lfn as u32;
        for index in first..=entry.slot {
            let mut e = self.read_slot(entry.parent, index)?.ok_or(Error::Io)?;
            e[0] = 0xe5;
            self.write_slot(entry.parent, index, &e)?;
        }
        if entry.cluster >= 2 {
            self.free_chain(entry.cluster)?;
        }
        if !self.disk.sync() {
            return Err(Error::Io);
        }
        Ok(())
    }

    /// Rename or move `src` into `dst_dir` as `dst_name`. If `dst_name` already
    /// exists as a regular file (and `src` is a file), replaces it atomically
    /// by repointing the destination directory entry before freeing old clusters.
    pub fn rename(&mut self, src: &Entry, dst_dir: u32, dst_name: &[u8]) -> Result<Entry, Error> {
        if src.dir && dst_dir == src.cluster {
            return Err(Error::BadName);
        }
        if let Ok(existing) = self.find(dst_dir, dst_name) {
            if existing.parent == src.parent && existing.slot == src.slot {
                return Ok(existing);
            }
            if existing.dir || src.dir {
                return Err(Error::Exists);
            }
            // Atomic file replacement: point destination entry at src's chain.
            let mut e = self.read_slot(dst_dir, existing.slot)?.ok_or(Error::Io)?;
            e[20..22].copy_from_slice(&((src.cluster >> 16) as u16).to_le_bytes());
            e[26..28].copy_from_slice(&(src.cluster as u16).to_le_bytes());
            e[28..32].copy_from_slice(&src.size.to_le_bytes());
            self.write_slot(dst_dir, existing.slot, &e)?;
            let first = src.slot - src.lfn as u32;
            for index in first..=src.slot {
                let mut old_slot = self.read_slot(src.parent, index)?.ok_or(Error::Io)?;
                old_slot[0] = 0xe5;
                self.write_slot(src.parent, index, &old_slot)?;
            }
            if existing.cluster >= 2 && existing.cluster != src.cluster {
                self.free_chain(existing.cluster)?;
            }
            if !self.disk.sync() {
                return Err(Error::Io);
            }
            return self.find(dst_dir, dst_name);
        }

        let attr = if src.dir { ATTR_DIR } else { 0x20 };
        let created = self.create(dst_dir, dst_name, attr, src.cluster, src.size)?;
        let first = src.slot - src.lfn as u32;
        for index in first..=src.slot {
            let mut old_slot = self.read_slot(src.parent, index)?.ok_or(Error::Io)?;
            old_slot[0] = 0xe5;
            self.write_slot(src.parent, index, &old_slot)?;
        }
        if src.dir && dst_dir != src.parent {
            if let Some(mut dotdot) = self.read_slot(src.cluster, 1)? {
                let parent = if dst_dir == self.root { 0 } else { dst_dir };
                dotdot[26..28].copy_from_slice(&(parent as u16).to_le_bytes());
                dotdot[20..22].copy_from_slice(&((parent >> 16) as u16).to_le_bytes());
                self.write_slot(src.cluster, 1, &dotdot)?;
            }
        }
        if !self.disk.sync() {
            return Err(Error::Io);
        }
        Ok(created)
    }
}

fn before(a: &Entry, b: &Entry) -> bool {
    if a.dir != b.dir {
        return a.dir;
    }
    let (x, y) = (a.name(), b.name());
    for (p, q) in x.iter().zip(y) {
        let (p, q) = (p.to_ascii_lowercase(), q.to_ascii_lowercase());
        if p != q {
            return p < q;
        }
    }
    x.len() < y.len()
}
