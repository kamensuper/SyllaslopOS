//! syl: the runtime library every SyllaslopOS program links (built once
//! as libsyl.rlib, see the Makefile). It starts the program, wraps the
//! system calls (kernel/user/process.rs), and gives
//! print!/println!/eprintln!.
//!
//! A program is one file in user/bin:
//!
//!     #![no_std]
//!     #![no_main]
//!     #[macro_use]
//!     extern crate syl;
//!     syl::entry!(main);
//!     fn main(args: syl::Args) -> i32 { println!("hi"); 0 }

#![no_std]

use core::arch::{asm, global_asm};
use core::fmt;

global_asm!(
    ".pushsection .text._start,\"ax\",@progbits",
    ".global _start",
    "_start:",
    "mov rdi, rsp",
    "and rsp, -16",
    "call syl_start",
    "ud2",
    ".popsection",
);

/// System call numbers, shared with the kernel (kernel/user/mod.rs).
#[path = "../abi/nr.rs"]
pub mod nr;

#[inline(always)]
pub fn syscall(n: u64, a: u64, b: u64, c: u64) -> i64 {
    let r: i64;
    // SAFETY: the kernel validates every argument; SYSCALL clobbers rcx and r11.
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}

/// A call with a fourth argument (in r10, as on Linux).
#[inline(always)]
pub fn syscall4(n: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let r: i64;
    // SAFETY: as `syscall`.
    unsafe {
        asm!("syscall", inlateout("rax") n as i64 => r, in("rdi") a, in("rsi") b, in("rdx") c,
             in("r10") d, lateout("rcx") _, lateout("r11") _, options(nostack));
    }
    r
}

pub fn write(fd: u64, data: &[u8]) -> i64 {
    syscall(nr::WRITE, fd, data.as_ptr() as u64, data.len() as u64)
}

pub fn write_all(fd: u64, mut data: &[u8]) -> bool {
    while !data.is_empty() {
        let n = write(fd, data);
        if n <= 0 {
            return false;
        }
        data = &data[n as usize..];
    }
    true
}

pub fn read(fd: u64, buf: &mut [u8]) -> i64 {
    syscall(nr::READ, fd, buf.as_mut_ptr() as u64, buf.len() as u64)
}

fn with_c_path<T>(path: &[u8], f: impl FnOnce(u64) -> T, too_long: T) -> T {
    let mut buf = [0u8; 256];
    if path.len() >= buf.len() {
        return too_long;
    }
    buf[..path.len()].copy_from_slice(path);
    f(buf.as_ptr() as u64)
}

/// Open a file for reading; returns a descriptor or a negative error.
pub fn open(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::OPEN, p, 0, 0), -36)
}

pub const O_WRONLY: u64 = 1;
pub const O_RDWR: u64 = 2;
pub const O_CREAT: u64 = 0x40;
pub const O_TRUNC: u64 = 0x200;
pub const O_APPEND: u64 = 0x400;

/// Open with flags (O_*); writes reach the disk on close or exit.
pub fn open_with(path: &[u8], flags: u64) -> i64 {
    with_c_path(path, |p| syscall(nr::OPEN, p, flags, 0), -36)
}

/// Create a file, or empty an existing one, for writing.
pub fn create(path: &[u8]) -> i64 {
    open_with(path, O_WRONLY | O_CREAT | O_TRUNC)
}

/// Open a file for adding to its end, creating it if needed.
pub fn append(path: &[u8]) -> i64 {
    open_with(path, O_WRONLY | O_CREAT | O_APPEND)
}

/// Queue 48 kHz 16-bit stereo PCM samples (multiple of 2048 i16s = 4096 B).
/// Returns bytes accepted (0 if the DMA ring is full) or a negative errno.
pub fn audio_write(samples: &[i16]) -> i64 {
    syscall(nr::AUDIO_WRITE, samples.as_ptr() as u64, (samples.len() * 2) as u64, 0)
}

/// Stop audio playback and flush queued DMA buffers.
pub fn audio_stop() {
    let _ = syscall(nr::AUDIO_WRITE, 0, 0, 0);
}

/// An input event from a window (see docs/usermode.md).
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Event {
    pub kind: u32,
    pub a: i32,
    pub b: i32,
    pub c: u32,
}

