//! The device window: the one gigabyte of kernel address space, starting at
//! `WINDOW`, through which the kernel reaches memory-mapped device registers
//! and the framebuffer. The boot stub provides its page directory
//! (`mmio_page_directory`, 512 leaves of 2 MiB) with every entry empty.
//!
//! Slots are handed out by convention, not by an allocator:
//!
//! - from 0 upward: the framebuffer aperture (`map_aperture`);
//! - 480 to 508: device registers, one 2 MiB page each (`map_device`);
//! - 509 and 511: ACPI tables, and 510: the local APIC, mapped by SMP
//!   bring-up through `map_device_slot`.
//!
//! The page attribute table lives here too, because it decides how the
//! leaves of this window are cached.

use core::arch::{asm, x86_64::__cpuid};
use core::ptr::{addr_of_mut, write_volatile};

pub const HUGE_PAGE: u64 = 2 * 1024 * 1024;
const WINDOW: u64 = 0xffff_ff00_0000_0000;
/// Physical addresses the window may map: the PCI hole below 4 GiB.
pub const MIN_MMIO: u64 = 0xc000_0000;
pub const MAX_MMIO: u64 = 0x1_0000_0000;

const PAT_MSR: u32 = 0x277;
const PAT_WRITE_COMBINING: u64 = 0x01;
/// PAT entry reprogrammed for write-combining. The boot tables select only
/// entry 0 (PAT, PCD and PWT clear), so no live mapping uses entry 7.
const WC_ENTRY: u64 = 7;
/// PCD and PWT: PAT entry 3, uncached at reset.
const UNCACHED: u64 = (1 << 4) | (1 << 3);
/// Present, writable, 2 MiB leaf.
const LEAF: u64 = 0x83;

extern "C" {
    static mut mmio_page_directory: [u64; 512];
}

/// How a mapping in the window is cached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Caching {
    WriteCombining,
    Uncached,
}

impl Caching {
    pub fn label(self) -> &'static str {
        match self {
            Self::WriteCombining => "write-combining",
            Self::Uncached => "uncached",
        }
    }
}

/// Window slots reserved for permanent device mappings.
const FIRST_DEVICE_SLOT: usize = 480;
const DEVICE_SLOT_COUNT: usize = 29; // slots 480..509
static mut DEVICE_PAGES: [u64; DEVICE_SLOT_COUNT] = [0; DEVICE_SLOT_COUNT];

/// Where the 2 MiB page at physical `page` goes among the device slots
/// recorded in `pages` (0 marks a free one): the slot that already maps it,
/// else the first free slot, with whether it still has to be mapped. `None`
/// when every slot holds another page.
fn device_slot(pages: &[u64], page: u64) -> Option<(usize, bool)> {
    for (i, &current) in pages.iter().enumerate() {
        if current == page {
            return Some((i, false));
        }
        if current == 0 {
            return Some((i, true));
        }
    }
    None
}

/// Map the 2 MiB page holding device registers at `phys` uncached (PCD|PWT,
/// PAT entry 3) into a dedicated slot in the device window and return its
/// virtual address. Reuses an existing slot if the same 2 MiB page is already
/// mapped, so multiple MMIO devices coexist without clobbering each other.
///
/// # Safety
/// `phys` must be a device's MMIO range below 4 GiB that is not RAM; call
/// on the boot CPU.
pub unsafe fn map_device(phys: u64) -> Option<*mut u8> {
    if !(MIN_MMIO..MAX_MMIO).contains(&phys) {
        return None;
    }
    let page = phys & !(HUGE_PAGE - 1);
    let table = addr_of_mut!(DEVICE_PAGES);
    let (i, fresh) = device_slot(&*table, page)?;
    let slot = (FIRST_DEVICE_SLOT + i) as u64;
    if fresh {
        let ptr = map_device_slot(phys, slot)?;
        (*table)[i] = page;
        return Some(ptr);
    }
    Some((WINDOW + slot * HUGE_PAGE + (phys - page)) as *mut u8)
}

/// As `map_device`, into window slot `slot` (510 holds the local APIC for
/// good).
///
/// # Safety
/// As `map_device`; `slot` must not be one the framebuffer uses.
pub unsafe fn map_device_slot(phys: u64, slot: u64) -> Option<*mut u8> {
    if !(MIN_MMIO..MAX_MMIO).contains(&phys) || slot > 511 {
        return None;
    }
    let page = phys & !(HUGE_PAGE - 1);
    let virtual_addr = write_leaf(slot, page, no_execute() | UNCACHED);
    Some((virtual_addr + (phys - page)) as *mut u8)
}

