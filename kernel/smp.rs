//! Bring up the other CPUs (application processors) and park them.
//!
//! The ACPI MADT lists the CPUs by local APIC id. Each AP is woken with
//! INIT, then two SIPIs pointing at a trampoline copied to TRAMPOLINE:
//! real mode -> 32-bit protected mode -> long mode with the BSP's page
//! tables, then `ap_entry` on its own stack. For now an AP only checks in
//! and halts: the scheduler, interrupts and the desktop stay on the BSP.
//! See docs/smp.md.

use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

/// Most CPUs taken from the MADT.
pub const MAX_CPUS: usize = 16;

/// What the MADT says: the local APIC base and the usable CPUs' APIC ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Madt {
    pub lapic: u32,
    pub ids: [u8; MAX_CPUS],
    pub count: usize,
}

/// Parse a MADT ("APIC" table, header included): processor local APIC
/// entries (type 0) that are enabled or online-capable.
pub fn parse_madt(table: &[u8]) -> Option<Madt> {
    if table.len() < 44 || &table[..4] != b"APIC" {
        return None;
    }
    let len = (u32::from_le_bytes(table[4..8].try_into().ok()?) as usize).min(table.len());
    if table[..len].iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
        return None;
    }
    let lapic = u32::from_le_bytes(table[36..40].try_into().ok()?);
    let mut m = Madt { lapic, ids: [0; MAX_CPUS], count: 0 };
    let mut at = 44;
    while at + 2 <= len {
        let (kind, size) = (table[at], table[at + 1] as usize);
        if size < 2 || at + size > len {
            break;
        }
        if kind == 0 && size >= 8 {
            let flags = u32::from_le_bytes(table[at + 4..at + 8].try_into().ok()?);
            if flags & 3 != 0 && m.count < MAX_CPUS {
                m.ids[m.count] = table[at + 3];
                m.count += 1;
            }
        }
        at += size;
    }
    Some(m)
}

/// The checked RSDP at the start of `bytes`: (revision, RSDT, XSDT).
pub fn parse_rsdp(bytes: &[u8]) -> Option<(u8, u32, u64)> {
    if bytes.len() < 20 || &bytes[..8] != b"RSD PTR " {
        return None;
    }
    if bytes[..20].iter().fold(0u8, |a, &b| a.wrapping_add(b)) != 0 {
        return None;
    }
    let rev = bytes[15];
    let rsdt = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
    let xsdt = if rev >= 2 && bytes.len() >= 36 { u64::from_le_bytes(bytes[24..32].try_into().ok()?) } else { 0 };
    Some((rev, rsdt, xsdt))
}

/// CPUs that checked in (the BSP counts as one), and their APIC ids.
static ONLINE: AtomicU32 = AtomicU32::new(1);
static IDS: [AtomicU8; MAX_CPUS] = [const { AtomicU8::new(0) }; MAX_CPUS];
static mut LISTED: usize = 1;

/// This CPU's index (0 the BSP), from its APIC id (CPUID leaf 1).
pub fn cpu() -> usize {
    #[cfg(target_os = "none")]
    {
        let id = (unsafe { core::arch::x86_64::__cpuid(1) }.ebx >> 24) as u8;
        let n = (online() as usize).min(MAX_CPUS);
        (0..n).find(|&i| IDS[i].load(Ordering::Acquire) == id).unwrap_or(0)
    }
    #[cfg(not(target_os = "none"))]
    0
}

/// CPUs running (the BSP plus parked APs).
pub fn online() -> u32 {
    ONLINE.load(Ordering::Acquire)
}

/// CPUs the firmware listed.
pub fn listed() -> usize {
    // SAFETY: written once at boot.
    unsafe { LISTED }
}

#[cfg(target_os = "none")]
pub use kernel::{eoi, start, start_timer};

#[cfg(target_os = "none")]
mod kernel {
    use super::*;
    use core::arch::{asm, global_asm};
    use core::fmt::Write;