/// A key: `a` is the character, or 8 Backspace, 13 Enter, 27 Escape,
/// 127 Delete, 9 Tab, 15 Ctrl+O, 0x11-0x14 the arrows Up, Down, Left,
/// Right, 0x1c-0x1f Home, End, PageUp, PageDown, 0x0e F2, and Ctrl+C 3,
/// Ctrl+S 0x0b, Ctrl+V 22, Ctrl+X 24.
pub const EV_KEY: u32 = 1;
/// A mouse button went down at (a, b) in the window.
pub const EV_DOWN: u32 = 2;
/// The button went up at (a, b) (may be outside the window).
pub const EV_UP: u32 = 3;
/// The pointer moved to (a, b) with the button held; unread moves merge.
pub const EV_MOVE: u32 = 4;
/// The window was resized to (a, b).
pub const EV_RESIZE: u32 = 5;

/// Square root (SSE).
pub fn sqrt(x: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
    // SAFETY: SSE is on for every program.
    unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x.max(0.0)))) }
}

pub fn floor(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x { i - 1 } else { i }
}

/// Sine, |error| < 4e-6 (folded into [-pi/2, pi/2], then a series).
pub fn sin(x: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    let mut x = x - 2.0 * PI * floor(x / (2.0 * PI) + 0.5) as f32;
    if x > PI / 2.0 {
        x = PI - x;
    } else if x < -PI / 2.0 {
        x = -PI - x;
    }
    let x2 = x * x;
    x * (1.0 - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0))))
}

pub fn cos(x: f32) -> f32 {
    sin(x + core::f32::consts::FRAC_PI_2)
}

/// Blend two 0x00RRGGBB colours: t = 0 gives `a`, 1 gives `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        ((x + (y - x) * t + 0.5) as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// Printable ASCII from DejaVu Sans Mono, 8-bit coverage, rendered at
/// three real sizes (tools/bake-user-font.py): FONT_W x FONT_H cells at
/// scale 1, then 2x and 3x cells, glyph after glyph.
static FONT: &[u8] = include_bytes!("font.bin");
pub const FONT_W: u32 = 7;
pub const FONT_H: u32 = 14;
const GLYPHS: usize = 95;

/// The baked glyph for `c` at scale 1-3: (coverage, width, height).
fn glyph(c: u8, scale: u32) -> (&'static [u8], u32, u32) {
    let s = scale.clamp(1, 3);
    let (w, h) = (FONT_W * s, FONT_H * s);
    let mut base = 0usize;
    for k in 1..s {
        base += GLYPHS * (FONT_W * FONT_H * k * k) as usize;
    }
    let size = (w * h) as usize;
    let at = base + (usize::from(c) - 32) * size;
    (&FONT[at..at + size], w, h)
}

/// Drawing on a window's pixels (0x00RRGGBB), clipped to its size.
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: u32,
    pub h: u32,
}

impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], w: u32, h: u32) -> Self {
        Self { px, w, h }
    }

    pub fn clear(&mut self, color: u32) {
        self.px.fill(color);
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: u32) {
        let x0 = x.max(0) as u32;
        let y0 = y.max(0) as u32;
        let x1 = ((x as i64 + w as i64).min(self.w as i64)).max(0) as u32;
        let y1 = ((y as i64 + h as i64).min(self.h as i64)).max(0) as u32;
        if x0 >= x1 {
            return;
        }
        for row in y0..y1 {
            let at = (row * self.w) as usize;
            if let Some(line) = self.px.get_mut(at + x0 as usize..at + x1 as usize) {
                line.fill(color);
            }
        }
    }

    /// Mix `color` over the pixel at (x, y) by `alpha` (0-255).
    pub fn blend(&mut self, x: i32, y: i32, color: u32, alpha: u32) {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h || alpha == 0 {
            return;
        }
        let Some(p) = self.px.get_mut((y as u32 * self.w + x as u32) as usize) else {
            return;
        };
        let mix = |s: u32| {
            let (b, c) = ((*p >> s) & 0xff, (color >> s) & 0xff);
            ((b * (255 - alpha) + c * alpha + 127) / 255) << s
        };
        *p = mix(16) | mix(8) | mix(0);
    }

    /// Draw `s` with its top-left at (x, y) in cells of FONT_W x FONT_H
    /// times `scale`; returns the x after the last glyph. Scales 1-3 use
    /// glyphs rendered at that size; larger ones sample the 3x glyphs
    /// smoothly. Bytes outside printable ASCII draw as '?'.
    pub fn text(&mut self, x: i32, y: i32, s: &[u8], color: u32, scale: u32) -> i32 {
        let scale = scale.max(1);
        let (cw, ch) = (FONT_W * scale, FONT_H * scale);
        let mut at = x;
        for &c in s {
            let c = if (32..127).contains(&c) { c } else { b'?' };
            let (g, gw, gh) = glyph(c, scale);
            if scale <= 3 {
                for gy in 0..gh {
                    for gx in 0..gw {
                        let a = u32::from(g[(gy * gw + gx) as usize]);
                        self.blend(at + gx as i32, y + gy as i32, color, a);
                    }
                }
            } else {
                // Bilinear, in 1/256 steps: no floating point in ring 3.
                for ty in 0..ch {
                    let sy = ((2 * ty + 1) * gh * 128 / ch).saturating_sub(128);
                    let (y0, fy) = ((sy >> 8).min(gh - 1), sy & 255);
                    let y1 = (y0 + 1).min(gh - 1);
                    for tx in 0..cw {
                        let sx = ((2 * tx + 1) * gw * 128 / cw).saturating_sub(128);
                        let (x0, fx) = ((sx >> 8).min(gw - 1), sx & 255);
                        let x1 = (x0 + 1).min(gw - 1);
                        let p = |xx: u32, yy: u32| u32::from(g[(yy * gw + xx) as usize]);
                        let top = p(x0, y0) * (256 - fx) + p(x1, y0) * fx;
                        let bottom = p(x0, y1) * (256 - fx) + p(x1, y1) * fx;
                        let a = (top * (256 - fy) + bottom * fy) >> 16;
                        self.blend(at + tx as i32, y + ty as i32, color, a);
                    }
                }
            }
            at += cw as i32;
        }
        at
    }

    /// A filled, anti-aliased disk at (cx, cy), radius r, shaded from
    /// `top` to `bottom` colour down its height.
    pub fn disk(&mut self, cx: f32, cy: f32, r: f32, top: u32, bottom: u32) {
        let (y0, y1) = (floor(cy - r - 1.0), floor(cy + r + 1.0) + 1);
        let (x0, x1) = (floor(cx - r - 1.0), floor(cx + r + 1.0) + 1);
        for y in y0..y1 {
            let t = ((y as f32 + 0.5 - (cy - r)) / (2.0 * r)).clamp(0.0, 1.0);
            let color = mix(top, bottom, t);
            for x in x0..x1 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let a = (r - sqrt(dx * dx + dy * dy) + 0.5).clamp(0.0, 1.0);
                self.blend(x, y, color, (a * 255.0) as u32);
            }
        }
    }

    /// An anti-aliased segment `width` wide with round ends.
    pub fn segment(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, color: u32) {
        let h = width / 2.0;
        let (lx, hx) = (floor(x0.min(x1) - h - 1.0), floor(x0.max(x1) + h + 1.0) + 1);
        let (ly, hy) = (floor(y0.min(y1) - h - 1.0), floor(y0.max(y1) + h + 1.0) + 1);
        let (vx, vy) = (x1 - x0, y1 - y0);
        let len2 = (vx * vx + vy * vy).max(1e-6);
        for y in ly..hy {
            for x in lx..hx {
                let (px, py) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                let t = ((px * vx + py * vy) / len2).clamp(0.0, 1.0);
                let (dx, dy) = (px - t * vx, py - t * vy);
                let a = (h - sqrt(dx * dx + dy * dy) + 0.5).clamp(0.0, 1.0);
                self.blend(x, y, color, (a * 255.0) as u32);
            }
        }
    }

    pub fn text_width(s: &[u8], scale: u32) -> u32 {
        s.len() as u32 * FONT_W * scale.max(1)
    }

    /// A line from (x0, y0) to (x1, y1) drawn with a `size` x `size` square.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, size: u32, color: u32) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let (mut x, mut y, mut err) = (x0, y0, dx + dy);
        let half = (size / 2) as i32;
        loop {
            self.fill_rect(x - half, y - half, size, size, color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }
}

