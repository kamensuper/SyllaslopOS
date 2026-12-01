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
const POOL_FRAMES: usize = 4096;
const KSTACK: usize = 64 * 1024;
const OUT: usize = 4096;
const FILES: usize = 8;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

const PARKED: u64 = 0;
const EXITED: u64 = 1;
const FAULTED: u64 = 2;

global_asm!(
    r#"
.pushsection .text.user,"ax",@progbits
.global syllaslop_syscall_entry
syllaslop_syscall_entry:
    mov qword ptr [rip + SYLLASLOP_USER_RSP], rsp
    mov rsp, qword ptr [rip + SYLLASLOP_KERNEL_TOP]
    push 0x1b
    push qword ptr [rip + SYLLASLOP_USER_RSP]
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
    fn syllaslop_user_enter(frame: *const Frame, saved: *mut u64) -> u64;
    fn syllaslop_user_leave(saved: u64, value: u64) -> !;
}

#[no_mangle]
static mut SYLLASLOP_USER_RSP: u64 = 0;
#[no_mangle]
static mut SYLLASLOP_KERNEL_TOP: u64 = 0;
/// The kernel stack pointer `run` left from.
static mut KERNEL_RSP: u64 = 0;

#[repr(C, align(16))]
struct KernelStack([u8; KSTACK]);
static mut KERNEL_STACK: KernelStack = KernelStack([0; KSTACK]);

static mut FRAMES: Frames = Frames::empty();
static mut POOL_READY: bool = false;
static mut NEXT_PID: u32 = 1;
static mut RUNNING: bool = false;
static mut PROC: Process = Process::EMPTY;

#[derive(Clone, Copy)]
struct File {
    entry: Entry,
    offset: u32,
}

struct Process {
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
}

impl Process {
    const EMPTY: Self = Self {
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
                if let Some(pages) = crate::arena::ram().slice::<Page>(want) {
                    *addr_of_mut!(FRAMES) = Frames::new(pages);
                    POOL_READY = true;
                    break;
                }
                want /= 2;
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
    let top = addr_of_mut!(KERNEL_STACK) as u64 + KSTACK as u64;
    SYLLASLOP_KERNEL_TOP = top;
    interrupts::set_kernel_stack(top);
    p.frame.cs = u64::from(USER_CODE);
    p.frame.ss = u64::from(USER_DATA);
    // Arithmetic flags and DF only: no IOPL, no interrupts yet.
    p.frame.rflags = (p.frame.rflags & 0xcd5) | 0x2;
    let why = syllaslop_user_enter(&p.frame, addr_of_mut!(KERNEL_RSP));
    install(0);
    why
}

unsafe fn leave(why: u64) -> ! {
    syllaslop_user_leave(KERNEL_RSP, why)
}

fn proc() -> &'static mut Process {
    // SAFETY: one program at a time, and only kernel code touches it.
    unsafe { &mut *addr_of_mut!(PROC) }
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
    let result = dispatch(p, frame);
    frame.rax = result as u64;
}

fn dispatch(p: &mut Process, f: &mut Frame) -> i64 {
    let (a, b, c) = (f.rdi, f.rsi, f.rdx);
    match f.rax {
        nr::READ => read(p, a, b, c),
        nr::WRITE => {
            if a == 1 || a == 2 {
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
            } else if file(p, a).is_some() {
                -EROFS
            } else {
                -EBADF
            }
        }
        nr::OPEN => open(p, a, b),
        nr::CLOSE => match a {
            0..=2 => 0,
            fd if file(p, fd).is_some() => {
                p.files[(fd - 3) as usize] = None;
                0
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
                2 => i64::from(file.entry.size),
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
        nr::TIME => crate::time::now().unwrap_or(0),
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

/// A NUL-terminated path from the program, resolved against its folder.
fn user_path(p: &Process, va: u64) -> Result<Path, i64> {
    let mut buf = [0u8; 256];
    let Some(text) = p.space.read_c_string(va, &mut buf) else {
        return Err(-EFAULT);
    };
    unix::resolve(&p.cwd, text).ok_or(-ENAMETOOLONG)
}

fn open(p: &mut Process, va: u64, flags: u64) -> i64 {
    if flags != 0 {
        return -EROFS; // reading only, for now
    }
    let path = match user_path(p, va) {
        Ok(path) => path,
        Err(e) => return e,
    };
    let entry = match storage::with_fs(|fs| unix::canonical(fs, &path)) {
        None => return -EIO,
        Some(Err(e)) => return errno_of(e),
        Some(Ok((_, e))) if e.dir => return -EISDIR,
        Some(Ok((_, e))) => e,
    };
    match p.files.iter().position(Option::is_none) {
        Some(i) => {
            p.files[i] = Some(File { entry, offset: 0 });
            i as i64 + 3
        }
        None => -EMFILE,
    }
}

fn read(p: &mut Process, fd: u64, va: u64, len: u64) -> i64 {
    if fd == 0 {
        return 0; // no input yet: end of file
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
    while page < to {
        if p.space.map(f, page, WRITABLE | no_exec()).is_none() {
            return p.brk as i64;
        }
        page += PAGE;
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

/// Run the program at `program` with `args` (args[0] is its name) until
/// it ends, passing what it writes to `sink`.
pub fn run(cwd: Path, program: &Path, args: &[&[u8]], sink: &mut dyn FnMut(&[u8])) -> Result<Ran, &'static str> {
    // SAFETY: one CPU; RUNNING keeps runs from nesting.
    unsafe {
        if RUNNING {
            return Err("another program is running");
        }
    }
    let f = frames().ok_or("there is no memory for programs")?;
    let p = proc();
    *p = Process::EMPTY;
    p.space = Space::new(f).ok_or("not enough memory")?;
    p.cwd = cwd;
    // SAFETY: as above.
    p.pid = unsafe {
        let pid = NEXT_PID;
        NEXT_PID += 1;
        pid
    };
    if let Err(e) = load(p, f, program, args) {
        p.space.destroy(f);
        return Err(e);
    }
    // SAFETY: interrupts are masked in the kernel; `enter` returns here.
    let outcome = unsafe {
        RUNNING = true;
        let outcome = loop {
            let why = enter(p);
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
        RUNNING = false;
        outcome
    };
    p.space.destroy(f);
    p.files = [None; FILES];
    Ok(Ran { pid: p.pid, outcome, message: p.message, len: p.message_len })
}
