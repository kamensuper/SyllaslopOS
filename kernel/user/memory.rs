//! Memory for user programs: a pool of 4 KiB frames, and the page tables
//! of one process's window of the address space.
//!
//! The boot tables map physical 0-256 MiB at VA 0 through `low_pdpt[0]`,
//! without the USER bit. A process owns VA 1-2 GiB: its own page
//! directory goes into `low_pdpt[1]` while it runs. Addresses below 2 GiB
//! keep programs in the ordinary small code model.
//!
//! Frames come from the RAM arena, which the kernel reaches through the
//! identity map, so a frame's physical address is also the address the
//! kernel uses to touch it (and on the host, simply a pointer).

use crate::arena::Zeroable;

pub const PAGE: u64 = 4096;
pub const USER_BASE: u64 = 0x4000_0000;
pub const USER_END: u64 = 0x8000_0000;
pub const PRESENT: u64 = 1;
pub const WRITABLE: u64 = 2;
pub const USER: u64 = 4;
pub const NO_EXEC: u64 = 1 << 63;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const ENTRIES: usize = 512;
/// The most frames the pool can track.
pub const MAX_FRAMES: usize = 8192;

#[repr(C, align(4096))]
pub struct Page(pub [u8; 4096]);

// SAFETY: all-zero bytes are a valid page.
unsafe impl Zeroable for Page {}

/// A free-list of 4 KiB frames.
pub struct Frames {
    base: u64,
    count: usize,
    free: [u16; MAX_FRAMES],
    top: usize,
}

impl Frames {
    pub const fn empty() -> Self {
        Self { base: 0, count: 0, free: [0; MAX_FRAMES], top: 0 }
    }

    /// Manage `pages`, which must stay reserved for this pool.
    pub fn new(pages: &'static mut [Page]) -> Self {
        let count = pages.len().min(MAX_FRAMES);
        let mut f = Self { base: pages.as_mut_ptr() as u64, count, free: [0; MAX_FRAMES], top: count };
        for i in 0..count {
            // Hand out low frames first.
            f.free[i] = (count - 1 - i) as u16;
        }
        f
    }

    pub fn total(&self) -> usize {
        self.count
    }

    pub fn available(&self) -> usize {
        self.top
    }

    /// A zeroed frame.
    pub fn alloc(&mut self) -> Option<u64> {
        if self.top == 0 {
            return None;
        }
        self.top -= 1;
        let addr = self.base + u64::from(self.free[self.top]) * PAGE;
        bytes(addr).fill(0);
        Some(addr)
    }

    pub fn release(&mut self, addr: u64) {
        let index = (addr - self.base) / PAGE;
        debug_assert!(addr >= self.base && (index as usize) < self.count && addr % PAGE == 0);
        if self.top < self.count {
            self.free[self.top] = index as u16;
            self.top += 1;
        }
    }
}

fn table(addr: u64) -> &'static mut [u64; ENTRIES] {
    // SAFETY: page-table frames come from the pool and are reachable at
    // their own address; only the owning `Space` touches them.
    unsafe { &mut *(addr as *mut [u64; ENTRIES]) }
}

/// The 4 KiB behind a frame address.
pub fn bytes(addr: u64) -> &'static mut [u8; 4096] {
    // SAFETY: as for `table`: a pool frame, reachable at its own address.
    unsafe { &mut *(addr as *mut [u8; 4096]) }
}

/// Whether `[va, va + len)` lies inside the user window.
pub fn user_range(va: u64, len: u64) -> bool {
    va >= USER_BASE && va <= USER_END && len <= USER_END - va
}

/// One process's pages: a page directory for VA 1-2 GiB.
pub struct Space {
    pub root: u64,
    /// Leaf pages mapped.
    pub pages: usize,
}

impl Space {
    pub const NONE: Self = Self { root: 0, pages: 0 };

