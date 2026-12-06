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

Frames come from a 24 MiB pool taken from the RAM arena once (16 MiB if
the arena is short). Every frame,
page tables included, goes back to the pool when the program ends. The pool
held 6 clocks, 2 calculators and 8 `/bin/spin` at once (16 MiB, QEMU
with 128 MiB); `/bin/view` needs the file, the decoded picture and, for
PNG, the inflate buffer (up to about 12 MiB for a 4 MiB PNG). brk never
gives memory back, so `/bin/view` reuses its heap for the next picture.

## System calls

`syscall` with the number in rax, arguments in rdi, rsi, rdx; the result
comes back in rax, negative for an error (Linux numbers where they exist).
Every pointer is checked against the program's own page tables before the
kernel reads or writes through it.

| rax | call | notes |
| --- | --- | --- |
| 0 | read(fd, buf, len) | files; fd 0 reads end-of-file for now |
| 1 | write(fd, buf, len) | fd 1 and 2 go to the Terminal |
| 2 | open(path, flags) | O_RDONLY, or O_WRONLY/O_RDWR with O_CREAT, O_TRUNC, O_APPEND (see Files) |
| 3 | close(fd) | |
| 8 | seek(fd, offset, whence) | |
| 12 | brk(addr) | |
| 24 | yield() | |
| 35 | sleep(ms) | up to 10 s |
| 39 | getpid() | |
| 60 | exit(code) | |
| 79 | getcwd(buf, len) | |
| 80 | chdir(path) | |
| 201 | time(what) | 0: Unix seconds; 1: the desktop's UTC offset in minutes; 2: 1 for a 12-hour clock |
| 1000 | win_create(w, h, title) | a desktop window with w x h content (max 640 x 480); returns a handle |
| 1001 | win_blit(win, pixels) | copy w * h 0x00RRGGBB pixels to the window |
| 1002 | win_event(win, *event, ms) | 1 and the next event, waiting for one (ms > 0: at most that long, then 2); 0 once the window is gone |
| 1003 | win_close(win) | close the window |
| 1004 | spawn(path, argv, argc, io) | start a child program; returns its pid. io: low byte for its fd 0, next byte for its fd 1: 0 the Terminal, pipe id + 1, or 0x80 \| fd for one of the caller's open files (it moves to the child); third byte for its fd 2: 0 the Terminal, 0x80 \| fd, or 0x7f for wherever fd 1 goes |
| 1005 | wait(pid, *status) | wait for that child to end; its exit code (-1 if it faulted) |
| 1006 | kill(pid) | stop a child of this program |
| 1007 | pipe(0) / pipe(1, id) | a new pipe (its id) whose ends stay with the caller until spawn hands them over / drop the ends still held |
| 1008 | readdir(path, buf, len) | the folder's entries, one per line, folders ending in `/`; bytes written (whole lines, at most 96 entries) |
| 1009 | wallpaper(path) | ask the desktop to make that picture the wallpaper (it decodes and saves the choice); 0 once queued |
| 1010 | clip_get(buf, len) | the desktop clipboard's text (shared with the Terminal and Wander); its length, copied up to len |
| 1011 | clip_set(buf, len) | replace the clipboard's text (at most 8 KiB) |
| 1012 | open_doc(path) | ask the desktop to open the file in its program, as Files does (at most 4 waiting; EAGAIN past that) |
| 1013 | mkdir(path) | make a folder (EEXIST if the name is taken) |
| 1014 | remove(path) | delete a file or an empty folder |
| 1015 | list(path, buf, len) | as readdir, each line `name<TAB>size` |
| 1016 | statfs(out) | the disk's free and total bytes, two u64 |
| 1017 | sysinfo(which, buf, len) | a report as lines led by a tone byte (A, T, M): 0-3 the System Monitor tabs (sysinfo, cpu, memory, devices), 4 the version; the desktop remakes them once a second and the call copies them (a console command needs more stack than a system call has); its full length |

## Files

A file opened for writing is kept in a 1 MiB write buffer (4 such files
open at once across all programs) and written to disk on close, or when
the program ends for any reason (exit, crash, Ctrl+C, kill). Without
O_TRUNC the old contents are loaded first; with O_APPEND every write goes
to the end. Errors: ENOENT (no O_CREAT), EISDIR, ENFILE (no free buffer),
EFBIG (over 1 MiB). A disk error at close is returned by close.

