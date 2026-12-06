//! The CPU side of user mode: entering ring 3, the SYSCALL entry, the
//! system calls, and turning a fault in a program into that program's end.
//!
//! The kernel itself stays single-threaded. `run` enters the program and
//! the program comes back to `run` in one of three ways: it exits, it
//! faults, or a system call has to wait (its output buffer is full) and
//! parks the program to be resumed. Every way back unwinds to `run` by
//! restoring the stack pointer saved on entry, so nothing on the program's
//! kernel stack survives a return; system calls park or end only from
//! their top level.

use core::arch::{asm, global_asm};
use core::fmt::{self, Write as _};
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use super::elf;
use super::errno::*;
use super::memory::{bytes, Frames, Page, Space, NO_EXEC, PAGE, USER, WRITABLE};
use super::nr;
use super::{Outcome, Ran};
use crate::console::unix::{self, Path};
use crate::interrupts::{self, Frame, USER_CODE, USER_DATA};
use crate::storage::{self, Entry, Error};

/// The top of every program's stack; a guard page sits below the stack.
const STACK_TOP: u64 = 0x7ff0_0000;
const STACK_PAGES: u64 = 32;
/// How far the heap (`brk`) may grow.
const HEAP_MAX: u64 = 256 << 20;
/// Frames for all programs' memory and page tables (16 MiB).
const POOL_FRAMES: usize = 6144;
const KSTACK: usize = 64 * 1024;
const OUT: usize = 4096;
const FILES: usize = 8;
/// Bytes of typed input a program can have waiting.
const IN: usize = 1024;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// TEMPORARY (OD-4): one line on COM1 for the DOOM and Wander diagnosis.
/// Removed again before this branch is ready for review.
macro_rules! diag {
    ($($arg:tt)*) => {{
        // SAFETY: COM1 writes are polled port I/O at CPL0; a line from here
        // can only interleave with the desktop's own output.
        let mut com1 = unsafe { crate::serial::Com1::steal() };
        let _ = write!(com1, "\r\nDIAG {}\r\n", format_args!($($arg)*));
    }};
}

const PARKED: u64 = 0;
/// `read` has nothing yet: park until input comes.
const WAIT_INPUT: i64 = i64::MIN;
const WAIT_PIPE: i64 = i64::MIN + 1;
const EPIPE: i64 = 32;
const EXITED: u64 = 1;
const FAULTED: u64 = 2;

global_asm!(
    r#"
.pushsection .text.user,"ax",@progbits
.global syllaslop_syscall_entry
syllaslop_syscall_entry:
    swapgs
    mov qword ptr gs:[0], rsp
    mov rsp, qword ptr gs:[8]
    push 0x1b
    push qword ptr gs:[0]
    push r11
    push 0x23
    push rcx
    push 0
    push 0x80
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call syllaslop_syscall
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    swapgs
    iretq

.global syllaslop_user_enter
syllaslop_user_enter:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov qword ptr [rsi], rsp
    mov rsp, rdi
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq

.global syllaslop_irq0
syllaslop_irq0:
    push 0
    push 32
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call syllaslop_irq
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq

.global syllaslop_apic_timer
syllaslop_apic_timer:
    push 0
    push 0x40
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call syllaslop_apic_tick
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq

/* call fn(arg) with an escape point: leave() inside it returns here. */
.global syllaslop_call_escape
syllaslop_call_escape:
    push rbx
    push rbp
    push r12
    push r13
    push r14
    push r15
    mov qword ptr [rdx], rsp
    sub rsp, 8
    mov rax, rdi
    mov rdi, rsi
    call rax
    add rsp, 8
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret

.global syllaslop_irq_ignore
syllaslop_irq_ignore:
    iretq

.global syllaslop_user_leave
syllaslop_user_leave:
    mov rsp, rdi
    mov rax, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbp
    pop rbx
    ret
.popsection
"#
);

extern "C" {
    fn syllaslop_irq0();
    fn syllaslop_irq_ignore();
    fn syllaslop_user_enter(frame: *const Frame, saved: *mut u64) -> u64;
    fn syllaslop_user_leave(saved: u64, value: u64) -> !;
    fn syllaslop_apic_timer();
    fn syllaslop_call_escape(f: usize, arg: u64, saved: *mut u64) -> u64;
}

/// Who holds each slot: FREE_OWNER (nobody: the BSP's pump or an AP may
/// take it), BSP_OWNER (the pump is working on it) or the index of the AP
/// running it. Taken with compare_exchange (Acquire), given back with a
/// Release store, so slot contents move safely between CPUs.
static OWNER: [AtomicU8; MAX] = [const { AtomicU8::new(FREE_OWNER) }; MAX];
const FREE_OWNER: u8 = 0;
const BSP_OWNER: u8 = 0xfe;
/// kill() of a slot an AP holds: the pump frees it once it gets it back.
static KILLED: [AtomicBool; MAX] = [const { AtomicBool::new(false) }; MAX];
/// Programs run on the APs (and the BSP only serves their system calls).
static SMP_RUN: AtomicBool = AtomicBool::new(false);
const AP_TIMER: u8 = 0x40;

const SERVED: u64 = 3;

fn smp_on() -> bool {
    SMP_RUN.load(Ordering::Acquire)
}

fn take(slot: usize, who: u8) -> bool {
    OWNER[slot].compare_exchange(FREE_OWNER, who, Ordering::Acquire, Ordering::Relaxed).is_ok()
}

fn give_back(slot: usize) {
    OWNER[slot].store(FREE_OWNER, Ordering::Release);
}

/// An AP's life once it has checked in: wait until programs may run here,
/// start its LAPIC timer, then run Runnable programs until they park.
pub fn ap_run(cpu: usize) -> ! {
    while !smp_on() {
        // SAFETY: interrupts are masked; another CPU sets SMP_RUN.
        unsafe { asm!("pause", options(nomem, nostack)) };
    }
    crate::smp::start_timer(AP_TIMER, 4);
    loop {
        let mut ran = false;
        for slot in 0..MAX {
            if OWNER[slot].load(Ordering::Relaxed) != FREE_OWNER || !take(slot, cpu as u8) {
                continue;
            }
            // SAFETY: this AP won `OWNER[slot]` via `take`.
            let p = unsafe { proc_slot(slot) };
            if p.state != State::Runnable || p.owner == 255 || KILLED[slot].load(Ordering::Acquire) {
                give_back(slot);
                continue;
            }
            ran = true;
            if step(slot) == FAULTED {
                unsafe { proc_slot(slot) }.state = State::Faulted;
            }
            give_back(slot);
        }
        // A call waiting for CPU 0 comes back in microseconds: spin for
        // it rather than sleep until the next 4 ms tick.
        let waiting = WAITING_SYSCALLS.load(Ordering::Acquire) != 0;
        if !ran && waiting {
            core::hint::spin_loop();
        } else if !ran {
            // SAFETY: the timer interrupt wakes the CPU every 4 ms and uses the stack.
            unsafe { asm!("sti", "hlt", "cli") };
        }
    }
}

/// The LAPIC timer on an AP: take the CPU back from a program.
#[no_mangle]
extern "C" fn syllaslop_apic_tick(frame: &mut Frame) {
    crate::smp::eoi();
    if frame.cs & 3 == 3 {
        let p = proc();
        p.frame = *frame;
        p.ticks += 1;
        // SAFETY: on this CPU's program kernel stack, entered from ap_run.
        unsafe { leave(PARKED) }
    }
}

/// Serve the system call slot `slot` made on an AP (called through the
/// escape point, so park()/leave() inside dispatch come back to pump).
extern "C" fn serve_call(slot: u64) -> u64 {
    let p = &mut procs()[slot as usize];
    let mut f = p.frame;
    p.state = State::Runnable;
    let r = dispatch(p, &mut f);
    let p = &mut procs()[slot as usize];
    p.frame = f;
    p.frame.rax = r as u64;
    SERVED
}

/// Per-CPU state. The SYSCALL entry reaches it through GS (KERNEL_GS_BASE,
/// swapped in by `swapgs`): offset 0 the program's RSP, 8 the kernel stack
/// top. `enter` sets both GS bases on every entry to ring 3.
#[repr(C)]
struct PerCpu {
    user_rsp: u64,
    kernel_top: u64,
    /// The kernel stack pointer `enter` left from (for `leave`).
    kernel_rsp: u64,
    /// The slot running on this CPU.
    current: usize,
}

const CPUS: usize = crate::smp::MAX_CPUS;
static mut PERCPU: [PerCpu; CPUS] = [const { PerCpu { user_rsp: 0, kernel_top: 0, kernel_rsp: 0, current: 0 } }; CPUS];

#[repr(C, align(16))]
struct KernelStack([u8; KSTACK]);
/// A kernel stack per CPU for system calls and interrupts from ring 3.
static mut KERNEL_STACKS: [KernelStack; CPUS] = [const { KernelStack([0; KSTACK]) }; CPUS];

fn percpu() -> &'static mut PerCpu {
    // SAFETY: each CPU uses only its own entry.
    unsafe { &mut (*addr_of_mut!(PERCPU))[crate::smp::cpu()] }
}

static mut FRAMES: Frames = Frames::empty();
static mut POOL_READY: bool = false;
static mut NEXT_PID: u32 = 1;
/// Programs that can exist at once.
pub const MAX: usize = 16;
/// Per-slot interior-mutable wrapper so the BSP and APs can each borrow
/// disjoint slots (proven by `OWNER[slot]`) without creating aliasing
/// `&mut [Process; MAX]` references across CPUs.
#[repr(transparent)]
struct ProcSlot(core::cell::UnsafeCell<Process>);
// SAFETY: each slot is accessed exclusively by the CPU that won `OWNER[slot]`.
unsafe impl Sync for ProcSlot {}

