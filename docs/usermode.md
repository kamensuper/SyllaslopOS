# User mode (ring 3)

SyllaslopOS runs programs from the disk in ring 3. A program cannot touch
the kernel or another program's memory; if it faults, it ends and the
system carries on.

## Pieces

| Part | Where |
| --- | --- |
| GDT with ring-3 segments, TSS (RSP0 + IST stacks), SYSCALL MSRs | `kernel/interrupts.rs` |
| Frame pool and per-process page tables | `kernel/user/memory.rs` |
| ELF64 checks and the System V start stack | `kernel/user/elf.rs` |
| SYSCALL entry, entering ring 3, the system calls, faults | `kernel/user/process.rs` |
| `run` command, `/bin` lookup | `kernel/console/unix.rs` |
| Program runtime (`_start`, syscalls, `println!`) | `user/syl.rs` |
| Programs | `user/bin/*.rs`, linked by `user/link.ld` |

## Selectors

`0x08` kernel code, `0x10` kernel data, `0x18|3` user data, `0x20|3` user
code, `0x28` TSS. STAR[63:48] = 0x10, so SYSRET would load SS = 0x1b and
CS = 0x23 (the entry returns with IRETQ today, which uses the same values).

## Address space

The boot tables map physical 0-256 MiB at VA 0 through `low_pdpt[0]`
without the USER bit. A program owns **VA 1-2 GiB** (`low_pdpt[1]`): each
process has its own page directory there, installed while it runs and
removed afterwards. Keeping programs below 2 GiB lets them use the normal
small code model.

- Code from 0x4040_0000 (read-only, executable), rodata (read-only, NX),
  data and bss (writable, NX).
- Heap (`brk`) from the end of the image, up to 256 MiB.
- Stack: 32 pages (128 KiB) below 0x7ff0_0000, NX, with an unmapped
  guard page under it.
- Writable and executable at once is refused.

Frames come from a 16 MiB pool taken from the RAM arena once. Every frame,
page tables included, goes back to the pool when the program ends.

## System calls

`syscall` with the number in rax, arguments in rdi, rsi, rdx; the result
comes back in rax, negative for an error (Linux numbers where they exist).
Every pointer is checked against the program's own page tables before the
kernel reads or writes through it.

| rax | call | notes |
| --- | --- | --- |
| 0 | read(fd, buf, len) | files; fd 0 reads end-of-file for now |
| 1 | write(fd, buf, len) | fd 1 and 2 go to the Terminal |
| 2 | open(path, flags) | read-only for now (flags must be 0) |
| 3 | close(fd) | |
| 8 | seek(fd, offset, whence) | |
| 12 | brk(addr) | |
| 24 | yield() | |
| 35 | sleep(ms) | up to 10 s |
| 39 | getpid() | |
| 60 | exit(code) | |
| 79 | getcwd(buf, len) | |
| 80 | chdir(path) | |
| 201 | time() | Unix seconds |

## Control flow

The kernel stays single-threaded. `user::run` saves its stack pointer and
enters the program with IRETQ. The program comes back to `run` in three
ways, all by restoring that stack pointer:

- `exit`;
- a fault in ring 3 (the exception handler sees CS & 3 == 3);
- a system call that must wait (the 4 KiB output buffer is full): the
  program is parked at its SYSCALL instruction and resumed after `run`
  hands the output to the Terminal.

## Not yet

- No timer preemption: a program that loops forever keeps the CPU.
- One program at a time; no `fork`, no `ps`/`kill`.
- No keyboard input to programs, no writing files.
- Programs are soft-float (`x86_64-unknown-none`); SSE is not enabled for
  ring 3.
