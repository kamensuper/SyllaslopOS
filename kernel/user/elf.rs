//! Reading static ELF64 programs: the header checks and the loadable
//! segments. The kernel maps and fills the segments (see `user::load`).

use super::memory::{USER_BASE, USER_END};

pub const MAX_SEGMENTS: usize = 8;
/// The most memory one program's segments may take.
pub const MAX_IMAGE: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub write: bool,
    pub exec: bool,
}

#[derive(Debug)]
pub struct Image {
    pub entry: u64,
    pub segments: [Segment; MAX_SEGMENTS],
    pub count: usize,
}

impl Image {
    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.count]
    }

    /// The first address above every segment.
    pub fn end(&self) -> u64 {
        self.segments().iter().map(|s| s.vaddr + s.memsz).max().unwrap_or(USER_BASE)
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Check a program. `head` holds the start of the file (enough for the
/// program headers); `file_len` is the whole file's size. Segments must
/// fit in `[USER_BASE, limit)`.
pub fn parse(head: &[u8], file_len: u64, limit: u64) -> Result<Image, &'static str> {
    const NOT: &str = "not a SyllaslopOS program (an x86-64 ELF executable)";
    if head.get(..4) != Some(b"\x7fELF") {
        return Err(NOT);
    }
    if head.get(4) != Some(&2) || head.get(5) != Some(&1) {
        return Err("not a 64-bit little-endian ELF file");
    }
    if u16_at(head, 16) != Some(2) {
        return Err("not a static executable (ELF type EXEC)");
    }
    if u16_at(head, 18) != Some(0x3e) {
        return Err("built for another processor (not x86-64)");
    }
    let entry = u64_at(head, 24).ok_or(NOT)?;
    let phoff = u64_at(head, 32).ok_or(NOT)? as usize;
    let phentsize = u16_at(head, 54).ok_or(NOT)? as usize;
    let phnum = u16_at(head, 56).ok_or(NOT)? as usize;
    if phentsize != 56 || phnum == 0 {
        return Err("bad program headers");
    }
    let table_end = phoff.checked_add(phnum * 56).ok_or("bad program headers")?;
    if table_end > head.len() {
        return Err("program headers lie beyond the first 4 KiB");
    }
    let mut image = Image { entry, segments: [Segment::default(); MAX_SEGMENTS], count: 0 };
    let mut total = 0u64;
    for i in 0..phnum {
        let h = &head[phoff + i * 56..phoff + (i + 1) * 56];
        if u32_at(h, 0) != Some(1) {
            continue; // only PT_LOAD matters
        }
        let flags = u32_at(h, 4).unwrap_or(0);
        let s = Segment {
            offset: u64_at(h, 8).unwrap_or(0),
            vaddr: u64_at(h, 16).unwrap_or(0),
            filesz: u64_at(h, 32).unwrap_or(0),
            memsz: u64_at(h, 40).unwrap_or(0),
            write: flags & 2 != 0,
            exec: flags & 1 != 0,
        };
        if s.memsz == 0 {
            continue;
        }
        if s.filesz > s.memsz || s.offset.checked_add(s.filesz).is_none_or(|e| e > file_len) {
            return Err("a segment lies outside the file");
        }
        let end = s.vaddr.checked_add(s.memsz).ok_or("a segment wraps around")?;
        if s.vaddr < USER_BASE || end > limit {
            return Err("a segment lies outside the program area (link with user/link.ld)");
        }
        if s.write && s.exec {
            return Err("a segment is both writable and executable");
        }
        total += s.memsz;
        if total > MAX_IMAGE {
            return Err("the program is too large (64 MiB at most)");
        }
        if image.count == MAX_SEGMENTS {
            return Err("too many segments");
        }
        image.segments[image.count] = s;
        image.count += 1;
    }
    if image.count == 0 {
        return Err("the program has nothing to load");
    }
    if !image.segments().iter().any(|s| s.exec && (s.vaddr..s.vaddr + s.memsz).contains(&entry)) {
        return Err("the entry point is not in executable code");
    }
    let _ = USER_END;
    Ok(image)
}

/// Lay out argc, argv, an empty environment and an empty auxiliary
/// vector below `top`, as the System V ABI wants at a program's start.
/// `out` is the memory just below `top`. Returns the start `rsp` (16-byte
/// aligned) and the address of argv.
pub fn initial_stack(top: u64, args: &[&[u8]], out: &mut [u8]) -> Option<(u64, u64)> {
    let base = top.checked_sub(out.len() as u64)?;
    let mut at = top;
    let mut pointers = [0u64; 32];
    if args.len() > pointers.len() {
        return None;
    }
    for (i, a) in args.iter().enumerate().rev() {
        at = at.checked_sub(a.len() as u64 + 1)?;
        if at < base {
            return None;
        }
        let o = (at - base) as usize;
        out[o..o + a.len()].copy_from_slice(a);
        out[o + a.len()] = 0;
        pointers[i] = at;
    }
    let n = args.len() as u64;
    // argc, argv[n], NULL, envp NULL, AT_NULL pair.
    let words = 1 + n + 1 + 1 + 2;
    let rsp = ((at & !15).checked_sub(words * 8)?) & !15;
    if rsp < base {
        return None;
    }
    let mut put = |addr: u64, v: u64| {
        let o = (addr - base) as usize;
        out[o..o + 8].copy_from_slice(&v.to_le_bytes());
    };
    put(rsp, n);
    for i in 0..args.len() {
        put(rsp + 8 + 8 * i as u64, pointers[i]);
    }
    for k in 0..4 {
        put(rsp + 8 + 8 * n + 8 * k, 0);
    }
    Some((rsp, rsp + 8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn program(segments: &[(u32, u64, u64, u64, u64)], entry: u64) -> Vec<u8> {
        let mut f = std::vec![0u8; 64 + 56 * segments.len()];
        f[..4].copy_from_slice(b"\x7fELF");
        f[4] = 2;
        f[5] = 1;
        f[16..18].copy_from_slice(&2u16.to_le_bytes());
        f[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
        f[24..32].copy_from_slice(&entry.to_le_bytes());
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        f[56..58].copy_from_slice(&(segments.len() as u16).to_le_bytes());
        for (i, &(flags, off, va, fs, ms)) in segments.iter().enumerate() {
            let h = 64 + 56 * i;
            f[h..h + 4].copy_from_slice(&1u32.to_le_bytes());
            f[h + 4..h + 8].copy_from_slice(&flags.to_le_bytes());
            f[h + 8..h + 16].copy_from_slice(&off.to_le_bytes());
            f[h + 16..h + 24].copy_from_slice(&va.to_le_bytes());
            f[h + 32..h + 40].copy_from_slice(&fs.to_le_bytes());
            f[h + 40..h + 48].copy_from_slice(&ms.to_le_bytes());
        }
        f
    }

    #[test]
    fn good_programs_parse_and_bad_ones_are_refused() {
        let code = USER_BASE + 0x40_0000;
        let f = program(&[(5, 0, code, 0x200, 0x200), (6, 0x1000, code + 0x1000, 0x10, 0x3000)], code + 0x10);
        let img = parse(&f, 0x2000, USER_END).unwrap();
        assert_eq!(img.count, 2);
        assert!(img.segments[0].exec && !img.segments[0].write);
        assert!(img.segments[1].write && !img.segments[1].exec);
        assert_eq!(img.end(), code + 0x4000);
        assert!(parse(b"MZ\x90\x00", 4, USER_END).unwrap_err().contains("not a SyllaslopOS program"));
        let low = program(&[(5, 0, 0x40_0000, 0x10, 0x10)], 0x40_0000);
        assert!(parse(&low, 0x100, USER_END).unwrap_err().contains("outside the program area"));
        let wx = program(&[(7, 0, code, 0x10, 0x10)], code);
        assert!(parse(&wx, 0x100, USER_END).unwrap_err().contains("writable and executable"));
        let past = program(&[(5, 0, code, 0x2000, 0x2000)], code);
        assert!(parse(&past, 0x100, USER_END).unwrap_err().contains("outside the file"));
        let entry = program(&[(5, 0, code, 0x10, 0x10)], code + 0x100);
        assert!(parse(&entry, 0x100, USER_END).unwrap_err().contains("entry point"));
        let mut lib = program(&[(5, 0, code, 0x10, 0x10)], code);
        lib[16] = 3;
        assert!(parse(&lib, 0x100, USER_END).unwrap_err().contains("static executable"));
    }

    #[test]
    fn the_initial_stack_follows_the_sysv_layout() {
        let top = 0x7ff0_0000u64;
        let mut page = [0u8; 4096];
        let (rsp, argv) = initial_stack(top, &[b"hello", b"a b"], &mut page).unwrap();
        assert_eq!(rsp % 16, 0);
        assert_eq!(argv, rsp + 8);
        let base = top - 4096;
        let word = |a: u64| u64::from_le_bytes(page[(a - base) as usize..][..8].try_into().unwrap());
        assert_eq!(word(rsp), 2);
        let s0 = word(rsp + 8);
        let s1 = word(rsp + 16);
        assert_eq!(word(rsp + 24), 0);
        assert_eq!(&page[(s0 - base) as usize..][..6], b"hello\0");
        assert_eq!(&page[(s1 - base) as usize..][..4], b"a b\0");
        assert_eq!(s1 + 4, top);
        let big = [&[b'x'; 4000][..], &[b'y'; 200][..]];
        assert!(initial_stack(top, &big, &mut page).is_none());
    }
}