/// Open a desktop window with `w` x `h` pixels of content; a handle or a
/// negative error. It closes when the program ends.
pub fn win_create(w: u32, h: u32, title: &[u8]) -> i64 {
    with_c_path(title, |t| syscall(nr::WIN_CREATE, w as u64, h as u64, t), -36)
}

/// Show `pixels` (w * h values, 0x00RRGGBB) in window `win`.
pub fn win_blit(win: u64, pixels: &[u32]) -> i64 {
    syscall(nr::WIN_BLIT, win, pixels.as_ptr() as u64, 0)
}

/// Show `pixels` at a new `w` x `h` surface size in window `win`.
pub fn win_blit_size(win: u64, pixels: &[u32], w: u32, h: u32) -> i64 {
    let packed = u64::from(w) | (u64::from(h) << 32);
    syscall(nr::WIN_BLIT, win, pixels.as_ptr() as u64, packed)
}

/// Wait for the next event in window `win`: 1 with `event` filled, 0 once
/// the window has been closed.
/// `win_event`, giving up after `ms` milliseconds: 2 when it times out.
pub fn win_event_timeout(win: u64, event: &mut Event, ms: u64) -> i64 {
    syscall(nr::WIN_EVENT, win, event as *mut Event as u64, ms.max(1))
}

pub fn win_event(win: u64, event: &mut Event) -> i64 {
    syscall(nr::WIN_EVENT, win, event as *mut Event as u64, 0)
}

pub fn win_close(win: u64) -> i64 {
    syscall(nr::WIN_CLOSE, win, 0, 0)
}

/// A resizable desktop window backed by a growing `brk` pixel buffer.
pub struct Window {
    pub id: u64,
    base: u64,
    cap: u64,
    pub w: u32,
    pub h: u32,
}

impl Window {
    pub fn open(w: u32, h: u32, title: &[u8]) -> Result<Self, i64> {
        let base = (brk(0) + 15) & !15;
        let cap = u64::from(w) * u64::from(h);
        if brk(base + cap * 4) < base + cap * 4 {
            return Err(-12);
        }
        let id = win_create(w, h, title);
        if id < 0 {
            return Err(id);
        }
        Ok(Self { id: id as u64, base, cap, w, h })
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        let len = (self.w * self.h) as usize;
        // SAFETY: `self.base` has `self.cap * 4 >= len * 4` bytes allocated via `brk`.
        unsafe { core::slice::from_raw_parts_mut(self.base as *mut u32, len) }
    }

    pub fn canvas(&mut self) -> Canvas<'_> {
        let (w, h) = (self.w, self.h);
        Canvas::new(self.pixels(), w, h)
    }

    pub fn present(&mut self) {
        let (id, w, h) = (self.id, self.w, self.h);
        let px = self.pixels();
        win_blit_size(id, px, w, h);
    }

    pub fn resize(&mut self, nw: u32, nh: u32, min_w: u32, min_h: u32) {
        let nw = nw.clamp(min_w, 1024);
        let nh = nh.clamp(min_h, 768);
        let need = u64::from(nw) * u64::from(nh);
        if need <= self.cap || brk(self.base + need * 4) >= self.base + need * 4 {
            self.cap = self.cap.max(need);
            self.w = nw;
            self.h = nh;
        }
    }
}

/// Fill a rectangle of a `w`-wide pixel buffer.
pub fn fill(px: &mut [u32], w: u32, x: u32, y: u32, rw: u32, rh: u32, color: u32) {
    for row in y..y + rh {
        let at = (row * w + x) as usize;
        if let Some(line) = px.get_mut(at..at + rw as usize) {
            line.fill(color);
        }
    }
}

/// Start `path` with `args` (args[0] is its name) as a child; its pid or
/// a negative error. It runs alongside; `wait` collects its exit code.
pub fn spawn(path: &[u8], args: &[&[u8]]) -> i64 {
    spawn_io(path, args, -1, -1)
}

/// A new pipe (its id, or a negative error). Both ends stay with this
/// program until `spawn_io` hands them to children; `drop_pipe` closes
/// whatever is left.
pub fn pipe() -> i64 {
    syscall(nr::PIPE, 0, 0, 0)
}