/// Map physical `start..end` at the bottom of the window with the caching
/// `cache` selects (see `write_combining_flags`) and return the address of
/// `start`. This is the framebuffer's mapping.
///
/// # Safety
/// `start` and `end` must be 2 MiB aligned, lie in `MIN_MMIO..=MAX_MMIO`,
/// cover no RAM and span fewer leaves than the first device slot. Call once,
/// on the boot CPU with interrupts masked and the entry stub's page tables
/// active.
pub unsafe fn map_aperture(start: u64, end: u64, cache: u64) -> *mut u8 {
    let nx = no_execute();
    // Write exclusively to virgin entries. The aperture does not alias the
    // initial RAM mapping, so a write-combining leaf here cannot conflict
    // with a cached alias of the same memory.
    for slot in 0..((end - start) / HUGE_PAGE) {
        write_leaf(slot, start + slot * HUGE_PAGE, nx | cache);
    }
    WINDOW as *mut u8
}

/// Point window slot `slot` at the 2 MiB page at `physical` and return the
/// slot's virtual address.
unsafe fn write_leaf(slot: u64, physical: u64, flags: u64) -> u64 {
    let entries = addr_of_mut!(mmio_page_directory).cast::<u64>();
    write_volatile(entries.add(slot as usize), physical | flags | LEAF);
    let virtual_addr = WINDOW + slot * HUGE_PAGE;
    asm!("invlpg [{}]", in(reg) virtual_addr, options(nostack, preserves_flags));
    virtual_addr
}

/// The no-execute bit when the CPU has it: nothing in the window is code.
unsafe fn no_execute() -> u64 {
    if __cpuid(0x8000_0001).edx & (1 << 20) != 0 {
        1 << 63
    } else {
        0
    }
}

/// Program PAT entry 7 for write-combining on an application processor so its
/// memory types match the boot CPU before it touches the framebuffer.
///
/// # Safety
/// Call once per AP in CPL0 with interrupts masked.
pub unsafe fn sync_ap_pat() {
    let _ = write_combining_flags();
}

/// Select write-combining through PAT entry 7, or fall back to UC when the
/// CPU has no PAT, and return the leaf flags that choose it.
///
/// # Safety
/// Requires CPL0 with interrupts masked.
pub unsafe fn write_combining_flags() -> (u64, Caching) {
    if __cpuid(1).edx & (1 << 16) == 0 {
        return (UNCACHED, Caching::Uncached);
    }
    let low: u32;
    let high: u32;
    asm!("rdmsr", in("ecx") PAT_MSR, out("eax") low, out("edx") high, options(nomem, nostack));
    let pat = u64::from(low) | (u64::from(high) << 32);
    let shift = WC_ENTRY * 8;
    let wanted = (pat & !(0xff << shift)) | (PAT_WRITE_COMBINING << shift);
    if wanted != pat {
        // No live translation selects this entry, so changing it cannot alter
        // the type of mapped memory. Flush caches and TLBs around the update.
        asm!("wbinvd", options(nostack, preserves_flags));
        asm!(
            "wrmsr",
            in("ecx") PAT_MSR,
            in("eax") wanted as u32,
            in("edx") (wanted >> 32) as u32,
            options(nostack, preserves_flags)
        );
        asm!(
            "mov {tmp}, cr3",
            "mov cr3, {tmp}",
            tmp = out(reg) _,
            options(nostack, preserves_flags)
        );
    }
    (pat_flags(WC_ENTRY), Caching::WriteCombining)
}

/// PAT, PCD and PWT form the PAT index. For 2 MiB leaves PAT is bit 12.
fn pat_flags(index: u64) -> u64 {
    ((index & 3) << 3) | ((index & 4) << 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_combining_selects_pat_entry_seven() {
        assert_eq!(pat_flags(7), (1 << 3) | (1 << 4) | (1 << 12));
        assert_eq!(pat_flags(0), 0);
        assert_eq!(pat_flags(3), UNCACHED, "device registers use entry 3");
    }

    #[test]
    fn devices_sharing_a_page_share_a_slot() {
        let mut pages = [0u64; 3];
        assert_eq!(device_slot(&pages, 0xfeb0_0000), Some((0, true)));
        pages[0] = 0xfeb0_0000;
        assert_eq!(device_slot(&pages, 0xfeb0_0000), Some((0, false)), "mapped once");
        assert_eq!(device_slot(&pages, 0xfea0_0000), Some((1, true)));
        pages[1] = 0xfea0_0000;
        assert_eq!(device_slot(&pages, 0xfea0_0000), Some((1, false)));
        assert_eq!(device_slot(&pages, 0xfe80_0000), Some((2, true)));
        pages[2] = 0xfe80_0000;
        assert_eq!(device_slot(&pages, 0xfe80_0000), Some((2, false)), "the last slot is usable");
        assert_eq!(device_slot(&pages, 0xfe60_0000), None, "a fourth page has no slot");
    }

    #[test]
    fn device_slots_stay_clear_of_the_fixed_ones() {
        // 509 to 511 belong to SMP bring-up (ACPI tables and the local APIC).
        assert_eq!(FIRST_DEVICE_SLOT + DEVICE_SLOT_COUNT, 509);
    }
}