    /// Where the trampoline is copied: a free page above the null guard
    /// (64 KiB) in conventional memory. SIPI vector = page number.
    const TRAMPOLINE: u64 = 0x7_0000;
    const STACK: usize = 16 * 1024;
    #[repr(C, align(16))]
    struct ApStack([u8; STACK]);
    static mut STACKS: [ApStack; MAX_CPUS] = [const { ApStack([0; STACK]) }; MAX_CPUS];

    extern "C" {
        static smp_trampoline_start: u8;
        static smp_trampoline_end: u8;
        static smp_trampoline_data: u8;
    }

    // The trampoline, assembled for TRAMPOLINE (0x70000). Data at its end:
    // cr3 (u32), efer (u32), stack (u64), entry (u64), index (u64).
    global_asm!(
        r#"
        .section .rodata.smp_trampoline,"a"
        .global smp_trampoline_start
        .global smp_trampoline_end
        .global smp_trampoline_data
        .set TB, 0x70000
        .code16
    smp_trampoline_start:
        cli
        cld
        movw %cs, %ax
        movw %ax, %ds
        lgdtl (tgdtr - smp_trampoline_start)
        movl %cr0, %eax
        orl $1, %eax
        movl %eax, %cr0
        ljmpl $0x18, $(TB + tpm - smp_trampoline_start)
        .code32
    tpm:
        movw $0x20, %ax
        movw %ax, %ds
        movw %ax, %es
        movw %ax, %ss
        movl $((1 << 5) | (1 << 9) | (1 << 10)), %eax
        movl %eax, %cr4
        movl (TB + tcr3 - smp_trampoline_start), %eax
        movl %eax, %cr3
        movl $0xc0000080, %ecx
        movl (TB + tefer - smp_trampoline_start), %eax
        xorl %edx, %edx
        wrmsr
        movl %cr0, %eax
        andl $0xfffffffb, %eax
        orl $0x80010002, %eax
        movl %eax, %cr0
        ljmpl $0x08, $(TB + tlm - smp_trampoline_start)
        .code64
    tlm:
        movw $0x10, %ax
        movw %ax, %ds
        movw %ax, %es
        movw %ax, %ss
        movq (TB + tstack - smp_trampoline_start), %rsp
        movq (TB + tindex - smp_trampoline_start), %rdi
        movq (TB + tentry - smp_trampoline_start), %rax
        callq *%rax
    1:  hlt
        jmp 1b
        .balign 8
    tgdt:
        .quad 0
        .quad 0x00af9b000000ffff
        .quad 0x00cf93000000ffff
        .quad 0x00cf9b000000ffff
        .quad 0x00cf93000000ffff
    tgdt_end:
        .balign 8
    tgdtr:
        .word tgdt_end - tgdt - 1
        .long TB + tgdt - smp_trampoline_start
        .balign 8
    smp_trampoline_data:
    tcr3:   .long 0
    tefer:  .long 0
    tstack: .quad 0
    tentry: .quad 0
    tindex: .quad 0
    smp_trampoline_end:
        .text
        "#,
        options(att_syntax)
    );

    /// An AP lands here in long mode on its own stack.
    extern "C" fn ap_entry(index: u64) -> ! {
        let i = (index as usize).min(MAX_CPUS - 1);
        // SAFETY: this AP's own GDT/TSS and page tables; the BSP's are
        // complete before any AP starts.
        unsafe {
            crate::interrupts::install_ap(i);
            own_tables(i);
            crate::graphics::sync_ap_pat();
        }
        let id = (unsafe { core::arch::x86_64::__cpuid(1) }.ebx >> 24) as u8;
        if let Some(slot) = IDS.get(index as usize) {
            slot.store(id, Ordering::Release);
        }
        ONLINE.fetch_add(1, Ordering::AcqRel);
        // Parked until programs may run here (user::ap_run waits for that).
        crate::user::ap_run(i)
    }

    /// End of interrupt for this CPU's local APIC.
    pub fn eoi() {
        lapic_write(0xb0, 0);
    }