`/bin/cp from to` and `/bin/tee [-a] file ...` use this. `cp` and `tee`
alone run the built-in commands; a path (`/bin/cp`, `./prog`) runs a
program. A program at the end of a pipeline reads the pipe on stdin.

## Pipes

In the desktop, a pipeline made only of programs (`/bin/spin 3 | /bin/upper`)
starts all its programs at once. Each `|` is a kernel pipe, a 4 KiB ring
(16 pipes in all). read on an empty pipe parks until data comes, and
returns 0 once the writer has ended; write to a full pipe parks; write
after the reader has ended returns EPIPE. The pipeline is one job of its
Terminal: the last program is the foreground one, Ctrl+C or `kill` stops
every program in it, and a final `&` runs it in the background. Only the
last program's end is reported. A pipeline with a built-in command, or
with `<` / `>`, runs stage by stage as before.

## Windows from programs

`kernel/user/window.rs` keeps up to 8 program windows. Each has a
surface of 640 x 480 pixels from the RAM arena (taken on first use, kept
for the slot) and a queue of 32 events. The desktop opens a window as
soon as a program asks (its content is the size asked for, the title the
one given), draws the surface each time a blit comes in, and puts keys
and clicks in the queue:

    struct Event { kind: u32, a: i32, b: i32, c: u32 }   // 16 bytes
    kind 1 key:   a = character, or 8 Backspace, 13 Enter, 27 Escape, 127 Delete,
                  9 Tab, 15 Ctrl+O, 0x11-0x14 Up, Down, Left, Right,
                  0x1c-0x1f Home, End, PageUp, PageDown, 0x0e F2,
                  3 Ctrl+C, 0x0b Ctrl+S, 22 Ctrl+V, 24 Ctrl+X
    kind 2 click: (a, b) in content coordinates, c = button (1 left, 2 right)
    kind 3 release: (a, b) where the button went up (may be outside), c = button
    kind 4 move:  (a, b); c = 0 hovering over the content, or the button
                  held since a click (a drag, may go outside)

win_event parks the program until an event arrives (it uses no CPU
meanwhile). A window goes when the program closes it or ends for any
reason; closing the window ends the program. A click (left or right) in
a program window holds the pointer for it: moves go to it while that
button is held, then the release, wherever the pointer is. With no
button held, moves over the content go to the window under the pointer;
a right click there goes to the program, not the desktop menu. Moves the program has
not read yet merge into the newest, so a slow program never falls
behind a drag. `user/syl.rs` has win_create, win_blit, win_event,
win_close and a `Canvas` (fill_rect, blend, line, and anti-aliased text
from DejaVu Sans Mono rendered at three real sizes, 7 x 14, 14 x 28 and
21 x 42, so scales 1-3 are never enlarged pixels; larger scales sample
the 3x glyphs bilinearly; `user/font.bin`, rebuilt by
tools/bake-user-font.py). `/bin/calc` and
`/bin/paint` (drag to draw, right-drag to erase, 5 colours, c clears,
the hovered position in its bar) are built on them, and so is the
desktop's Clock, Calculator, Image Viewer, Text Editor, Files, System
Monitor and About: their launcher and Dock entries start `/bin/clock`,
`/bin/calc`, `/bin/view`, `/bin/edit`, `/bin/files`, `/bin/monitor` and
`/bin/about`, and a picture or text file opened in Files starts
`/bin/view PATH` or `/bin/edit PATH` (`kernel/desktop/server.rs`, via
`user::launch`, quiet, output to the first Terminal), one process per
launch. `/bin/calc` carries its own copy of the console's precedence
parser (`+ - * / %`, parentheses, unary minus). It draws with `Canvas::disk`
and `Canvas::segment` (anti-aliased, SSE) and wakes with a 200 ms
win_event timeout to redraw when the second changes.
Not yet: the middle button, resizing, key-up events.

## Programs starting programs

Spawn-style, no fork: copying an address space (even copy-on-write) buys
little when every child immediately runs another program, and spawn needs
no page sharing between processes. A child starts in its parent's folder
and Terminal, in the background (typed lines still go to the foreground
program), with stdout and stderr on the Terminal. Its end goes to the
parent's `wait`, not to the Terminal; a fault message is still printed.
If the parent ends first, the child is reported like any job. `/bin/sh`
is a tiny shell built on spawn/wait: `name args...` runs /bin/name (or a
path), `a | b | c` (up to 4) joins children with pipes, `< in` on the
first program, `> out`, `>> out`, `2> err` or `2>> err` on the last,
`2>&1` on any (its fd 2 follows its fd 1: the pipe to the next program
or the `>` file), `cd DIR`, `exit [N]`.