pub fn drop_pipe(id: i64) -> i64 {
    syscall(nr::PIPE, 1, id as u64, 0)
}

/// Pass to `spawn_io` to give the child open file `fd` (it moves to the
/// child; this program no longer has it).
pub fn file_io(fd: i64) -> i64 {
    FILE_IO | fd
}
const FILE_IO: i64 = 0x100;

fn io_byte(v: i64) -> u64 {
    match v {
        v if v >= FILE_IO => 0x80 | (v - FILE_IO) as u64 & 0x7f,
        v if v >= 0 => v as u64 + 1,
        _ => 0,
    }
}

/// `spawn`, with `stdin` as the child's fd 0 and `stdout` as its fd 1:
/// a pipe id from `pipe`, `file_io(fd)`, or -1 for the Terminal.
pub fn spawn_io(path: &[u8], args: &[&[u8]], stdin: i64, stdout: i64) -> i64 {
    spawn_io3(path, args, stdin, stdout, -1)
}

/// For `spawn_io3`'s stderr: the child's fd 2 goes wherever its fd 1 goes.
pub const ERR_TO_OUT: i64 = -2;

/// `spawn_io` plus the child's fd 2: `file_io(fd)`, ERR_TO_OUT, or -1 for
/// the Terminal.
pub fn spawn_io3(path: &[u8], args: &[&[u8]], stdin: i64, stdout: i64, stderr: i64) -> i64 {
    const MOST: usize = 12;
    if args.is_empty() || args.len() > MOST {
        return -22;
    }
    let mut store = [[0u8; 128]; MOST];
    let mut ptrs = [0u64; MOST];
    for (i, a) in args.iter().enumerate() {
        let n = a.len().min(127);
        store[i][..n].copy_from_slice(&a[..n]);
        ptrs[i] = store[i].as_ptr() as u64;
    }
    let err = match stderr {
        ERR_TO_OUT => 0x7f,
        v if v >= FILE_IO => io_byte(v),
        _ => 0,
    };
    let io = io_byte(stdin) | io_byte(stdout) << 8 | err << 16;
    with_c_path(path, |p| syscall4(nr::SPAWN, p, ptrs.as_ptr() as u64, args.len() as u64, io), -36)
}

/// Wait for child `pid` to end: Ok(exit code; -1 if it faulted) or the
/// negative error (-10: not a child of this program).
pub fn wait(pid: i64) -> Result<i32, i64> {
    let mut code = 0i32;
    let r = syscall(nr::WAIT, pid as u64, &mut code as *mut i32 as u64, 0);
    if r < 0 { Err(r) } else { Ok(code) }
}

pub fn close(fd: u64) -> i64 {
    syscall(nr::CLOSE, fd, 0, 0)
}

pub fn seek(fd: u64, offset: i64, whence: u64) -> i64 {
    syscall(nr::SEEK, fd, offset as u64, whence)
}

pub fn chdir(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::CHDIR, p, 0, 0), -36)
}

pub fn getcwd(buf: &mut [u8]) -> Option<&[u8]> {
    let n = syscall(nr::GETCWD, buf.as_mut_ptr() as u64, buf.len() as u64, 0);
    (n >= 0).then(|| &buf[..n as usize])
}

/// List the folder at `path` into `buf`, one name per line, folders ending
/// in `/`; returns the bytes written (whole lines) or a negative error.
pub fn readdir(path: &[u8], buf: &mut [u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::READDIR, p, buf.as_mut_ptr() as u64, buf.len() as u64), -36)
}

/// As `readdir`, each name followed by a tab and its size in bytes.
pub fn list(path: &[u8], buf: &mut [u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::LIST, p, buf.as_mut_ptr() as u64, buf.len() as u64), -36)
}

pub fn mkdir(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::MKDIR, p, 0, 0), -36)
}

/// Delete a file or an empty folder.
pub fn remove(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::REMOVE, p, 0, 0), -36)
}

/// `(free, total)` bytes on the data disk.
pub fn statfs() -> Option<(u64, u64)> {
    let mut out = [0u64; 2];
    (syscall(nr::STATFS, out.as_mut_ptr() as u64, 0, 0) == 0).then(|| (u64::from_le(out[0]), u64::from_le(out[1])))
}

