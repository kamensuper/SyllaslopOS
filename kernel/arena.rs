//! A bump allocator over one stretch of otherwise unused RAM. The kernel
//! has no heap; large, long-lived tables (the game's level data and
//! texture cache, Wander's download buffer) are carved from here once and
//! never freed. `ram()` is the kernel's one arena, set up at boot by
//! `init_ram` over the largest free span above the kernel, its modules
//! and the boot information.

use core::mem::{align_of, size_of};

/// Types whose all-zero bit pattern is a valid value.
///
/// # Safety
/// Implement only for plain data: integers, bools, arrays and structs of
/// such, and enums whose first variant has discriminant zero.
pub unsafe trait Zeroable: Sized {}

macro_rules! zeroable {
    ($($t:ty),*) => { $(unsafe impl Zeroable for $t {})* };
}
zeroable!(u8, i8, u16, i16, u32, i32, u64, i64, usize, bool);
unsafe impl<T: Zeroable, const N: usize> Zeroable for [T; N] {}

pub struct Arena {
    next: usize,
    end: usize,
}

impl Arena {
    pub const fn empty() -> Self {
        Self { next: 0, end: 0 }
    }

    /// # Safety
    /// `start..end` must be mapped, writable RAM that nothing else uses for
    /// the rest of the kernel's life.
    pub unsafe fn new(start: usize, end: usize) -> Self {
        Self {
            next: start,
            end: end.max(start),
        }
    }

    /// An arena over leaked host memory, for the host tests.
    #[cfg(test)]
    pub fn leak(bytes: usize) -> Self {
        let memory = Vec::leak(vec![0u8; bytes]);
        let start = memory.as_mut_ptr() as usize;
        // SAFETY: the leaked buffer is never freed or used elsewhere.
        unsafe { Self::new(start, start + bytes) }
    }

    pub fn remaining(&self) -> usize {
        self.end - self.next
    }

    fn raw(&mut self, size: usize, align: usize) -> Option<*mut u8> {
        let start = self.next.checked_add(align - 1)? & !(align - 1);
        let end = start.checked_add(size)?;
        if end > self.end {
            return None;
        }
        self.next = end;
        Some(start as *mut u8)
    }

    /// A zeroed `T`, or `None` when the arena is exhausted.
    pub fn take<T: Zeroable>(&mut self) -> Option<&'static mut T> {
        let size = size_of::<T>();
        let pointer = self.raw(size.max(1), align_of::<T>())?;
        // SAFETY: `raw` returned an exclusive, aligned, in-bounds region of
        // `size` bytes, and all-zero is a valid `T`.
        unsafe {
            pointer.write_bytes(0, size);
            Some(&mut *pointer.cast::<T>())
        }
    }

    /// `len` zeroed values.
    pub fn slice<T: Zeroable>(&mut self, len: usize) -> Option<&'static mut [T]> {
        let size = size_of::<T>().checked_mul(len)?;
        let pointer = self.raw(size.max(1), align_of::<T>())?;
        // SAFETY: as in `take`, for `len` consecutive values.
        unsafe {
            pointer.write_bytes(0, size);
            Some(core::slice::from_raw_parts_mut(pointer.cast::<T>(), len))
        }
    }
}

#[cfg(target_os = "none")]
static mut RAM: Arena = Arena::empty();

/// The kernel's arena over free RAM (empty until `init_ram`).
#[cfg(target_os = "none")]
pub fn ram() -> &'static mut Arena {
    // SAFETY: the kernel runs on one core and never re-enters an
    // allocation; every caller takes what it needs and returns.
    unsafe { &mut *core::ptr::addr_of_mut!(RAM) }
}

/// # Safety
/// As for `Arena::new`; call once, before anything allocates.
#[cfg(target_os = "none")]
pub unsafe fn init_ram(start: usize, end: usize) {
    *ram() = unsafe { Arena::new(start, end) };
}

/// On the host the arena makes itself (see `ram`).
///
/// # Safety
/// Always safe on the host; kept unsafe to match the kernel's signature.
#[cfg(not(target_os = "none"))]
pub unsafe fn init_ram(_start: usize, _end: usize) {}

/// On the host each test thread gets its own 32 MiB arena, made on first use.
#[cfg(not(target_os = "none"))]
pub fn ram() -> &'static mut Arena {
    std::thread_local! {
        static RAM: core::cell::Cell<*mut Arena> = const { core::cell::Cell::new(core::ptr::null_mut()) };
    }
    RAM.with(|cell| {
        if cell.get().is_null() {
            let memory = std::vec::Vec::leak(std::vec![0u8; 32 << 20]);
            let start = memory.as_mut_ptr() as usize;
            // SAFETY: the leaked buffer belongs to this thread's arena alone.
            let arena = unsafe { Arena::new(start, start + memory.len()) };
            cell.set(std::boxed::Box::leak(std::boxed::Box::new(arena)));
        }
        // SAFETY: one arena per thread, leaked, handed out only on this thread.
        unsafe { &mut *cell.get() }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocations_are_aligned_zeroed_and_bounded() {
        let mut arena = Arena::leak(4096);
        let byte = arena.slice::<u8>(3).unwrap();
        byte[0] = 9;
        let words = arena.slice::<u64>(4).unwrap();
        assert_eq!(words.as_ptr() as usize % 8, 0);
        assert!(words.iter().all(|&w| w == 0));
        let table = arena.take::<[u32; 16]>().unwrap();
        assert_eq!(table[15], 0);
        assert!(arena.slice::<u8>(8192).is_none());
        assert!(arena.remaining() < 4096 - 3 - 32 - 64);
    }
}