static PROCS: [ProcSlot; MAX] = [const { ProcSlot(core::cell::UnsafeCell::new(Process::EMPTY)) }; MAX];
/// Bitmask of slots parked in `State::Syscall` awaiting BSP service.
static WAITING_SYSCALLS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// PID that last wrote audio; stopped automatically if it exits or faults.
static AUDIO_OWNER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// The slot of the program running now (valid while it runs).
/// The PIT interrupts ring 3 (see `init_preemption`).
static mut PREEMPT: bool = false;
/// Programs run in the background of the desktop loop (`pump`) rather
/// than to completion in `run`.
static mut ASYNC: bool = false;
/// Timer ticks per second while a program runs.
const HZ: u32 = 250;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Free,
    Runnable,
    /// Waiting for Terminal input.
    Input,
    /// Asleep until this many ms since boot.
    Sleeping(u64),
    /// Reading an empty pipe (true) or writing a full one (false).
    Pipe(bool),
    /// Waiting for an event in its window (slot), until this many ms
    /// since boot (0: no limit).
    Event(u8, u64),
    /// Made a system call on another CPU; the BSP serves it (frame saved).
    Syscall,
    /// Faulted on another CPU; the BSP reports it and frees the slot.
    Faulted,
    /// In `wait` for child `pid`.
    Wait(u32),
}

/// A pipe between two programs of a pipeline: a ring buffer.
pub(crate) struct Ring {
    buf: [u8; RING],
    head: usize,
    len: usize,
}

pub(crate) const RING: usize = 4096;

impl Ring {
    pub(crate) const EMPTY: Self = Self { buf: [0; RING], head: 0, len: 0 };

    /// Add up to `data.len()` bytes; returns how many fit.
    pub(crate) fn put(&mut self, data: &[u8]) -> usize {
        let n = data.len().min(RING - self.len);
        for (i, &b) in data[..n].iter().enumerate() {
            self.buf[(self.head + self.len + i) % RING] = b;
        }
        self.len += n;
        n
    }

    /// Take up to `out.len()` bytes; returns how many.
    pub(crate) fn take(&mut self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.len);
        for (i, b) in out[..n].iter_mut().enumerate() {
            *b = self.buf[(self.head + i) % RING];
        }
        self.head = (self.head + n) % RING;
        self.len -= n;
        n
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn is_full(&self) -> bool {
        self.len == RING
    }
}

/// Pipes: the ring and whether its writer and reader still run.
const PIPES: usize = 16;
static mut PIPE_RING: [Ring; PIPES] = [Ring::EMPTY; PIPES];
static mut PIPE_ENDS: [(bool, bool); PIPES] = [(false, false); PIPES];
const NO_PIPE: u8 = 255;

fn ring(i: u8) -> &'static mut Ring {
    // SAFETY: one CPU; each pipe has one reader and one writer.
    unsafe { &mut (*core::ptr::addr_of_mut!(PIPE_RING))[usize::from(i)] }
}

fn ends(i: u8) -> &'static mut (bool, bool) {
    // SAFETY: one CPU.
    unsafe { &mut (*core::ptr::addr_of_mut!(PIPE_ENDS))[usize::from(i)] }
}

fn alloc_pipe() -> Option<u8> {
    let i = (0..PIPES as u8).find(|&i| *ends(i) == (false, false))?;
    *ring(i) = Ring::EMPTY;
    *ends(i) = (true, true);
    Some(i)
}

#[derive(Clone, Copy)]
struct File {
    entry: Entry,
    offset: u32,
    /// Set for a file opened for writing: its data lives in a write
    /// buffer until close (or the program's end), then goes to disk.
    w: Option<Writer>,
}

#[derive(Clone, Copy)]
struct Writer {
    buf: usize,
    len: usize,
    append: bool,
    dir: u32,
    name: [u8; 96],
    name_len: usize,
}

const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0x40;
const O_TRUNC: u64 = 0x200;
const O_APPEND: u64 = 0x400;
/// Write buffers (files open for writing at once) and their size.
const WBUFS: usize = 4;
const WBUF: usize = 1 << 20;
static mut WBUF_AT: [usize; WBUFS] = [0; WBUFS];
static mut WBUF_USED: [bool; WBUFS] = [false; WBUFS];

fn wbuf(i: usize) -> &'static mut [u8] {
    // SAFETY: carved from the arena once; one open file uses it at a time.
    unsafe { core::slice::from_raw_parts_mut(WBUF_AT[i] as *mut u8, WBUF) }
}

fn alloc_wbuf() -> Option<usize> {
    // SAFETY: one CPU.
    unsafe {
        let i = (0..WBUFS).find(|&i| !WBUF_USED[i])?;
        if WBUF_AT[i] == 0 {
            WBUF_AT[i] = crate::arena::ram().slice::<u8>(WBUF)?.as_mut_ptr() as usize;
        }
        WBUF_USED[i] = true;
        Some(i)
    }
}

/// Write a file's buffered data to disk and free its buffer.
fn flush(w: &Writer) -> i64 {
    let data = &wbuf(w.buf)[..w.len];
    let done = storage::with_fs(|fs| fs.write_file(w.dir, &w.name[..w.name_len], data).map(|_| ()));
    // SAFETY: one CPU.
    unsafe { WBUF_USED[w.buf] = false };
    match done {
        None => -EIO,
        Some(Err(e)) => errno_of(e),
        Some(Ok(())) => 0,
    }
}

/// Close every file of a program. Only commits buffered writes when `commit`
/// is true (clean exit); faulted or killed programs drop uncommitted buffers
/// instead of silently truncating files on disk.
fn close_all(p: &mut Process, commit: bool) {
    for f in p.files.iter_mut() {
        if commit {
            if let Some(File { w: Some(w), .. }) = f {
                flush(w);
            }
        }
        *f = None;
    }
}

struct Process {
    state: State,
    /// The Terminal window it belongs to (255: none, run synchronously).
    owner: u8,
    background: bool,
    name: [u8; 32],
    name_len: usize,
    input: [u8; IN],
    in_len: usize,
    eof: bool,
    /// Timer slices used.
    ticks: u64,
    pid: u32,
    space: Space,
    frame: Frame,
    brk_start: u64,
    brk: u64,
    cwd: Path,
    files: [Option<File>; FILES],
    out: [u8; OUT],
    out_len: usize,
    message: [u8; 128],
    message_len: usize,
    code: i32,
    /// Pipe on fd 0 / fd 1, or NO_PIPE.
    pin: u8,
    pout: u8,
    /// Pid of the pipeline's first program (its own pid if alone).
    group: u32,
    /// An earlier stage of a pipeline: its end is not reported.
    quiet: bool,
    /// The program that spawned it (0: started from a Terminal). Its end
    /// goes to that parent's `wait`, not to the Terminal.
    parent: u32,
    /// Pipe ends made by PIPE and not yet handed to a child: bit i is
    /// pipe i's write end, bit 16 + i its read end.
    held: u32,
    /// fd 0 / fd 1 redirected to an open file (its fd, 3 and up), or 0.
    fd0: u8,
    fd1: u8,
    /// fd 2: 0 the Terminal, an open file's fd (3 and up), or ERR_TO_OUT.
    fd2: u8,
    /// x87/SSE registers while the program is off the CPU (FXSAVE
    /// image). The kernel itself never touches them (soft-float target).
    fx: Fx,
}

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct Fx([u8; 512]);

impl Fx {
    /// The state after FNINIT: FCW 0x037f, MXCSR 0x1f80 (all masked).
    const INIT: Self = {
        let mut b = [0u8; 512];
        b[0] = 0x7f;
        b[1] = 0x03;
        b[24] = 0x80;
        b[25] = 0x1f;
        Self(b)
    };
}

impl Process {
    const EMPTY: Self = Self {
        state: State::Free,
        owner: 255,
        background: false,
        name: [0; 32],
        name_len: 0,
        input: [0; IN],
        in_len: 0,
        eof: false,
        ticks: 0,
        pid: 0,
        space: Space::NONE,
        frame: Frame::ZERO,
        brk_start: 0,
        brk: 0,
        cwd: Path::ROOT,
        files: [None; FILES],
        out: [0; OUT],
        out_len: 0,
        message: [0; 128],
        message_len: 0,
        code: 0,
        pin: NO_PIPE,
        pout: NO_PIPE,
        group: 0,
        quiet: false,
        parent: 0,
        held: 0,
        fd0: 0,
        fd1: 0,
        fd2: 0,
        fx: Fx::INIT,
    };
}

struct Message<'a>(&'a mut [u8; 128], &'a mut usize);

impl fmt::Write for Message<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if *self.1 < self.0.len() {
                self.0[*self.1] = b;
                *self.1 += 1;
            }
        }
        Ok(())
    }
}

fn frames() -> Option<&'static mut Frames> {
    // SAFETY: one CPU; programs run one at a time from `run`.
    unsafe {
        if !POOL_READY {
            let mut want = POOL_FRAMES;
            while want >= 256 {
                let before = crate::arena::ram().remaining();
                if let Some(pages) = crate::arena::ram().slice::<Page>(want) {
                    *addr_of_mut!(FRAMES) = Frames::new(pages);
                    POOL_READY = true;
                    diag!(
                        "pool frames={} ({} KiB) asked={} arena_before={} KiB arena_after={} KiB",
                        want,
                        want * 4,
                        POOL_FRAMES,
                        before / 1024,
                        crate::arena::ram().remaining() / 1024
                    );
                    break;
                }
                diag!("pool frames={} refused, arena has {} KiB", want, before / 1024);
                want = if want > 4096 { 4096 } else { want / 2 };
            }
        }
        POOL_READY.then(|| &mut *addr_of_mut!(FRAMES))
    }
}

fn no_exec() -> u64 {
    // SAFETY: CPUID is always available on x86-64.
    let edx = unsafe { core::arch::x86_64::__cpuid(0x8000_0001) }.edx;
    if edx & (1 << 20) != 0 {
        NO_EXEC
    } else {
        0
    }
}

/// Put `root` (or nothing) into the user window, `low_pdpt[1]`.
unsafe fn install(root: u64) {
    let cr3: u64;
    asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
    // The boot tables live in identity-mapped low memory.
    let pml4 = &mut *((cr3 & ADDRESS) as *mut [u64; 512]);
    pml4[0] |= USER; // low_pdpt[0] (the identity map) stays kernel-only
    let pdpt = &mut *((pml4[0] & ADDRESS) as *mut [u64; 512]);
    pdpt[1] = if root == 0 { 0 } else { root | 0x7 };
    asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
}