/// Ask the desktop to open the document at `path` in its usual program.
pub fn open_doc(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::OPEN_DOC, p, 0, 0), -36)
}

/// Ask the desktop to use the picture at `path` as its wallpaper.
pub fn wallpaper(path: &[u8]) -> i64 {
    with_c_path(path, |p| syscall(nr::WALLPAPER, p, 0, 0), -36)
}

/// Copy the clipboard into `buf`; returns the clipboard's length, which may
/// be more than `buf` holds.
pub fn clip_get(buf: &mut [u8]) -> i64 {
    syscall(nr::CLIP_GET, buf.as_mut_ptr() as u64, buf.len() as u64, 0)
}

/// Replace the clipboard; returns the bytes kept.
pub fn clip_set(data: &[u8]) -> i64 {
    syscall(nr::CLIP_SET, data.as_ptr() as u64, data.len() as u64, 0)
}

/// Read system report `which` (0-3 the System Monitor tabs, 4 the version)
/// into `buf`; returns the report's length, which may be more than `buf` holds.
pub fn sysinfo(which: u8, buf: &mut [u8]) -> i64 {
    syscall(nr::SYSINFO, u64::from(which), buf.as_mut_ptr() as u64, buf.len() as u64)
}

pub fn getpid() -> i64 {
    syscall(nr::GETPID, 0, 0, 0)
}

pub fn sleep_ms(ms: u64) {
    syscall(nr::SLEEP, ms, 0, 0);
}

/// Seconds since 1970, or 0 when the clock is unknown.
/// The desktop's UTC offset in minutes (Date & Time settings).
pub fn tz_offset() -> i32 {
    syscall(nr::TIME, 1, 0, 0) as i32
}

/// Whether the desktop shows a 12-hour clock.
pub fn hour12() -> bool {
    syscall(nr::TIME, 2, 0, 0) == 1
}

pub fn time() -> i64 {
    syscall(nr::TIME, 0, 0, 0)
}

/// Monotonic milliseconds since boot.
pub fn now_ms() -> u64 {
    syscall(nr::TIME, 3, 0, 0).max(0) as u64
}

/// Byte length of multiboot2 module `name`, or negative errno.
pub fn boot_mod_size(name: &[u8]) -> i64 {
    with_c_path(name, |p| syscall4(nr::BOOT_MOD, p, 0, 0, 0), -36)
}

/// Read bytes from multiboot2 module `name` starting at `offset` into `buf`.
pub fn boot_mod_read(name: &[u8], offset: u64, buf: &mut [u8]) -> i64 {
    with_c_path(name, |p| syscall4(nr::BOOT_MOD, p, offset, buf.as_mut_ptr() as u64, buf.len() as u64), -36)
}

/// Fetch an HTTP/HTTPS URL into `buf`; returns body length or negative errno.
pub fn net_get(url: &[u8], buf: &mut [u8]) -> i64 {
    syscall4(nr::NET_GET, url.as_ptr() as u64, url.len() as u64, buf.as_mut_ptr() as u64, buf.len() as u64)
}

/// Query hardware framebuffer `(width, height, pitch, bpp)` for ring-3 display servers.
pub fn fb_info() -> Option<(u32, u32, u32, u32)> {
    let mut out = [0u32; 4];
    if syscall(nr::FB_INFO, out.as_mut_ptr() as u64, 0, 0) == 0 {
        Some((out[0], out[1], out[2], out[3]))
    } else {
        None
    }
}

/// Blit a horizontal span of 32-bit pixels directly to the hardware framebuffer.
pub fn fb_blit_row(x: u32, y: u32, pixels: &[u32]) -> i64 {
    syscall4(nr::FB_BLIT, x as u64, y as u64, pixels.as_ptr() as u64, pixels.len() as u64)
}

/// Move the end of the heap; returns the new (or unchanged) end.
pub fn brk(to: u64) -> u64 {
    syscall(nr::BRK, to, 0, 0) as u64
}