    /// Start this CPU's local APIC timer: periodic, `vector`, every `ms`
    /// (calibrated against the TSC clock).
    pub fn start_timer(vector: u8, ms: u32) {
        // Each CPU's LAPIC starts software-disabled after INIT: enable it.
        lapic_write(0xf0, lapic_read(0xf0) | 0x100 | 0xff);
        lapic_write(0x3e0, 0x3); // divide by 16
        lapic_write(0x320, u32::from(vector) | (1 << 16)); // masked, one-shot
        lapic_write(0x380, u32::MAX);
        delay_ms(10);
        let per_ms = (u32::MAX - lapic_read(0x390)) / 10;
        lapic_write(0x320, u32::from(vector) | (1 << 17)); // periodic
        lapic_write(0x380, per_ms.max(1000) * ms);
    }

    /// Each AP's own top two page-table levels: the user window
    /// (low_pdpt[1]) is per CPU, everything else is shared with the BSP.
    #[repr(C, align(4096))]
    struct Level([u64; 512]);
    static mut PML4S: [Level; MAX_CPUS] = [const { Level([0; 512]) }; MAX_CPUS];
    static mut PDPTS: [Level; MAX_CPUS] = [const { Level([0; 512]) }; MAX_CPUS];

    /// Copy the BSP's PML4 and low PDPT for AP `i` and switch to them.
    unsafe fn own_tables(i: usize) {
        const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
        let cr3: u64;
        asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack));
        let bsp = &*((cr3 & ADDRESS) as *const [u64; 512]);
        let pml4 = &mut (*core::ptr::addr_of_mut!(PML4S))[i].0;
        let pdpt = &mut (*core::ptr::addr_of_mut!(PDPTS))[i].0;
        *pml4 = *bsp;
        *pdpt = *((bsp[0] & ADDRESS) as *const [u64; 512]);
        pdpt[1] = 0;
        // Kernel statics sit at KERNEL_BASE + physical.
        let phys = |va: u64| va - crate::paging::KERNEL_BASE;
        pml4[0] = phys(pdpt.as_ptr() as u64) | (bsp[0] & !ADDRESS);
        asm!("mov cr3, {}", in(reg) phys(pml4.as_ptr() as u64), options(nostack));
    }

    static mut LAPIC: usize = 0;

    fn lapic_read(off: usize) -> u32 {
        // SAFETY: LAPIC is the mapped register page; reads have no side effect here.
        unsafe { core::ptr::read_volatile((LAPIC + off) as *const u32) }
    }

    fn lapic_write(off: usize, v: u32) {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile((LAPIC + off) as *mut u32, v) }
    }

    fn delay_ms(ms: u64) {
        match crate::timer::now_ms() {
            Some(start) => while crate::timer::now_ms().is_some_and(|now| now - start < ms) {
                core::hint::spin_loop();
            },
            None => {
                for _ in 0..ms * 200_000 {
                    core::hint::spin_loop();
                }
            }
        }
    }

    fn send_ipi(id: u8, low: u32) {
        lapic_write(0x310, u32::from(id) << 24);
        lapic_write(0x300, low);
        for _ in 0..1_000_000 {
            if lapic_read(0x300) & (1 << 12) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
    }

    /// Read an ACPI table at physical `addr`, identity-mapped below 256 MiB or
    /// mapped through `slot` in the MMIO window for firmware tables above
    /// 256 MiB (common on real hardware with 4+ GiB RAM).
    fn table(addr: u64, slot: u64) -> Option<&'static [u8]> {
        const HUGE: u64 = 2 * 1024 * 1024;
        let (ptr, limit): (*const u8, u64) = if (0x10_0000..0x1000_0000).contains(&addr) {
            (addr as *const u8, 0x1000_0000 - addr)
        } else if (0x1000_0000..0x1_0000_0000).contains(&addr) {
            let p = unsafe { crate::graphics::map_device_slot(addr, slot)? };
            let off = addr & (HUGE - 1);
            (p as *const u8, HUGE - off)
        } else {
            return None;
        };
        if limit < 36 {
            return None;
        }
        // SAFETY: firmware table mapped read-only in low RAM or MMIO slot.
        let head = unsafe { core::slice::from_raw_parts(ptr, 36) };
        let len = u32::from_le_bytes(head[4..8].try_into().ok()?) as usize;
        if !(36..=0x1_0000).contains(&len) || (len as u64) > limit {
            return None;
        }
        // SAFETY: table length verified within the mapped window.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    fn find_madt(rsdp: &[u8]) -> Option<Madt> {
        let (rev, rsdt, xsdt) = parse_rsdp(rsdp)?;
        // Slot 509 holds RSDT/XSDT; slot 511 holds each inspected child table.
        let (root, wide) = if rev >= 2 && xsdt != 0 { (table(xsdt, 509)?, true) } else { (table(u64::from(rsdt), 509)?, false) };
        let step = if wide { 8 } else { 4 };
        let mut at = 36;
        while at + step <= root.len() {
            let addr = if wide { u64::from_le_bytes(root[at..at + 8].try_into().ok()?) } else { u64::from(u32::from_le_bytes(root[at..at + 4].try_into().ok()?)) };
            if let Some(t) = table(addr, 511) {
                if &t[..4] == b"APIC" {
                    return parse_madt(t);
                }
            }
            at += step;
        }
        None
    }

    /// The RSDP: GRUB's copy (multiboot2 tags 15, 14) or a scan of the
    /// BIOS area 0xE0000-0xFFFFF.
    fn rsdp(boot: Option<&crate::bootinfo::BootInfo<'_>>) -> Option<&'static [u8]> {
        if let Some(r) = boot.and_then(|b| b.rsdp()) {
            if parse_rsdp(r).is_some() {
                // SAFETY: the boot blob lives for the kernel's lifetime.
                return Some(unsafe { core::slice::from_raw_parts(r.as_ptr(), r.len()) });
            }
        }
        let mut at = 0xe_0000u64;
        while at < 0x10_0000 {
            // SAFETY: the BIOS area is mapped and readable.
            let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, 36) };
            if parse_rsdp(bytes).is_some() {
                return Some(bytes);
            }
            at += 16;
        }
        None
    }

    /// Find the CPUs, start every AP and wait for each to check in.
    /// Call once on the BSP, interrupts masked, before anything else uses
    /// the device-window mapping (the LAPIC uses it only here).
    pub fn start(boot: Option<&crate::bootinfo::BootInfo<'_>>, serial: &mut crate::serial::Com1) {
        let Some(madt) = rsdp(boot).and_then(find_madt) else {
            let _ = write!(serial, "SYLLASLOPOS: cpus 1 (no ACPI MADT)\r\n");
            return;
        };
        // SAFETY: written once here.
        unsafe { LISTED = madt.count.max(1) };
        let base = if madt.lapic != 0 { u64::from(madt.lapic) } else { 0xfee0_0000 };
        // SAFETY: the LAPIC registers are MMIO below 4 GiB, not RAM.
        let Some(regs) = (unsafe { crate::graphics::map_device_slot(base, 510) }) else {
            let _ = write!(serial, "SYLLASLOPOS: cpus 1 (local APIC at {base:#x} not mappable)\r\n");
            return;
        };
        // SAFETY: one CPU so far.
        unsafe { LAPIC = regs as usize };
        lapic_write(0xf0, lapic_read(0xf0) | 0x100 | 0xff); // enable, spurious vector 0xff
        let bsp = (lapic_read(0x20) >> 24) as u8;
        IDS[0].store(bsp, Ordering::Release);
        // SAFETY: the trampoline page is free conventional memory (checked
        // against the boot blob by the caller's layout) and identity mapped.
        unsafe {
            let start = core::ptr::addr_of!(smp_trampoline_start);
            let len = core::ptr::addr_of!(smp_trampoline_end) as usize - start as usize;
            core::ptr::copy_nonoverlapping(start, TRAMPOLINE as *mut u8, len);
        }
        let data = TRAMPOLINE as usize + (core::ptr::addr_of!(smp_trampoline_data) as usize - core::ptr::addr_of!(smp_trampoline_start) as usize);
        let (cr3, efer): (u64, u64);
        // SAFETY: reading the BSP's own paging state.
        unsafe {
            asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack));
            let (lo, hi): (u32, u32);
            asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") lo, out("edx") hi, options(nomem, nostack));
            efer = (u64::from(hi) << 32 | u64::from(lo)) & !(1 << 10);
        }
        let mut index = 1usize;
        for &id in &madt.ids[..madt.count] {
            if id == bsp || index >= MAX_CPUS {
                continue;
            }
            let before = online();
            // SAFETY: the data block of the copied trampoline; the AP reads
            // it only after the SIPI below.
            unsafe {
                let stack_top = core::ptr::addr_of_mut!(STACKS[index].0) as usize + STACK;
                core::ptr::write_volatile(data as *mut u32, cr3 as u32);
                core::ptr::write_volatile((data + 4) as *mut u32, efer as u32);
                core::ptr::write_volatile((data + 8) as *mut u64, (stack_top & !15) as u64);
                core::ptr::write_volatile((data + 16) as *mut u64, ap_entry as usize as u64);
                core::ptr::write_volatile((data + 24) as *mut u64, index as u64);
            }
            send_ipi(id, 0x4500); // INIT
            delay_ms(10);
            for _ in 0..2 {
                send_ipi(id, 0x4600 | (TRAMPOLINE >> 12) as u32); // SIPI
                delay_ms(1);
                if online() > before {
                    break;
                }
            }
            for _ in 0..100 {
                if online() > before {
                    break;
                }
                delay_ms(1);
            }
            if online() > before {
                index += 1;
            } else {
                let _ = write!(serial, "SYLLASLOPOS: cpu with local APIC id {id} did not start\r\n");
            }
        }
        let _ = write!(serial, "SYLLASLOPOS: cpus {} of {} (lapic ids", online(), listed());
        for slot in &IDS[..online() as usize] {
            let _ = write!(serial, " {}", slot.load(Ordering::Acquire));
        }
        let _ = write!(serial, "); APs parked\r\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix_checksum(t: &mut [u8], at: usize) {
        t[at] = 0;
        let sum = t.iter().fold(0u8, |a, &b| a.wrapping_add(b));
        t[at] = 0u8.wrapping_sub(sum);
    }

    #[test]
    fn the_madt_lists_usable_cpus() {
        let mut t = std::vec![0u8; 44];
        t[..4].copy_from_slice(b"APIC");
        t[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        // Two enabled CPUs, one disabled, one I/O APIC entry.
        for (id, flags) in [(0u8, 1u32), (1, 1), (2, 0)] {
            t.extend_from_slice(&[0, 8, id, id]);
            t.extend_from_slice(&flags.to_le_bytes());
        }
        t.extend_from_slice(&[1, 12, 0, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0]);
        let n = t.len() as u32;
        t[4..8].copy_from_slice(&n.to_le_bytes());
        fix_checksum(&mut t, 9);
        let m = parse_madt(&t).unwrap();
        assert_eq!(m.lapic, 0xfee0_0000);
        assert_eq!(&m.ids[..m.count], &[0, 1]);
        t[50] ^= 1;
        assert!(parse_madt(&t).is_none(), "bad checksum");
    }

    #[test]
    fn the_rsdp_is_checked() {
        let mut r = std::vec![0u8; 36];
        r[..8].copy_from_slice(b"RSD PTR ");
        r[15] = 0;
        r[16..20].copy_from_slice(&0x7fe_1000u32.to_le_bytes());
        fix_checksum(&mut r, 8);
        assert_eq!(parse_rsdp(&r), Some((0, 0x7fe_1000, 0)));
        r[16] ^= 1;
        assert!(parse_rsdp(&r).is_none());
    }
}