/// Run until the program exits, faults or parks; returns which.
unsafe fn enter(p: &mut Process) -> u64 {
    install(p.space.root);
    let cpu = crate::smp::cpu();
    let top = addr_of_mut!(KERNEL_STACKS[cpu]) as u64 + KSTACK as u64;
    let pc = percpu();
    pc.kernel_top = top;
    // GS_BASE 0 for the program, KERNEL_GS_BASE this CPU's block: the
    // SYSCALL entry swaps them. Set every time, since `leave` skips the
    // swap back.
    let block = pc as *mut PerCpu as u64;
    asm!("wrmsr", in("ecx") 0xc000_0101u32, in("eax") 0u32, in("edx") 0u32, options(nostack, preserves_flags));
    asm!("wrmsr", in("ecx") 0xc000_0102u32, in("eax") block as u32, in("edx") (block >> 32) as u32, options(nostack, preserves_flags));
    interrupts::set_kernel_stack(cpu, top);
    p.frame.cs = u64::from(USER_CODE);
    p.frame.ss = u64::from(USER_DATA);
    // Arithmetic flags and DF only, no IOPL; IF so the timer can take
    // the CPU back.
    p.frame.rflags = (p.frame.rflags & 0xcd5) | 0x2 | if PREEMPT { 0x200 } else { 0 };
    // The program's x87/SSE registers go in on the way in and come back
    // out on the way back, on whichever CPU runs it this time.
    asm!("fxrstor64 [{}]", in(reg) p.fx.0.as_ptr(), options(nostack, preserves_flags));
    let why = syllaslop_user_enter(&p.frame, addr_of_mut!(pc.kernel_rsp));
    asm!("fxsave64 [{}]", in(reg) p.fx.0.as_mut_ptr(), options(nostack, preserves_flags));
    install(0);
    why
}

unsafe fn leave(why: u64) -> ! {
    syllaslop_user_leave(percpu().kernel_rsp, why)
}

/// Borrow a single owned slot without aliasing any other CPU's slot.
///
/// # Safety
/// The caller must exclusively own `slot` (via `OWNER[slot]` or single-CPU mode).
unsafe fn proc_slot(slot: usize) -> &'static mut Process {
    &mut *PROCS[slot].0.get()
}

fn procs() -> &'static mut [Process; MAX] {
    // SAFETY: `ProcSlot` is `#[repr(transparent)]` over `UnsafeCell<Process>`;
    // only called on the BSP for single-CPU scans.
    unsafe { &mut *(PROCS.as_ptr() as *mut [Process; MAX]) }
}

/// The program running now.
fn proc() -> &'static mut Process {
    // SAFETY: `percpu().current` is owned by this CPU while it runs.
    unsafe { proc_slot(percpu().current) }
}

/// A fault in ring 3 ends the program, not the kernel.
pub fn fault(frame: &Frame) -> ! {
    let p = proc();
    p.frame = *frame;
    p.message_len = 0;
    let mut m = Message(&mut p.message, &mut p.message_len);
    let rip = frame.rip;
    let _ = match frame.vector {
        0 => write!(m, "divide by zero at {rip:#x}"),
        6 => write!(m, "invalid instruction at {rip:#x}"),
        13 => write!(m, "general protection fault at {rip:#x} (a privileged or bad instruction)"),
        14 => {
            let cr2: u64;
            // SAFETY: reading CR2 has no side effects.
            unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags)) };
            let e = frame.error;
            let access = if e & 16 != 0 { "exec" } else if e & 2 != 0 { "write" } else { "read" };
            let why = if e & 1 != 0 { "not allowed" } else { "not mapped" };
            write!(m, "segfault at {cr2:#x} ({access}, {why}) at {rip:#x}")
        }
        v => write!(m, "exception {v} at {rip:#x}"),
    };
    // SAFETY: we are on the program's kernel stack, entered from `run`.
    unsafe { leave(FAULTED) }
}

/// The PIT tick. From ring 3 it ends the program's slice: the program is
/// parked where it was and the kernel loop carries on.
#[no_mangle]
extern "C" fn syllaslop_irq(frame: &mut Frame) {
    // SAFETY: end of interrupt for the master PIC, which we programmed.
    unsafe { crate::io::outb(0x20, 0x20) };
    if frame.cs & 3 == 3 {
        let p = proc();
        p.frame = *frame;
        p.ticks += 1;
        // SAFETY: on the program's kernel stack, entered from `pump`/`run`.
        unsafe { leave(PARKED) }
    }
}

/// Let the APs run programs (once, if there are any).
fn start_aps() {
    if crate::smp::online() > 1 && !smp_on() {
        // SAFETY: the AP timer entry ends with IRETQ.
        unsafe { interrupts::set_gate(usize::from(AP_TIMER), syllaslop_apic_timer as usize as u64) };
        SMP_RUN.store(true, Ordering::Release);
    }
}

/// Remap the PICs to vectors 32-47 with only IRQ0 unmasked, and run PIT
/// channel 0 at HZ. Interrupts stay masked in the kernel (IF=0 there);
/// only ring 3 runs with IF=1, so the tick can only cut a program short.
fn init_preemption() {
    // SAFETY: one CPU, interrupts masked; these ports belong to the PICs
    // and PIT channel 0, which nothing else uses (timer.rs uses channel 2).
    unsafe {
        if PREEMPT {
            return;
        }
        use crate::io::outb;
        outb(0x20, 0x11);
        outb(0xa0, 0x11);
        outb(0x21, 0x20);
        outb(0xa1, 0x28);
        outb(0x21, 4);
        outb(0xa1, 2);
        outb(0x21, 1);
        outb(0xa1, 1);
        outb(0x21, 0xfe);
        outb(0xa1, 0xff);
        let divisor = (1_193_182 / HZ) as u16;
        outb(0x43, 0x34);
        outb(0x40, divisor as u8);
        outb(0x40, (divisor >> 8) as u8);
        interrupts::set_gate(32, syllaslop_irq0 as usize as u64);
        for vector in 33..48 {
            interrupts::set_gate(vector, syllaslop_irq_ignore as usize as u64);
        }
        PREEMPT = true;
    }
}

/// Park the program at its SYSCALL instruction, so it runs again on resume.
fn park(p: &mut Process, frame: &Frame) -> ! {
    p.frame = *frame;
    p.frame.rip -= 2;
    // SAFETY: called from the top of the system call handler.
    unsafe { leave(PARKED) }
}

#[no_mangle]
extern "C" fn syllaslop_syscall(frame: &mut Frame) {
    let p = proc();
    if crate::smp::cpu() != 0 {
        if let Some(r) = fast_call(p, frame) {
            frame.rax = r as u64;
            return;
        }
        // On an AP: hand the call to the BSP, which owns all kernel state.
        p.frame = *frame;
        p.state = State::Syscall;
        WAITING_SYSCALLS.fetch_or(1u32 << percpu().current, Ordering::Release);
        // SAFETY: on this CPU's program kernel stack.
        unsafe { leave(PARKED) }
    }
    let result = dispatch(p, frame);
    frame.rax = result as u64;
}

/// The calls an AP serves itself: they touch only the running slot,
/// which this CPU holds. None: forward to the BSP.
fn fast_call(p: &mut Process, f: &mut Frame) -> Option<i64> {
    let (a, b, c) = (f.rdi, f.rsi, f.rdx);
    match f.rax {
        nr::GETPID => Some(i64::from(p.pid)),
        nr::YIELD => {
            // Give the CPU up: back to the AP's loop, Runnable.
            p.frame = *f;
            p.frame.rax = 0;
            // SAFETY: on this CPU's program kernel stack.
            unsafe { leave(PARKED) }
        }
        // Terminal output goes to the slot's buffer; the BSP drains it
        // when the slot comes back. A full buffer is the BSP's to handle.
        nr::WRITE if (a == 2 && p.fd2 == 0) || (a == 1 && p.pout == NO_PIPE && p.fd1 == 0) => {
            if !p.space.check(b, c, false) {
                return Some(-EFAULT);
            }
            let room = OUT - p.out_len;
            if c > 0 && room == 0 {
                return None;
            }
            let n = (c as usize).min(room);
            let at = p.out_len;
            p.space.read(b, &mut p.out[at..at + n]);
            p.out_len += n;
            Some(n as i64)
        }
        _ => None,
    }
}

