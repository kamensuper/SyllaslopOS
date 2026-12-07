# Several CPUs

With more than one CPU, programs run on the APs; the BSP runs the
desktop, drivers and all kernel services, including the programs'
system calls.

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

## Programs on the APs

- After checking in, an AP waits until the first program starts
  (`start_aps` in process.rs sets SMP_RUN, only when there are APs), then
  starts its LAPIC timer (periodic, vector 0x40, every 4 ms, calibrated
  against the TSC clock; the LAPIC stays mapped in device slot 510) and
  loops: take a Runnable slot, run it until the timer, a system call or a
  fault takes it back, give it back; `sti; hlt` when there is nothing.
- Slot ownership: one atomic per slot, FREE (anyone may take it), the
  BSP (its pump, or a program it is still building), or the AP running it;
  taken with compare_exchange (Acquire), given back with a Release store,
  so the slot moves safely between CPUs. The rules are in
  `kernel/user/slots.rs`, with host tests.
- A new program's slot is taken for the BSP before anything is written to
  it (`claim`) and stays held until its parent, pipes, descriptors, group
  and quiet flag are set (`publish`), so no AP can start a half-built
  program. A program run by `run` is held by the BSP until it ends.
- System calls made on an AP are forwarded: the AP saves the frame, marks
  the slot Syscall and gives it back. The BSP's pump serves it with
  `dispatch` behind an escape point (`syllaslop_call_escape`), so a call
  that parks or exits lands back in the pump, as it does on one CPU. The
  kernel's tables (files, pipes, windows, storage) are only ever touched
  by the BSP: `dispatch` asserts it runs on CPU 0, and a failure is a
  kernel panic. User memory is read and written by walking the process's
  page tables in software, so the BSP can serve any process.
- Faults on an AP mark the slot Faulted; the BSP reports and frees it.
  `kill` of a slot an AP holds is deferred until it comes back.
- Programs run synchronously (`run`, outside the desktop) stay on the
  BSP. With one CPU nothing changes.

Checked: QEMU -smp 2 with two `spin` programs (both finish, the AP
timer preempts them, 7400 calls served); the full desktop check passes on
1 and 2 CPUs.

Costs (QEMU TCG, /bin/bench, cycles per call): getpid ~600 on CPU 0 and
~650-850 on an AP (served there); a call forwarded to CPU 0 ~8.3 million
at first, ~2.7-3.3 million now. Two changes: an AP spins instead of
sleeping until its next 4 ms tick while a call it handed over is pending,
and CPU 0's pump keeps serving for the rest of its 8 ms budget while
programs run on APs. The rest is CPU 0's desktop work between pump passes.

## Next stage

- Serve simple calls (getpid, time, yield) on the AP itself; more calls
  once the kernel tables have locks.
- The desktop, drivers and interrupts stay on the BSP; APs run programs.