    pub fn new(frames: &mut Frames) -> Option<Self> {
        Some(Self { root: frames.alloc()?, pages: 0 })
    }

    fn slot(va: u64) -> (usize, usize) {
        let off = va - USER_BASE;
        (((off >> 21) & 511) as usize, ((off >> 12) & 511) as usize)
    }

    fn leaf(&self, va: u64) -> Option<&'static mut u64> {
        if self.root == 0 || !user_range(va, 1) || va == USER_END {
            return None;
        }
        let (d, t) = Self::slot(va);
        let pde = table(self.root)[d];
        if pde & PRESENT == 0 {
            return None;
        }
        Some(&mut table(pde & ADDRESS)[t])
    }

    /// Map a fresh zeroed page at `va` (page-aligned) with `flags`
    /// (WRITABLE and/or NO_EXEC). Mapping a page twice keeps its frame and
    /// widens the permissions. Returns the frame.
    pub fn map(&mut self, frames: &mut Frames, va: u64, flags: u64) -> Option<u64> {
        if va % PAGE != 0 || !user_range(va, PAGE) || va + PAGE > USER_END {
            return None;
        }
        let (d, t) = Self::slot(va);
        let dir = table(self.root);
        if dir[d] & PRESENT == 0 {
            dir[d] = frames.alloc()? | PRESENT | WRITABLE | USER;
        }
        let entry = &mut table(dir[d] & ADDRESS)[t];
        let flags = flags & (WRITABLE | NO_EXEC);
        if *entry & PRESENT != 0 {
            let old = *entry;
            let writable = (old | flags) & WRITABLE;
            let no_exec = old & flags & NO_EXEC;
            *entry = (old & ADDRESS) | PRESENT | USER | writable | no_exec;
            return Some(old & ADDRESS);
        }
        let frame = frames.alloc()?;
        *entry = frame | PRESENT | USER | flags;
        self.pages += 1;
        Some(frame)
    }

    /// The frame and flags behind `va`.
    pub fn translate(&self, va: u64) -> Option<(u64, u64)> {
        let e = *self.leaf(va)?;
        (e & PRESENT != 0).then_some(((e & ADDRESS) + (va % PAGE), e & !ADDRESS))
    }

    /// Whether the program may read (or, with `write`, write) all of
    /// `[va, va + len)`.
    pub fn check(&self, va: u64, len: u64, write: bool) -> bool {
        if len == 0 {
            return true;
        }
        if !user_range(va, len) {
            return false;
        }
        let mut page = va & !(PAGE - 1);
        while page < va + len {
            match self.translate(page) {
                Some((_, f)) if f & USER != 0 && (!write || f & WRITABLE != 0) => {}
                _ => return false,
            }
            page += PAGE;
        }
        true
    }

    /// Copy between program memory and `buf` page by page; with `into`
    /// the bytes go to the program. Permissions are not checked here.
    fn copy(&self, va: u64, buf: &mut [u8], into: bool) -> bool {
        let mut done = 0;
        while done < buf.len() {
            let at = va + done as u64;
            let Some((frame, _)) = self.translate(at) else {
                return false;
            };
            let off = (at % PAGE) as usize;
            let n = (PAGE as usize - off).min(buf.len() - done);
            let page = bytes(frame - off as u64);
            if into {
                page[off..off + n].copy_from_slice(&buf[done..done + n]);
            } else {
                buf[done..done + n].copy_from_slice(&page[off..off + n]);
            }
            done += n;
        }
        true
    }

    /// Read program memory the program could read itself.
    pub fn read(&self, va: u64, out: &mut [u8]) -> bool {
        self.check(va, out.len() as u64, false) && self.copy(va, out, false)
    }

    /// Write program memory the program could write itself.
    pub fn write(&self, va: u64, data: &[u8]) -> bool {
        self.check(va, data.len() as u64, true) && self.load(va, data)
    }

    /// Write program memory regardless of permissions (loading).
    pub fn load(&self, va: u64, data: &[u8]) -> bool {
        let n = data.len();
        // SAFETY: `copy` only reads `buf` when copying into the program.
        let buf = unsafe { core::slice::from_raw_parts_mut(data.as_ptr() as *mut u8, n) };
        self.copy(va, buf, true)
    }

    /// Read a NUL-terminated string of at most `out.len()` bytes.
    pub fn read_c_string<'a>(&self, va: u64, out: &'a mut [u8]) -> Option<&'a [u8]> {
        for i in 0..out.len() {
            let mut b = [0u8];
            if !self.read(va + i as u64, &mut b) {
                return None;
            }
            if b[0] == 0 {
                return Some(&out[..i]);
            }
            out[i] = b[0];
        }
        None
    }

    /// Return every frame, tables included, to the pool.
    pub fn destroy(&mut self, frames: &mut Frames) {
        if self.root == 0 {
            return;
        }
        let dir = table(self.root);
        for pde in dir.iter_mut() {
            if *pde & PRESENT == 0 {
                continue;
            }
            let pt = table(*pde & ADDRESS);
            for pte in pt.iter_mut() {
                if *pte & PRESENT != 0 {
                    frames.release(*pte & ADDRESS);
                    *pte = 0;
                }
            }
            frames.release(*pde & ADDRESS);
            *pde = 0;
        }
        frames.release(self.root);
        self.root = 0;
        self.pages = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(n: usize) -> Frames {
        let v: std::vec::Vec<Page> = (0..n).map(|_| Page([0; 4096])).collect();
        Frames::new(std::vec::Vec::leak(v))
    }

    #[test]
    fn spaces_map_check_copy_and_free() {
        let mut f = std::boxed::Box::new(pool(64));
        let mut s = Space::new(&mut f).unwrap();
        assert_eq!(f.available(), 63);
        let code = USER_BASE + 0x40_0000;
        s.map(&mut f, code, 0).unwrap();
        s.map(&mut f, code + PAGE, WRITABLE | NO_EXEC).unwrap();
        assert_eq!(s.pages, 2);
        assert_eq!(f.available(), 60); // directory, table, two pages
        assert!(s.check(code, 2 * PAGE, false));
        assert!(!s.check(code, 10, true));
        assert!(s.check(code + PAGE, 10, true));
        assert!(!s.check(code + 2 * PAGE, 1, false));
        assert!(!s.check(0x1000, 1, false));
        assert!(!s.check(USER_END - 1, 2, false));
        assert!(s.load(code + PAGE - 3, b"hello"));
        let mut got = [0u8; 5];
        assert!(s.read(code + PAGE - 3, &mut got));
        assert_eq!(&got, b"hello");
        assert!(!s.write(code, b"x"));
        assert!(s.write(code + PAGE, b"hi\0"));
        let mut buf = [0u8; 16];
        assert_eq!(s.read_c_string(code + PAGE, &mut buf), Some(&b"hi"[..]));
        let (_, flags) = s.translate(code + PAGE).unwrap();
        assert!(flags & NO_EXEC != 0 && flags & USER != 0);
        // Mapping again widens permissions and keeps the bytes.
        s.map(&mut f, code, WRITABLE).unwrap();
        assert!(s.check(code, 1, true));
        assert_eq!(s.pages, 2);
        s.destroy(&mut f);
        assert_eq!(f.available(), 64);
        assert!(s.translate(code).is_none());
    }

    #[test]
    fn the_pool_runs_out_cleanly() {
        let mut f = std::boxed::Box::new(pool(3));
        let mut s = Space::new(&mut f).unwrap();
        assert!(s.map(&mut f, USER_BASE, 0).is_some());
        assert!(s.map(&mut f, USER_BASE + PAGE, 0).is_none());
        s.destroy(&mut f);
        assert_eq!(f.available(), 3);
        assert!(s.map(&mut f, USER_BASE + 1, 0).is_none());
    }
}