fn dispatch(p: &mut Process, f: &mut Frame) -> i64 {
    let (a, b, c) = (f.rdi, f.rsi, f.rdx);
    // fd 0 / fd 1 redirected to a file act as that file's descriptor.
    // fd 2 sent where fd 1 goes (2>&1) is fd 1 from here on.
    let a = if f.rax == nr::WRITE && a == 2 && p.fd2 == ERR_TO_OUT { 1 } else { a };
    let a = match f.rax {
        nr::READ if a == 0 && p.fd0 != 0 => u64::from(p.fd0),
        nr::WRITE if a == 1 && p.fd1 != 0 => u64::from(p.fd1),
        nr::WRITE if a == 2 && p.fd2 != 0 => u64::from(p.fd2),
        _ => a,
    };
    match f.rax {
        nr::READ => {
            let r = read(p, a, b, c);
            if r == WAIT_INPUT {
                p.state = State::Input;
                park(p, f);
            }
            if r == WAIT_PIPE {
                p.state = State::Pipe(true);
                park(p, f);
            }
            r
        }
        nr::WRITE => {
            if a == 1 && p.pout != NO_PIPE {
                if !p.space.check(b, c, false) {
                    return -EFAULT;
                }
                if !ends(p.pout).1 {
                    return -EPIPE; // the reader has ended
                }
                if c > 0 && ring(p.pout).is_full() {
                    p.state = State::Pipe(false);
                    park(p, f);
                }
                let n = (c as usize).min(512);
                let mut chunk = [0u8; 512];
                p.space.read(b, &mut chunk[..n]);
                ring(p.pout).put(&chunk[..n]) as i64
            } else if a == 1 || a == 2 {
                if !p.space.check(b, c, false) {
                    return -EFAULT;
                }
                let room = OUT - p.out_len;
                if c > 0 && room == 0 {
                    park(p, f);
                }
                let n = (c as usize).min(room);
                let at = p.out_len;
                p.space.read(b, &mut p.out[at..at + n]);
                p.out_len += n;
                n as i64
            } else {
                write_file(p, a, b, c)
            }
        }
        nr::OPEN => open(p, a, b),
        nr::CLOSE => match a {
            0..=2 => 0,
            fd if file(p, fd).is_some() => {
                let f = p.files[(fd - 3) as usize].take();
                match f.and_then(|f| f.w) {
                    Some(w) => flush(&w),
                    None => 0,
                }
            }
            _ => -EBADF,
        },
        nr::SEEK => {
            let Some(file) = file(p, a) else {
                return -EBADF;
            };
            let base = match c {
                0 => 0,
                1 => i64::from(file.offset),
                2 => file.w.map_or(i64::from(file.entry.size), |w| w.len as i64),
                _ => return -EINVAL,
            };
            let to = base.saturating_add(b as i64);
            if !(0..=i64::from(u32::MAX)).contains(&to) {
                return -EINVAL;
            }
            file.offset = to as u32;
            to
        }
        nr::BRK => brk(p, a),
        nr::YIELD => 0,
        nr::SLEEP => {
            let ms = a.min(10_000);
            // In the desktop the program sleeps without holding the CPU.
            if p.owner != 255 {
                if let Some(now) = crate::timer::now_ms() {
                    p.state = State::Sleeping(now + ms);
                    p.frame = *f;
                    p.frame.rax = 0;
                    // SAFETY: top of the system call handler.
                    unsafe { leave(PARKED) }
                }
            }
            if let Some(start) = crate::timer::now_ms() {
                while crate::timer::now_ms().is_some_and(|now| now - start < ms) {
                    core::hint::spin_loop();
                }
            }
            0
        }
        nr::GETPID => i64::from(p.pid),
        nr::EXIT => {
            p.code = a as i32;
            // SAFETY: top of the system call handler.
            unsafe { leave(EXITED) }
        }
        nr::GETCWD => {
            let path = p.cwd;
            let len = path.bytes().len();
            if (b as usize) <= len {
                return -EINVAL;
            }
            if !p.space.write(a, path.bytes()) || !p.space.write(a + len as u64, &[0]) {
                return -EFAULT;
            }
            len as i64
        }
        nr::CHDIR => {
            let path = match user_path(p, a) {
                Ok(path) => path,
                Err(e) => return e,
            };
            match storage::with_fs(|fs| unix::canonical(fs, &path)) {
                None => -EIO,
                Some(Err(e)) => errno_of(e),
                Some(Ok((_, e))) if !e.dir => -ENOTDIR,
                Some(Ok((path, _))) => {
                    p.cwd = path;
                    0
                }
            }
        }
        // TIME(0): UNIX seconds; TIME(1): the desktop's UTC offset in
        // minutes; TIME(2): 1 for a 12-hour clock.
        nr::TIME => match a {
            1 => i64::from(crate::desktop::prefs::get().offset()),
            2 => i64::from(crate::desktop::prefs::get().hour12),
            3 => crate::timer::now_ms().unwrap_or(0) as i64,
            _ => crate::time::now().unwrap_or(0),
        },
        nr::WIN_CREATE => {
            let mut title = [0u8; 32];
            let n = match user_path(p, c) {
                Ok(path) => {
                    let name = path.name();
                    let n = name.len().min(32);
                    title[..n].copy_from_slice(&name[..n]);
                    n
                }
                Err(_) => 0,
            };
            match super::window::create(p.pid, a as u32, b as u32, &title[..n]) {
                Ok(slot) => slot as i64,
                Err(_) => -EINVAL,
            }
        }
        nr::WIN_BLIT => {
            let Some(target) = super::window::blit_target(a as usize, p.pid, c) else {
                return -EBADF;
            };
            if !p.space.check(b, target.len() as u64, false) {
                return -EFAULT;
            }
            p.space.read(b, target);
            0
        }
        nr::WIN_EVENT => {
            const SIZE: u64 = core::mem::size_of::<super::window::Event>() as u64;
            if !p.space.check(b, SIZE, true) {
                return -EFAULT;
            }
            match super::window::next_event(a as usize, p.pid) {
                Err(()) => 0, // the window is gone
                Ok(Some(e)) => {
                    let mut raw = [0u8; 16];
                    raw[..4].copy_from_slice(&e.kind.to_le_bytes());
                    raw[4..8].copy_from_slice(&e.a.to_le_bytes());
                    raw[8..12].copy_from_slice(&e.b.to_le_bytes());
                    raw[12..].copy_from_slice(&e.c.to_le_bytes());
                    p.space.write(b, &raw);
                    1
                }
                Ok(None) if p.owner == 255 => 0,
                Ok(None) => {
                    // c: give up after this many ms (returns 2); 0 waits.
                    let until = if c > 0 { crate::timer::now_ms().unwrap_or(0).saturating_add(c.min(60_000)) } else { 0 };
                    p.state = State::Event(a as u8, until);
                    park(p, f);
                }
            }
        }
        nr::SPAWN => spawn_child(p, a, b, c, f.r10),
        // PIPE(0): a new pipe; both ends stay with the caller until SPAWN
        // hands them to children. PIPE(1, id): drop the ends still held.
        nr::PIPE => match a {
            0 => match alloc_pipe() {
                Some(i) => {
                    p.held |= (1 << i) | (1 << (16 + i));
                    i64::from(i)
                }
                None => -EMFILE,
            },
            1 if b < PIPES as u64 && p.held & ((1 << b) | (1 << (16 + b))) != 0 => {
                drop_held(p, (1 << b) | (1 << (16 + b)));
                0
            }
            _ => -EINVAL,
        },
        nr::READDIR => readdir(p, a, b, c, false),
        nr::SYSINFO => {
            let mut out = [0u8; 2048];
            // SAFETY: set by the desktop on CPU 0, read here on CPU 0.
            let n = unsafe { super::REPORT }.map_or(0, |f| f(a as u8, &mut out)).min(out.len());
            let k = n.min(c as usize);
            if k > 0 && !p.space.write(b, &out[..k]) {
                return -EFAULT;
            }
            n as i64
        }
        nr::LIST => readdir(p, a, b, c, true),
        nr::OPEN_DOC => match user_path(p, a) {
            Ok(path) => {
                if super::window::request_open(path.bytes()) {
                    0
                } else {
                    -EAGAIN
                }
            }
            Err(e) => e,
        },
        nr::MKDIR => match user_path(p, a) {
            Ok(path) => {
                let full = path.bytes();
                let name = &full[full.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1)..];
                let r = storage::with_fs(|fs| {
                    let dir = fs.open(storage::parent(full))?;
                    if fs.find(dir.cluster, name).is_ok() {
                        return Err(Error::Exists);
                    }
                    fs.mkdir(dir.cluster, name)
                });
                match r {
                    Some(Ok(_)) => 0,
                    Some(Err(Error::Exists)) => -EEXIST,
                    Some(Err(e)) => errno_of(e),
                    None => -EIO,
                }
            }
            Err(e) => e,
        },
        nr::REMOVE => match user_path(p, a) {
            Ok(path) => match storage::with_fs(|fs| {
                let e = fs.open(path.bytes())?;
                fs.remove(&e)
            }) {
                Some(Ok(())) => 0,
                Some(Err(e)) => errno_of(e),
                None => -EIO,
            },
            Err(e) => e,
        },
        nr::RENAME => match (user_path(p, a), user_path(p, b)) {
            (Ok(src_path), Ok(dst_path)) => {
                let dst = dst_path.bytes();
                let parent = storage::parent(dst);
                let name = match dst.iter().rposition(|&ch| ch == b'/') {
                    Some(i) => &dst[i + 1..],
                    None => dst,
                };
                if name.is_empty() {
                    -EINVAL
                } else {
                    match storage::with_fs(|fs| {
                        let src = fs.open(src_path.bytes())?;
                        let dir = fs.open(parent)?;
                        if !dir.dir {
                            return Err(storage::Error::NotADirectory);
                        }
                        fs.rename(&src, dir.cluster, name).map(|_| ())
                    }) {
                        Some(Ok(())) => 0,
                        Some(Err(e)) => errno_of(e),
                        None => -EIO,
                    }
                }
            }
            (Err(e), _) | (_, Err(e)) => e,
        },
        nr::AUDIO_WRITE => {
            if a == 0 && b == 0 {
                crate::audio::stop();
                AUDIO_OWNER.store(0, Ordering::Release);
                return 0;
            }
            const CHUNK: usize = crate::audio::FRAMES * 4; // 1024 stereo i16 frames = 4096 B
            let len = b as usize;
            if len == 0 || len % CHUNK != 0 || len > CHUNK * 8 {
                return -EINVAL;
            }
            let mut staging = [0u8; CHUNK * 8];
            if !p.space.read(a, &mut staging[..len]) {
                return -EFAULT;
            }
            let mut offset = 0usize;
            let res = crate::audio::feed(&mut |buf| {
                if offset + CHUNK > len {
                    return false;
                }
                let src = &staging[offset..offset + CHUNK];
                for (i, pair) in src.chunks_exact(2).enumerate() {
                    buf[i] = i16::from_le_bytes([pair[0], pair[1]]);
                }
                offset += CHUNK;
                true
            });
            match res {
                Ok(_) => {
                    if offset > 0 {
                        AUDIO_OWNER.store(p.pid, Ordering::Release);
                    }
                    offset as i64
                }
                Err(_) => -EIO,
            }
        }
        nr::BOOT_MOD => {
            let mut nbuf = [0u8; 64];
            let mut nlen = 0usize;
            while nlen < nbuf.len() {
                let mut byte = [0u8; 1];
                if !p.space.read(a + nlen as u64, &mut byte) {
                    return -EFAULT;
                }
                if byte[0] == 0 { break; }
                nbuf[nlen] = byte[0];
                nlen += 1;
            }
            let Ok(name) = core::str::from_utf8(&nbuf[..nlen]) else { return -EINVAL; };
            let range = crate::bootinfo::module_range(name);
            let len = f.r10;
            if c == 0 && len == 0 {
                diag!("boot_mod size pid={} name='{}' range(phys,len)={:?}", p.pid, name, range);
            }
            let Some((phys, total)) = range else { return -ENOENT; };
            if c == 0 && len == 0 {
                return total as i64;
            }
            if b >= total {
                return 0;
            }
            let avail = (total - b).min(len).min(1 << 20) as usize;
            // SAFETY: boot module sits in identity-mapped RAM above 2 MiB and is read-only.
            let slice = unsafe { core::slice::from_raw_parts((phys + b) as *const u8, avail) };
            if !p.space.write(c, slice) {
                return -EFAULT;
            }
            avail as i64
        }
        nr::NET_GET => {
            let ulen = b as usize;
            if ulen == 0 || ulen > 512 {
                return -EINVAL;
            }
            let mut ubuf = [0u8; 512];
            if !p.space.read(a, &mut ubuf[..ulen]) {
                return -EFAULT;
            }
            const MAX_NET: usize = 256 * 1024;
            static mut NET_SCRATCH: [u8; MAX_NET] = [0u8; MAX_NET];
            let cap = (f.r10 as usize).min(MAX_NET);
            if cap == 0 {
                return -EINVAL;
            }
            // SAFETY: syscalls execute exclusively on the BSP.
            let scratch = unsafe { &mut *core::ptr::addr_of_mut!(NET_SCRATCH) };
            let began = crate::timer::now_ms();
            diag!(
                "net_get enter pid={} cpu={} url='{}' cap={} now_ms={:?}",
                p.pid,
                crate::smp::cpu(),
                core::str::from_utf8(&ubuf[..ulen]).unwrap_or("?"),
                cap,
                began
            );
            {
                let rsp: u64;
                // SAFETY: reads a register.
                unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
                // SAFETY: takes the address only; nothing is read or written.
                let base = unsafe { addr_of_mut!(KERNEL_STACKS[crate::smp::cpu()]) } as u64;
                diag!(
                    "net_get stack: rsp={:#x} in dispatch, kernel stack {:#x}..{:#x} ({} bytes), {} bytes left below rsp",
                    rsp,
                    base,
                    base + KSTACK as u64,
                    KSTACK,
                    rsp.wrapping_sub(base) as i64
                );
                crate::net::DIAG_STACK_BASE.store(base, Ordering::Relaxed);
            }
            let fetched = crate::net::get(&ubuf[..ulen], &mut scratch[..cap]);
            diag!(
                "net_get exit pid={} result={:?} now_ms={:?}",
                p.pid,
                fetched.as_ref().map(|r| r.body_len).map_err(|e| *e),
                crate::timer::now_ms()
            );
            match fetched {
                Ok(resp) => {
                    let n = resp.body_len.min(cap);
                    if !p.space.write(c, &scratch[..n]) {
                        return -EFAULT;
                    }
                    n as i64
                }
                Err(_) => -EIO,
            }
        }
        nr::FB_INFO => {
            let Some((w, h, pitch, bpp)) = crate::graphics::fb_info() else {
                return -EIO;
            };
            let mut out = [0u8; 16];
            out[0..4].copy_from_slice(&w.to_le_bytes());
            out[4..8].copy_from_slice(&h.to_le_bytes());
            out[8..12].copy_from_slice(&pitch.to_le_bytes());
            out[12..16].copy_from_slice(&bpp.to_le_bytes());
            if p.space.write(a, &out) { 0 } else { -EFAULT }
        }
        nr::FB_BLIT => {
            let count = (f.r10 as usize).min(2048);
            if count == 0 { return 0; }
            let mut raw = [0u8; 2048 * 4];
            if !p.space.read(c, &mut raw[..count * 4]) {
                return -EFAULT;
            }
            let mut px = [0u32; 2048];
            for i in 0..count {
                px[i] = u32::from_le_bytes([raw[i * 4], raw[i * 4 + 1], raw[i * 4 + 2], raw[i * 4 + 3]]);
            }
            if crate::graphics::fb_blit_row(a as u32, b as u32, &px[..count]) {
                count as i64
            } else {
                -EINVAL
            }
        }
        nr::STATFS => {
            let Some((free, total)) = storage::with_fs(|fs| (fs.free_bytes(), fs.total_bytes())) else {
                return -EIO;
            };
            let mut out = [0u8; 16];
            out[..8].copy_from_slice(&free.to_le_bytes());
            out[8..].copy_from_slice(&total.to_le_bytes());
            if !p.space.write(a, &out) {
                return -EFAULT;
            }
            0
        }
        nr::CLIP_GET => {
            let mut clip = [0u8; crate::clipboard::CAPACITY];
            let n = crate::clipboard::get(&mut clip);
            let k = n.min(b as usize);
            if k > 0 && !p.space.write(a, &clip[..k]) {
                return -EFAULT;
            }
            n as i64
        }
        nr::CLIP_SET => {
            let mut clip = [0u8; crate::clipboard::CAPACITY];
            let n = (b as usize).min(clip.len());
            if !p.space.read(a, &mut clip[..n]) {
                return -EFAULT;
            }
            crate::clipboard::set(&clip[..n]);
            n as i64
        }
        nr::WALLPAPER => match user_path(p, a) {
            Ok(path) => {
                super::window::request_wallpaper(path.bytes());
                0
            }
            Err(e) => e,
        },
        nr::WAIT => {
            let pid = a as u32;
            if let Some(code) = take_exit(p.pid, pid) {
                if b != 0 && !p.space.write(b, &code.to_le_bytes()) {
                    return -EFAULT;
                }
                return i64::from(pid);
            }
            if !procs().iter().any(|c| c.state != State::Free && c.pid == pid && c.parent == p.pid) {
                return -ECHILD;
            }
            p.state = State::Wait(pid);
            park(p, f);
        }
        nr::KILL => match (0..MAX).find(|&s| procs()[s].state != State::Free && procs()[s].pid == a as u32 && procs()[s].parent == p.pid) {
            Some(s) => {
                stop(s);
                0
            }
            None => -ECHILD,
        },
        nr::WIN_CLOSE => {
            if super::window::close(a as usize, p.pid) { 0 } else { -EBADF }
        }
        _ => -ENOSYS,
    }
}