Files for children: spawn's io byte 0x80 | fd moves one of the
caller's open files to the child as its fd 0 or fd 1 (the caller's fd
closes). The child's reads and writes on that fd go to the file; a file
opened for writing reaches the disk when the child ends, as with any
write buffer. sh opens `<`, `>` (create, truncate) and `>>` (append)
files before it starts the pipeline and hands each to its program.

Pipes for children: pipe(0) makes a kernel pipe (the same 4 KiB rings as
Terminal pipelines, 8 in all) and gives the caller both ends; spawn's io
argument (in r10) moves an end to the child as its fd 0 or fd 1. An end
closes when its holder ends or with pipe(1, id), so a reader sees end of
input once every writer is gone.

Terminal input: typed lines and Ctrl+D go to whoever reads the Terminal
for the foreground program: its newest running child with no pipe on
fd 0, and so on down (in `a | b`, that is `a`). The shell is parked in
wait meanwhile, so it never competes for the line. Ctrl+C with children
running stops them (and their children) and gives the parent exit code
130 for each; the parent keeps running. Without children, Ctrl+C stops
the program, its pipeline and anything it started; so does `kill PID`.

Not yet: here-documents, environment variables, Ctrl+Z, `n>` for fds other than 1 and 2.

## Control flow

The kernel stays single-threaded and runs with interrupts masked. Up to
16 programs live in a process table; they share one kernel stack, because
no program's kernel work outlives its return to the kernel loop. Entering
a program saves the kernel stack pointer and IRETQs to ring 3 with IF=1.
A program comes back in one of these ways, always by restoring that
stack pointer:

- `exit`, or a fault in ring 3 (the exception handler sees CS & 3 == 3);
- the timer: the PICs are remapped to vectors 32-47 with only IRQ0
  unmasked and PIT channel 0 runs at 250 Hz, so after at most 4 ms the
  tick saves the program's registers and parks it;
- a system call that must wait: output buffer full (parked at its
  SYSCALL, to retry), `read` from the Terminal with nothing typed (parked
  until input), or `sleep` (parked until the time, with the call done).

In the desktop, `Server::pump_programs` runs every runnable program round
robin for about 8 ms per frame and hands each program's output and its end
to the Terminal window that started it. A program typed at the prompt runs
in that Terminal's foreground: Enter sends the line to its standard input,
Ctrl+D ends that input, Ctrl+C stops it. `cmd &` runs it in the
background. `ps` lists programs and `kill PID` stops one. Closing a
Terminal stops its programs.

Programs in a pipeline, or in the text console, still run to the end
before the next stage (`user::run`).

There is one CPU in QEMU, so "at the same time" means time-shared, as on
any single-core machine.

## Floating point

Ring 3 has the x87 FPU and SSE/SSE2. Every CPU runs with CR0.MP set,
CR0.EM clear and CR4.OSFXSR/OSXMMEXCPT set (`arch/x86_64/boot.S`, the AP
trampoline in `kernel/smp.rs`). Each process keeps a 512-byte FXSAVE image
(`Process::fx`, starting as after FNINIT: FCW 0x037f, MXCSR 0x1f80, all
exceptions masked); `enter` restores it before IRETQ to ring 3 and saves it
when the program comes back, on whichever CPU ran it. The kernel is built
for `x86_64-unknown-none` (soft-float) and never touches these registers,
so nothing else has to save them.

Programs are built for `x86_64-unknown-linux-gnu`, `no_std`, so the
precompiled `core` uses SSE as well; `syl.rs` is compiled once as
`libsyl.rlib` and supplies memcpy, memmove, memset, memcmp and bcmp
(string instructions) and a dummy rust_eh_personality, and the
toolchain's rust-lld links each program against it with `user/link.ld`.
A program names its entry with `syl::entry!(main)`. `/bin/fpu [N]` sums 1/(i*i + k) twice and checks the runs
agree bit for bit: three copies at once give the same values as the host
on 1 and 2 CPUs.

## Not yet

- Pipes between programs and built-in commands (those buffer stage by stage).
- AVX and wider: ring 3 has x87 and SSE/SSE2 only (FXSAVE state, no
  XSAVE).