pub fn exit(code: i32) -> ! {
    syscall(nr::EXIT, code as u64, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

/// What an error number means.
pub fn error(e: i64) -> &'static str {
    match -e {
        2 => "no such file or folder",
        5 => "input/output error",
        9 => "bad file descriptor",
        12 => "out of memory",
        14 => "bad address",
        20 => "not a folder",
        21 => "is a folder",
        22 => "invalid argument",
        24 => "too many open files",
        23 => "too many files open for writing",
        27 => "file too large",
        30 => "read-only file system",
        36 => "name too long",
        10 => "no such child",
        38 => "not implemented",
        _ => "error",
    }
}

/// Bytes as text, for printing.
pub fn text(b: &[u8]) -> &str {
    core::str::from_utf8(b).unwrap_or("(not UTF-8)")
}

pub struct Fd(pub u64);

impl fmt::Write for Fd {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if write_all(self.0, s.as_bytes()) {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

#[macro_export]
macro_rules! print {
    ($($t:tt)*) => {{ use core::fmt::Write as _; let _ = write!($crate::Fd(1), $($t)*); }};
}
#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($t:tt)*) => {{ $crate::print!($($t)*); $crate::print!("\n"); }};
}
#[macro_export]
macro_rules! eprintln {
    ($($t:tt)*) => {{ use core::fmt::Write as _; let _ = write!($crate::Fd(2), $($t)*); let _ = $crate::write(2, b"\n"); }};
}

/// Name the program's `fn(syl::Args) -> i32` as its entry. A library
/// cannot see the program's `main`, so this exports it under the one
/// symbol `syl_start` calls; a wrong signature fails to compile here.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        #[no_mangle]
        fn syl_main(args: $crate::Args) -> i32 {
            let main: fn($crate::Args) -> i32 = $main;
            main(args)
        }
    };
}

extern "Rust" {
    fn syl_main(args: Args) -> i32;
}

/// The command line: args[0] is the program's name.
#[derive(Clone, Copy)]
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}

impl Args {
    pub fn len(&self) -> usize {
        self.argc
    }

    pub fn get(&self, i: usize) -> Option<&'static [u8]> {
        if i >= self.argc {
            return None;
        }
        // SAFETY: the kernel laid out argc NUL-terminated strings.
        unsafe {
            let p = *self.argv.add(i);
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            Some(core::slice::from_raw_parts(p, n))
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &'static [u8]> + '_ {
        (0..self.argc).filter_map(move |i| self.get(i))
    }
}

#[no_mangle]
extern "C" fn syl_start(sp: *const u64) -> ! {
    // SAFETY: the kernel starts us with argc, then argv, at the stack top.
    let args = unsafe { Args { argc: *sp as usize, argv: sp.add(1) as *const *const u8 } };
    // SAFETY: `entry!` defines syl_main with exactly this signature; a
    // program without it fails to link.
    let code = unsafe { syl_main(args) };
    exit(code)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    eprintln!("panic: {}", info.message());
    exit(101)
}

/// Programs are built for x86_64-unknown-linux-gnu (see the Makefile) so
/// that core and our code use SSE. That core expects these from a C
/// library. String instructions, so the compiler cannot turn them back
/// into calls to themselves.
#[no_mangle]
pub unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    core::arch::asm!("rep movsb", inout("rdi") dst => _, inout("rsi") src => _, inout("rcx") n => _, options(nostack, preserves_flags));
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if (dst as usize) <= (src as usize) || (dst as usize) >= (src as usize) + n {
        return memcpy(dst, src, n);
    }
    // Overlapping, destination above: copy backwards.
    core::arch::asm!("std", "rep movsb", "cld", inout("rdi") dst.add(n - 1) => _, inout("rsi") src.add(n - 1) => _, inout("rcx") n => _, options(nostack));
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memset(dst: *mut u8, c: i32, n: usize) -> *mut u8 {
    core::arch::asm!("rep stosb", inout("rdi") dst => _, inout("rcx") n => _, in("al") c as u8, options(nostack, preserves_flags));
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    let mut i = 0;
    while i < n {
        let (x, y) = (core::ptr::read_volatile(a.add(i)), core::ptr::read_volatile(b.add(i)));
        if x != y {
            return i32::from(x) - i32::from(y);
        }
        i += 1;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    memcmp(a, b, n)
}

/// That core also names an unwinding personality routine even with
/// panic=abort; nothing ever calls it.
#[no_mangle]
pub extern "C" fn rust_eh_personality() {}