fn file(p: &mut Process, fd: u64) -> Option<&mut File> {
    let i = fd.checked_sub(3)? as usize;
    p.files.get_mut(i)?.as_mut()
}

fn errno_of(e: Error) -> i64 {
    match e {
        Error::NotFound => -ENOENT,
        Error::NotADirectory => -ENOTDIR,
        Error::BadName => -ENAMETOOLONG,
        _ => -EIO,
    }
}

/// READDIR: list the folder at `va` into the program's buffer.
fn readdir(p: &mut Process, va: u64, buf: u64, len: u64, sizes: bool) -> i64 {
    const MAX: usize = 96;
    let path = match user_path(p, va) {
        Ok(path) => path,
        Err(e) => return e,
    };
    let listed = storage::with_fs(|fs| {
        let folder = fs.open(path.bytes())?;
        if !folder.dir {
            return Ok(None);
        }
        let mut entries = [fs.root_entry(); MAX];
        let n = fs.list(folder.cluster, &mut entries)?;
        Ok(Some((entries, n)))
    });
    let (entries, n) = match listed {
        Some(Ok(Some(l))) => l,
        Some(Ok(None)) => return -ENOTDIR,
        Some(Err(e)) => return errno_of(e),
        None => return -EIO,
    };
    let mut out = [0u8; 2048];
    let mut used = 0;
    let room = (len as usize).min(out.len());
    for e in &entries[..n.min(MAX)] {
        let name = &e.name[..usize::from(e.name_len)];
        let mut size = [0u8; 12];
        let mut k = 0;
        if sizes {
            let mut v = e.size;
            let mut digits = [0u8; 10];
            let mut d = 0;
            loop {
                digits[d] = b'0' + (v % 10) as u8;
                d += 1;
                v /= 10;
                if v == 0 {
                    break;
                }
            }
            size[0] = b'\t';
            k = 1;
            while d > 0 {
                d -= 1;
                size[k] = digits[d];
                k += 1;
            }
        }
        let line = name.len() + usize::from(e.dir) + k + 1;
        if used + line > room {
            break;
        }
        out[used..used + name.len()].copy_from_slice(name);
        used += name.len();
        if e.dir {
            out[used] = b'/';
            used += 1;
        }
        out[used..used + k].copy_from_slice(&size[..k]);
        used += k;
        out[used] = b'\n';
        used += 1;
    }
    if !p.space.write(buf, &out[..used]) {
        return -EFAULT;
    }
    used as i64
}

/// A NUL-terminated path from the program, resolved against its folder.
fn user_path(p: &Process, va: u64) -> Result<Path, i64> {
    let mut buf = [0u8; 256];
    let Some(text) = p.space.read_c_string(va, &mut buf) else {
        return Err(-EFAULT);
    };
    unix::resolve(&p.cwd, text).ok_or(-ENAMETOOLONG)
}

