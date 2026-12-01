# Several CPUs

Stage 1: the other CPUs come up and park. Everything still runs on the
boot CPU (BSP).

## Finding them

`kernel/smp.rs` takes the ACPI RSDP from GRUB (multiboot2 tag 15, else
14) or scans 0xE0000-0xFFFFF, follows the XSDT (or RSDT) to the MADT and
keeps the processor local APIC entries that are enabled or online-capable
(at most 16). Tables must lie in the identity-mapped first 256 MiB. The
parsers have host tests.

## Starting them

- The local APIC (MADT address, else 0xFEE00000) is mapped uncached in
  the device window, enabled (spurious vector 0xFF), and the BSP's id read.
  The device window holds one mapping at a time; the LAPIC is only used
  here, before the e1000 maps its registers.
- A trampoline is copied to 0x70000 (above the 64 KiB null guard, below
  the kernel). It runs real mode -> a temporary GDT -> 32-bit protected
  mode -> PAE, the BSP's CR3 and EFER (LME, NXE) -> long mode, then calls
  `ap_entry(index)` on a 16 KiB stack from `.bss`.
- For each AP: INIT, 10 ms, SIPI (vector 0x70), and a second SIPI if it
  has not checked in after 1 ms; then up to 100 ms to check in.
- `ap_entry` loads the kernel GDT and IDT, records its APIC id, counts
  itself in and halts with interrupts masked.

COM1 reports `SYLLASLOPOS: cpus N of M (lapic ids ...); APs parked`, and
the Terminal's `cpu` shows the count. Checked in QEMU with -smp 1, 2, 4.

## Per-CPU state (in place, APs still parked)

- Each AP loads its own GDT (a copy of the BSP's, same selectors) with
  its own TSS and IST stacks, the shared IDT, and the SYSCALL MSRs.
- Each AP switches to its own PML4 and low PDPT (copies of the BSP's):
  the user window `low_pdpt[1]` is per CPU, the rest is shared.
- The SYSCALL entry reaches a per-CPU block through GS: `swapgs`, the
  program's RSP at gs:0, the kernel stack top at gs:8. `enter` writes
  GS_BASE = 0 and KERNEL_GS_BASE = the block on every entry to ring 3, so
  a `leave` that skips the swap back does no harm. Each CPU has its own
  64 KiB kernel stack and current slot; `smp::cpu()` finds the index from
  the CPUID APIC id.

## Next stage

- A lock around the process table and per-CPU run queues; the LAPIC timer
  on each CPU for preemption.
- The desktop, drivers and interrupts stay on the BSP; APs run programs.