fn open(p: &mut Process, va: u64, flags: u64) -> i64 {
    let path = match user_path(p, va) {
        Ok(path) => path,
        Err(e) => return e,
    };
    let Some(slot) = p.files.iter().position(Option::is_none) else {
        return -EMFILE;
    };
    if flags & (O_WRONLY | O_RDWR) == 0 {
        if flags & (O_CREAT | O_TRUNC | O_APPEND) != 0 {
            return -EINVAL;
        }
        let entry = match storage::with_fs(|fs| unix::canonical(fs, &path)) {
            None => return -EIO,
            Some(Err(e)) => return errno_of(e),
            Some(Ok((_, e))) if e.dir => return -EISDIR,
            Some(Ok((_, e))) => e,
        };
        p.files[slot] = Some(File { entry, offset: 0, w: None });
        return slot as i64 + 3;
    }
    let name = path.name();
    if name.is_empty() || name.len() > 96 {
        return -ENAMETOOLONG;
    }
    let found = storage::with_fs(|fs| -> Result<(Entry, Option<Entry>), Error> {
        let (_, dir) = unix::canonical(fs, &path.parent())?;
        if !dir.dir {
            return Err(Error::NotADirectory);
        }
        match fs.find(dir.cluster, name) {
            Ok(e) => Ok((dir, Some(e))),
            Err(Error::NotFound) => Ok((dir, None)),
            Err(e) => Err(e),
        }
    });
    let (dir, old) = match found {
        None => return -EIO,
        Some(Err(e)) => return errno_of(e),
        Some(Ok(v)) => v,
    };
    match old {
        Some(e) if e.dir => return -EISDIR,
        None if flags & O_CREAT == 0 => return -ENOENT,
        _ => {}
    }
    let Some(buf) = alloc_wbuf() else {
        return -ENFILE;
    };
    let mut w = Writer { buf, len: 0, append: flags & O_APPEND != 0, dir: dir.cluster, name: [0; 96], name_len: name.len() };
    w.name[..name.len()].copy_from_slice(name);
    // Without O_TRUNC the old contents stay, to be overwritten or added to.
    if let Some(e) = old.filter(|_| flags & O_TRUNC == 0) {
        if e.size as usize > WBUF {
            // SAFETY: one CPU.
            unsafe { WBUF_USED[buf] = false };
            return -EFBIG;
        }
        let got = storage::with_fs(|fs| fs.read(&e, 0, &mut wbuf(buf)[..e.size as usize]));
        w.len = match got {
            Some(Ok(n)) => n,
            _ => {
                // SAFETY: one CPU.
                unsafe { WBUF_USED[buf] = false };
                return -EIO;
            }
        };
    }
    let offset = if w.append { w.len as u32 } else { 0 };
    p.files[slot] = Some(File { entry: old.unwrap_or(dir), offset, w: Some(w) });
    slot as i64 + 3
}

/// `write` to a file opened for writing: into its buffer at the offset.
fn write_file(p: &mut Process, fd: u64, va: u64, len: u64) -> i64 {
    if !p.space.check(va, len, false) {
        return -EFAULT;
    }
    let Some(i) = fd.checked_sub(3).map(|i| i as usize).filter(|&i| i < FILES) else {
        return -EBADF;
    };
    let Some(File { offset, w: Some(mut w), entry }) = p.files[i] else {
        return -EBADF;
    };
    let at = if w.append { w.len } else { offset as usize };
    let n = (len as usize).min(WBUF - at.min(WBUF));
    if n == 0 && len > 0 {
        return -EFBIG;
    }
    p.space.read(va, &mut wbuf(w.buf)[at..at + n]);
    w.len = w.len.max(at + n);
    p.files[i] = Some(File { entry, offset: (at + n) as u32, w: Some(w) });
    n as i64
}

fn read(p: &mut Process, fd: u64, va: u64, len: u64) -> i64 {
    if fd == 0 && p.pin != NO_PIPE {
        let r = ring(p.pin);
        if r.is_empty() {
            return if ends(p.pin).0 { WAIT_PIPE } else { 0 };
        }
        let n = (len as usize).min(r.len).min(512);
        if !p.space.check(va, n as u64, true) {
            return -EFAULT;
        }
        let mut chunk = [0u8; 512];
        let got = r.take(&mut chunk[..n]);
        p.space.write(va, &chunk[..got]);
        return got as i64;
    }
    if fd == 0 {
        if p.in_len > 0 {
            let n = (len as usize).min(p.in_len);
            if !p.space.check(va, n as u64, true) {
                return -EFAULT;
            }
            let (head, _) = p.input.split_at(n);
            p.space.write(va, head);
            p.input.copy_within(n..p.in_len, 0);
            p.in_len -= n;
            return n as i64;
        }
        if p.owner == 255 {
            // Run synchronously: input is the pipe in front of it, if any.
            // SAFETY: set by `run` for this program's whole life; one CPU.
            let (at, total, pos) = unsafe { SYNC_IN };
            let n = (len as usize).min(total - pos);
            if !p.space.check(va, n as u64, true) {
                return -EFAULT;
            }
            if n > 0 {
                // SAFETY: the caller's input stays put while `run` runs.
                let src = unsafe { core::slice::from_raw_parts((at + pos) as *const u8, n) };
                p.space.write(va, src);
                unsafe { SYNC_IN.2 += n };
            }
            return n as i64;
        }
        if p.eof {
            return 0; // end of input
        }
        return WAIT_INPUT;
    }
    if !p.space.check(va, len, true) {
        return -EFAULT;
    }
    let Some(i) = fd.checked_sub(3).map(|i| i as usize).filter(|&i| i < FILES) else {
        return -EBADF;
    };
    let Some(mut f) = p.files[i] else {
        return -EBADF;
    };
    if let Some(w) = f.w {
        let from = (f.offset as usize).min(w.len);
        let n = (len as usize).min(w.len - from);
        p.space.write(va, &wbuf(w.buf)[from..from + n]);
        f.offset += n as u32;
        p.files[i] = Some(f);
        return n as i64;
    }
    let mut done = 0u64;
    let mut chunk = [0u8; 512];
    while done < len {
        let want = (len - done).min(512) as usize;
        let got = match storage::with_fs(|fs| fs.read(&f.entry, f.offset, &mut chunk[..want])) {
            None => return -EIO,
            Some(Err(e)) => return errno_of(e),
            Some(Ok(n)) => n,
        };
        if got == 0 {
            break;
        }
        p.space.write(va + done, &chunk[..got]);
        f.offset += got as u32;
        done += got as u64;
        if got < want {
            break;
        }
    }
    p.files[i] = Some(f);
    done as i64
}

fn brk(p: &mut Process, to: u64) -> i64 {
    if to < p.brk_start || to > p.brk_start + HEAP_MAX {
        return p.brk as i64;
    }
    let Some(f) = frames() else {
        return p.brk as i64;
    };
    let mut page = p.brk.div_ceil(PAGE) * PAGE;
    let first = page;
    let free_before = f.available();
    while page < to {
        if p.space.map(f, page, WRITABLE | no_exec()).is_none() {
            diag!(
                "brk FAIL pid={} brk={:#x} to={:#x} asked_pages={} mapped_pages={} pool_free_before={} pool_free_now={} pool_total={}",
                p.pid,
                p.brk,
                to,
                to.saturating_sub(first).div_ceil(PAGE),
                (page - first) / PAGE,
                free_before,
                f.available(),
                f.total()
            );
            return p.brk as i64;
        }
        page += PAGE;
    }
    if page - first >= 256 * PAGE {
        diag!(
            "brk ok pid={} to={:#x} pages={} pool_free_before={} pool_free_now={} pool_total={}",
            p.pid,
            to,
            (page - first) / PAGE,
            free_before,
            f.available(),
            f.total()
        );
    }
    p.brk = p.brk.max(to);
    p.brk as i64
}

/// Map the program's segments and stack and fill them from the disk.
fn load(p: &mut Process, f: &mut Frames, program: &Path, args: &[&[u8]]) -> Result<(), &'static str> {
    let nx = no_exec();
    let stack_bottom = STACK_TOP - STACK_PAGES * PAGE;
    let image = storage::with_fs(|fs| -> Result<elf::Image, &'static str> {
        let (_, e) = unix::canonical(fs, program).map_err(|e| e.message())?;
        if e.dir {
            return Err("is a folder");
        }
        let mut head = [0u8; 4096];
        let n = fs.read(&e, 0, &mut head[..(e.size as usize).min(4096)]).map_err(|e| e.message())?;
        let image = elf::parse(&head[..n], u64::from(e.size), stack_bottom - PAGE)?;
        for s in image.segments() {
            let flags = if s.write { WRITABLE } else { 0 } | if s.exec { 0 } else { nx };
            let mut va = s.vaddr & !(PAGE - 1);
            while va < s.vaddr + s.memsz {
                p.space.map(f, va, flags).ok_or("not enough memory")?;
                va += PAGE;
            }
            let mut done = 0u64;
            while done < s.filesz {
                let at = s.vaddr + done;
                let off = at % PAGE;
                let n = (PAGE - off).min(s.filesz - done);
                let (frame, _) = p.space.translate(at).ok_or("not enough memory")?;
                let page = bytes(frame - off);
                let want = &mut page[off as usize..(off + n) as usize];
                let got = fs.read(&e, (s.offset + done) as u32, want).map_err(|e| e.message())?;
                if got < n as usize {
                    return Err("the file ended early");
                }
                done += n;
            }
        }
        Ok(image)
    })
    .ok_or("No disk is mounted.")??;
    for i in 0..STACK_PAGES {
        p.space.map(f, STACK_TOP - (i + 1) * PAGE, WRITABLE | nx).ok_or("not enough memory")?;
    }
    let mut top = [0u8; 4096];
    let (rsp, argv) = elf::initial_stack(STACK_TOP, args, &mut top).ok_or("the arguments are too long")?;
    p.space.load(STACK_TOP - PAGE, &top);
    p.brk_start = image.end().div_ceil(PAGE) * PAGE;
    p.brk = p.brk_start;
    p.frame = Frame::ZERO;
    p.frame.rip = image.entry;
    p.frame.rsp = rsp;
    p.frame.rdi = args.len() as u64;
    p.frame.rsi = argv;
    p.frame.rflags = 0x2;
    Ok(())
}

/// Set up a program in a free slot; returns its slot.
fn create(cwd: Path, program: &Path, args: &[&[u8]], owner: u8, background: bool) -> Result<usize, &'static str> {
    let f = frames().ok_or("no memory for programs")?;
    let slot = procs().iter().position(|p| p.state == State::Free).ok_or("too many programs running")?;
    let p = &mut procs()[slot];
    *p = Process::EMPTY;
    p.space = Space::new(f).ok_or("out of memory")?;
    p.cwd = cwd;
    p.owner = owner;
    p.background = background;
    let name = args.first().copied().unwrap_or(b"?");
    let n = name.len().min(32);
    p.name[..n].copy_from_slice(&name[..n]);
    p.name_len = n;
    // SAFETY: one CPU.
    p.pid = unsafe {
        let pid = NEXT_PID;
        NEXT_PID += 1;
        pid
    };
    p.group = p.pid;
    p.parent = 0;
    p.held = 0;
    p.fd0 = 0;
    p.fd1 = 0;
    p.fd2 = 0;
    p.fx = Fx::INIT;
    if let Err(e) = load(p, f, program, args) {
        p.space.destroy(f);
        p.state = State::Free;
        return Err(e);
    }
    p.state = State::Runnable;
    KILLED[slot].store(false, Ordering::Relaxed);
    give_back(slot); // publish the new slot to the APs
    Ok(slot)
}

fn release(slot: usize, commit: bool) {
    let p = &mut procs()[slot];
    close_all(p, commit);
    super::window::close_owned(p.pid);
    if AUDIO_OWNER.compare_exchange(p.pid, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        crate::audio::stop();
    }
    let pid = p.pid;
    for e in exits().iter_mut().filter(|e| e.0 == pid) {
        *e = (0, 0, 0);
    }
    if p.pin != NO_PIPE {
        ends(p.pin).1 = false;
        p.pin = NO_PIPE;
    }
    if p.pout != NO_PIPE {
        ends(p.pout).0 = false;
        p.pout = NO_PIPE;
    }
    drop_held(p, u32::MAX);
    if let Some(f) = frames() {
        p.space.destroy(f);
    }
    WAITING_SYSCALLS.fetch_and(!(1u32 << slot), Ordering::Release);
    p.state = State::Free;
}

/// Run slot `slot` until it exits, faults or parks. Returns why.
fn step(slot: usize) -> u64 {
    // SAFETY: interrupts are masked in the kernel; `enter` returns here.
    unsafe {
        percpu().current = slot;
        enter(proc_slot(slot))
    }
}

/// Programs run in the background of the desktop from now on.
pub fn set_async() {
    // SAFETY: one CPU.
    unsafe { ASYNC = true };
}

pub fn is_async() -> bool {
    // SAFETY: one CPU.
    unsafe { ASYNC }
}

/// Start a program owned by Terminal window `owner`; it runs in `pump`.
pub fn spawn(cwd: Path, program: &Path, args: &[&[u8]], owner: u8, background: bool) -> Result<u32, &'static str> {
    init_preemption();
    start_aps();
    let slot = create(cwd, program, args, owner, background)?;
    Ok(procs()[slot].pid)
}

/// Start `program` for the desktop (a launcher or Dock entry): in `/`,
/// output to the first Terminal, its normal end not reported.
pub fn launch(program: &Path, args: &[&[u8]]) -> Result<u32, &'static str> {
    init_preemption();
    start_aps();
    let slot = create(Path::ROOT, program, args, 0, true)?;
    procs()[slot].quiet = true;
    Ok(procs()[slot].pid)
}

/// Start the programs of a pipeline at once, each one's output piped
/// into the next one's input; the last one writes to the Terminal.
/// Returns the last program's pid.
pub fn spawn_pipeline(
    cwd: Path,
    stages: &[(Path, &[&[u8]])],
    owner: u8,
    background: bool,
) -> Result<u32, &'static str> {
    init_preemption();
    start_aps();
    let mut slots = [0usize; MAX];
    let mut made = 0usize;
    let mut fail = None;
    for (k, (program, args)) in stages.iter().enumerate() {
        if k >= MAX {
            fail = Some("too many programs running");
            break;
        }
        // Earlier stages end quietly; the last one reports like any job.
        match create(cwd, program, args, owner, background && k + 1 == stages.len()) {
            Ok(slot) => {
                slots[k] = slot;
                made += 1;
            }
            Err(e) => {
                fail = Some(e);
                break;
            }
        }
    }
    if fail.is_none() {
        for k in 0..made.saturating_sub(1) {
            let Some(pipe) = alloc_pipe() else {
                fail = Some("too many pipes");
                break;
            };
            procs()[slots[k]].pout = pipe;
            procs()[slots[k + 1]].pin = pipe;
        }
    }
    if let Some(e) = fail {
        for &slot in &slots[..made] {
            release(slot, false);
        }
        return Err(e);
    }
    let group = procs()[slots[0]].pid;
    for &slot in &slots[..made] {
        procs()[slot].group = group;
        procs()[slot].quiet = true;
    }
    procs()[slots[made - 1]].quiet = false;
    Ok(procs()[slots[made - 1]].pid)
}

/// Give the programs about `budget_ms` of CPU, round robin, and report
/// their output and their ends.
pub fn pump(budget_ms: u64, sink: &mut dyn FnMut(super::Event<'_>)) {
    let start = crate::timer::now_ms();
    let mut turn = 0;
    loop {
        let mut ran = false;
        for slot in 0..MAX {
            if !take(slot, BSP_OWNER) {
                continue; // running on an AP
            }
            ran |= pump_slot(slot, sink);
            give_back(slot);
        }
        turn += 1;
        let spent = match (start, crate::timer::now_ms()) {
            (Some(a), Some(b)) => b - a,
            _ => budget_ms,
        };
        // While programs run on the APs, keep serving their calls for the
        // rest of the budget instead of leaving them to the next frame.
        let on_aps = smp_on()
            && OWNER.iter().any(|o| {
                let v = o.load(Ordering::Relaxed);
                v != FREE_OWNER && v != BSP_OWNER
            });
        if spent >= budget_ms || (!on_aps && (!ran || turn > 64)) {
            return;
        }
        if !ran {
            core::hint::spin_loop();
        }
    }
}

/// Children that ended, waiting for their parent's `wait`:
/// (parent pid, child pid, exit code; -1 for a fault).
static mut EXITS: [(u32, u32, i32); 16] = [(0, 0, 0); 16];

fn exits() -> &'static mut [(u32, u32, i32); 16] {
    // SAFETY: only CPU 0 (dispatch, pump) touches it.
    unsafe { &mut *addr_of_mut!(EXITS) }
}

fn take_exit(parent: u32, child: u32) -> Option<i32> {
    let e = exits().iter_mut().find(|e| e.0 == parent && e.1 == child && parent != 0)?;
    let code = e.2;
    *e = (0, 0, 0);
    Some(code)
}

/// Close the pipe ends of `p` picked by `mask` (bit layout of `held`).
fn drop_held(p: &mut Process, mask: u32) {
    for i in 0..PIPES as u8 {
        if p.held & mask & (1 << i) != 0 {
            ends(i).0 = false;
        }
        if p.held & mask & (1 << (16 + i)) != 0 {
            ends(i).1 = false;
        }
    }
    p.held &= !mask;
}

/// io byte for the child's fd 2: send it wherever fd 1 goes (2>&1).
const ERR_TO_OUT: u8 = 0x7f;

/// SPAWN(path, argv, argc, io): start a child of `p` in its cwd and
/// Terminal. `io` low byte is the child's fd 0, the next byte its fd 1,
/// the third its fd 2 (0x80 | fd or ERR_TO_OUT only):
/// 0 keeps the Terminal, 1-8 is pipe id + 1 (an end from the caller's
/// PIPE), 0x80 | fd is one of the caller's open files. Pipe ends and
/// files move to the child: the caller no longer has them.
fn spawn_child(p: &mut Process, path: u64, argv: u64, argc: u64, io: u64) -> i64 {
    const MOST: usize = 12;
    if argc == 0 || argc as usize > MOST || io > 0xff_ffff {
        return -EINVAL;
    }
    let (in_b, out_b, err_b) = ((io & 0xff) as u8, (io >> 8) as u8, (io >> 16) as u8);
    let file_of = |b: u8| (b & 0x80 != 0).then(|| usize::from(b & 0x7f).wrapping_sub(3));
    let (fin, fout, ferr) = (file_of(in_b), file_of(out_b), file_of(err_b));
    if err_b != 0 && err_b != ERR_TO_OUT && ferr.is_none() {
        return -EINVAL;
    }
    for f in [fin, fout, ferr].into_iter().flatten() {
        if f >= FILES || p.files[f].is_none() {
            return -EBADF;
        }
    }
    if (fin.is_some() && (fin == fout || fin == ferr)) || (fout.is_some() && fout == ferr) {
        return -EINVAL;
    }
    let pin = if fin.is_some() { 0 } else { in_b };
    let pout = if fout.is_some() { 0 } else { out_b };
    if pin != 0 && (usize::from(pin) > PIPES || p.held & (1 << (16 + pin - 1)) == 0) {
        return -EBADF;
    }
    if pout != 0 && (usize::from(pout) > PIPES || p.held & (1 << (pout - 1)) == 0) {
        return -EBADF;
    }
    let program = match user_path(p, path) {
        Ok(path) => path,
        Err(e) => return e,
    };
    let mut store = [[0u8; 128]; MOST];
    let mut lens = [0usize; MOST];
    for i in 0..argc as usize {
        let mut ptr = [0u8; 8];
        if !p.space.read(argv + 8 * i as u64, &mut ptr) {
            return -EFAULT;
        }
        let Some(text) = p.space.read_c_string(u64::from_le_bytes(ptr), &mut store[i]) else {
            return -EFAULT;
        };
        lens[i] = text.len();
    }
    let mut args: [&[u8]; MOST] = [b""; MOST];
    for i in 0..argc as usize {
        args[i] = &store[i][..lens[i]];
    }
    let (cwd, owner, me) = (p.cwd, p.owner, p.pid);
    match create(cwd, &program, &args[..argc as usize], owner, true) {
        Ok(slot) => {
            let c = &mut procs()[slot];
            c.parent = me;
            if pin != 0 {
                c.pin = pin - 1;
                p.held &= !(1 << (16 + pin - 1));
            }
            if pout != 0 {
                c.pout = pout - 1;
                p.held &= !(1 << (pout - 1));
            }
            // A fresh child has no files: they land in slots 0 and 1.
            let mut next = 0;
            if err_b == ERR_TO_OUT {
                c.fd2 = ERR_TO_OUT;
            }
            for (from, fd) in [(fin, &mut c.fd0), (fout, &mut c.fd1), (ferr, &mut c.fd2)] {
                if let Some(i) = from {
                    c.files[next] = p.files[i].take();
                    *fd = 3 + next as u8;
                    next += 1;
                }
            }
            i64::from(c.pid)
        }
        Err(_) => -ENOENT,
    }
}

/// One slot's turn in `pump` (the caller holds it): wake it, serve its
/// system call, or run it here; report output and its end. True if it ran.
fn pump_slot(slot: usize, sink: &mut dyn FnMut(super::Event<'_>)) -> bool {
    let now = crate::timer::now_ms().unwrap_or(0);
    let p = &mut procs()[slot];
    if p.state != State::Free && KILLED[slot].swap(false, Ordering::AcqRel) {
        release(slot, false);
        return false;
    }
    let mut served = false;
    match p.state {
        State::Free => return false,
        State::Sleeping(wake) if now >= wake => p.state = State::Runnable,
        State::Input if p.in_len > 0 || p.eof => p.state = State::Runnable,
        State::Pipe(true) if !ring(p.pin).is_empty() || !ends(p.pin).0 => p.state = State::Runnable,
        State::Pipe(false) if !ring(p.pout).is_full() || !ends(p.pout).1 => p.state = State::Runnable,
        State::Event(w, _) if super::window::ready(usize::from(w), p.pid) => p.state = State::Runnable,
        State::Event(_, until) if until != 0 && now >= until => {
            // Timed out: finish the call with 2 instead of running it again.
            p.frame.rip += 2;
            p.frame.rax = 2;
            p.state = State::Runnable;
        }
        State::Wait(child) if exits().iter().any(|e| e.0 == p.pid && e.1 == child) || !procs().iter().any(|c| c.state != State::Free && c.pid == child) => p.state = State::Runnable,
        State::Syscall | State::Faulted => served = true,
        State::Runnable => {}
        _ => return false,
    }
    if p.owner == 255 {
        return false; // run synchronously by `run`
    }
    let why = match p.state {
        State::Faulted => FAULTED,
        State::Syscall => {
            WAITING_SYSCALLS.fetch_and(!(1u32 << slot), Ordering::Release);
            // SAFETY: the BSP's escape point; dispatch runs on the BSP.
            unsafe {
                PERCPU[0].current = slot;
                syllaslop_call_escape(serve_call as usize, slot as u64, addr_of_mut!(PERCPU[0].kernel_rsp))
            }
        }
        // The APs run it.
        _ if smp_on() => return served,
        _ => step(slot),
    };
    let p = &mut procs()[slot];
    if p.out_len > 0 {
        sink(super::Event::Output { owner: p.owner, pid: p.pid, bytes: &p.out[..p.out_len] });
        p.out_len = 0;
    }
    let outcome = match why {
        PARKED | SERVED => return true,
        EXITED => Outcome::Exited(p.code),
        _ => Outcome::Faulted,
    };
    if p.quiet && matches!(outcome, Outcome::Exited(_)) {
        release(slot, true);
        return true;
    }
    // A child's end goes to its parent's wait (if the parent still runs).
    if p.parent != 0 && procs().iter().any(|q| q.state != State::Free && q.pid == p.parent) {
        let code = match outcome {
            Outcome::Exited(c) => c,
            Outcome::Faulted => -1,
        };
        if let Some(e) = exits().iter_mut().find(|e| e.0 == 0) {
            *e = (p.parent, p.pid, code);
        }
        if outcome == Outcome::Faulted {
            sink(super::Event::Output { owner: p.owner, pid: p.pid, bytes: &p.message[..p.message_len] });
            sink(super::Event::Output { owner: p.owner, pid: p.pid, bytes: b"\n" });
        }
        release(slot, matches!(outcome, Outcome::Exited(_)));
        return true;
    }
    sink(super::Event::Ended {
        owner: p.owner,
        pid: p.pid,
        name: &p.name[..p.name_len],
        outcome,
        message: &p.message[..p.message_len],
        background: p.background,
    });
    release(slot, matches!(outcome, Outcome::Exited(_)));
    true
}

/// Who reads the Terminal for foreground program `pid`: its newest
/// running child that reads the Terminal (no pipe on fd 0), and so on
/// down; `pid` itself when it has none. A shell waiting on a child thus
/// passes typed lines, Ctrl+D included, to the child.
fn reader(pid: u32) -> u32 {
    let mut cur = pid;
    for _ in 0..MAX {
        let next = procs()
            .iter()
            .filter(|c| c.state != State::Free && c.parent == cur && c.pin == NO_PIPE)
            .map(|c| c.pid)
            .max();
        match next {
            Some(c) => cur = c,
            None => break,
        }
    }
    cur
}

/// Typed input for program `pid` (Enter adds the newline).
pub fn input(pid: u32, bytes: &[u8]) {
    let pid = reader(pid);
    if let Some(p) = procs().iter_mut().find(|p| p.state != State::Free && p.pid == pid) {
        let n = bytes.len().min(IN - p.in_len);
        p.input[p.in_len..p.in_len + n].copy_from_slice(&bytes[..n]);
        p.in_len += n;
    }
}

/// End of input (Ctrl+D) for program `pid`.
pub fn eof(pid: u32) {
    let pid = reader(pid);
    if let Some(p) = procs().iter_mut().find(|p| p.state != State::Free && p.pid == pid) {
        p.eof = true;
    }
}

/// Stop program `pid`, the rest of its pipeline and every program they
/// started. Returns whether it existed.
pub fn kill(pid: u32) -> bool {
    let Some(slot) = (0..MAX).find(|&s| procs()[s].state != State::Free && procs()[s].pid == pid) else {
        return false;
    };
    let group = procs()[slot].group;
    let live = |s: usize| procs()[s].state != State::Free;
    let mut doomed = 0u32;
    for s in 0..MAX {
        if live(s) && procs()[s].group == group {
            doomed |= 1 << s;
        }
    }
    // Add children of doomed programs until nothing changes.
    loop {
        let before = doomed;
        for s in 0..MAX {
            let parent = procs()[s].parent;
            if live(s) && parent != 0 && (0..MAX).any(|d| doomed & (1 << d) != 0 && procs()[d].pid == parent) {
                doomed |= 1 << s;
            }
        }
        if doomed == before {
            break;
        }
    }
    for s in 0..MAX {
        if doomed & (1 << s) != 0 {
            stop(s);
        }
    }
    true
}

/// Ctrl+C for foreground program `pid`. If it runs children (a shell
/// waiting on a command), stop them and their own children, and give the
/// parent exit code 130 for each, as a shell expects; the parent keeps
/// running. Otherwise stop it like `kill`. True if `pid` still runs.
pub fn interrupt(pid: u32) -> bool {
    let kids = procs().iter().filter(|c| c.state != State::Free && c.parent == pid).count();
    if kids == 0 || !procs().iter().any(|p| p.state != State::Free && p.pid == pid) {
        kill(pid);
        return false;
    }
    for s in 0..MAX {
        let c = &procs()[s];
        if c.state == State::Free || c.parent != pid {
            continue;
        }
        let child = c.pid;
        if let Some(e) = exits().iter_mut().find(|e| e.0 == 0) {
            *e = (pid, child, 130);
        }
        kill(child);
    }
    true
}

/// Free slot `s` now, or (an AP or the pump holds it) once it comes back.
fn stop(s: usize) {
    if take(s, BSP_OWNER) {
        release(s, false);
        give_back(s);
    } else {
        KILLED[s].store(true, Ordering::Release);
    }
}

/// Stop every program of Terminal window `owner` (its window closed).
pub fn kill_owned(owner: u8) {
    for slot in 0..MAX {
        if procs()[slot].state != State::Free && procs()[slot].owner == owner {
            stop(slot);
        }
    }
}

/// Every program: pid, state letter, timer slices, name, owner.
pub fn list(each: &mut dyn FnMut(u32, char, u64, &[u8], u8)) {
    for p in procs().iter() {
        let stat = match p.state {
            State::Free => continue,
            State::Runnable => 'R',
            State::Input | State::Sleeping(_) | State::Pipe(_) | State::Event(..) => 'S',
            State::Syscall => 'R',
            State::Wait(_) => 'S',
            State::Faulted => 'Z',
        };
        each(p.pid, stat, p.ticks, &p.name[..p.name_len], p.owner);
    }
}

/// Timer slices per second, for `ps`.
pub fn hz() -> u32 {
    HZ
}

/// Run the program at `program` with `args` (args[0] is its name) until
/// it ends, passing what it writes to `sink` (pipelines and the text
/// console use this; it does not share the CPU with the desktop).
/// Standard input of the program `run` is running: address, length, read.
static mut SYNC_IN: (usize, usize, usize) = (0, 0, 0);

pub fn run(
    cwd: Path,
    program: &Path,
    args: &[&[u8]],
    stdin: &[u8],
    sink: &mut dyn FnMut(&[u8]),
) -> Result<Ran, &'static str> {
    if is_async() {
        init_preemption();
    }
    let slot = create(cwd, program, args, 255, false)?;
    // SAFETY: one CPU; cleared below before `stdin` goes away.
    unsafe { SYNC_IN = (stdin.as_ptr() as usize, stdin.len(), 0) };
    let outcome = loop {
        let why = step(slot);
        let p = &mut procs()[slot];
        if p.out_len > 0 {
            sink(&p.out[..p.out_len]);
            p.out_len = 0;
        }
        match why {
            PARKED => continue,
            EXITED => break Outcome::Exited(p.code),
            _ => break Outcome::Faulted,
        }
    };
    // SAFETY: one CPU.
    unsafe { SYNC_IN = (0, 0, 0) };
    let p = &procs()[slot];
    let ran = Ran { pid: p.pid, outcome, message: p.message, len: p.message_len };
    release(slot, matches!(outcome, Outcome::Exited(_)));
    Ok(ran)
}
