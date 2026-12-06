//! User mode: programs from the disk run in ring 3, each in its own
//! window of the address space, and talk to the kernel through SYSCALL.
//! See docs/usermode.md for the design.
//!
//! `memory`, `elf` and `slots` are plain code with host tests; `process`
//! holds the parts that touch the CPU and runs only in the kernel.

pub mod elf;
pub mod memory;
pub mod window;
#[cfg(target_os = "none")]
mod process;
// Only `process` calls it, and the host build has no `process`.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod slots;

#[cfg(target_os = "none")]
pub use process::{ap_run, eof, fault, hz, input, interrupt, is_async, kill, kill_owned, launch, list, pump, run, set_async, spawn, spawn_pipeline};

/// The desktop's report writer for SYSINFO (set by the desktop each
/// frame; reports need its services).
pub static mut REPORT: Option<fn(u8, &mut [u8]) -> usize> = None;

/// What `pump` reports to the Terminals.
pub enum Event<'a> {
    /// Program `pid` of Terminal window `owner` wrote `bytes`.
    Output { owner: u8, pid: u32, bytes: &'a [u8] },
    /// Program `pid` ended.
    Ended { owner: u8, pid: u32, name: &'a [u8], outcome: Outcome, message: &'a [u8], background: bool },
}

use crate::console::unix::Path;

/// How a program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    /// Stopped by a fault; `Ran::message` says why.
    Faulted,
}

pub struct Ran {
    pub pid: u32,
    pub outcome: Outcome,
    message: [u8; 128],
    len: usize,
}

impl Ran {
    pub fn message(&self) -> &[u8] {
        &self.message[..self.len]
    }
}

/// System call numbers (the program side is in user/syl.rs).
pub mod nr {
    pub const READ: u64 = 0;
    pub const WRITE: u64 = 1;
    pub const OPEN: u64 = 2;
    pub const CLOSE: u64 = 3;
    pub const SEEK: u64 = 8;
    pub const BRK: u64 = 12;
    pub const YIELD: u64 = 24;
    pub const SLEEP: u64 = 35;
    pub const GETPID: u64 = 39;
    pub const EXIT: u64 = 60;
    pub const GETCWD: u64 = 79;
    pub const CHDIR: u64 = 80;
    pub const TIME: u64 = 201;
    /// Windows for programs (SyllaslopOS's own numbers, past Linux's).
    pub const WIN_CREATE: u64 = 1000;
    pub const WIN_BLIT: u64 = 1001;
    pub const WIN_EVENT: u64 = 1002;
    pub const WIN_CLOSE: u64 = 1003;
    /// Programs starting programs (spawn-style, no fork).
    pub const SPAWN: u64 = 1004;
    pub const WAIT: u64 = 1005;
    pub const KILL: u64 = 1006;
    /// A pipe a program hands to its children (see `spawn_child`).
    pub const PIPE: u64 = 1007;
    /// READDIR(path, buf, len): a folder's entries, one per line, folders
    /// ending in '/'. Returns the bytes written (whole lines only).
    pub const READDIR: u64 = 1008;
    /// WALLPAPER(path): ask the desktop to make that picture the wallpaper.
    pub const WALLPAPER: u64 = 1009;
    /// CLIP_GET(buf, len): the desktop clipboard's text; returns its length
    /// (copied up to len). CLIP_SET(buf, len): replace it.
    pub const CLIP_GET: u64 = 1010;
    pub const CLIP_SET: u64 = 1011;
    /// OPEN_DOC(path): ask the desktop to open a file in its program (as
    /// Files does: pictures in /bin/view, text in /bin/edit, pages in
    /// Wander, WAV in Media).
    pub const OPEN_DOC: u64 = 1012;
    /// MKDIR(path) / REMOVE(path): make a folder; delete a file or an empty
    /// folder.
    pub const MKDIR: u64 = 1013;
    pub const REMOVE: u64 = 1014;
    /// LIST(path, buf, len): as READDIR, each line `name<TAB>size`.
    pub const LIST: u64 = 1015;
    /// STATFS(out): the disk's free and total bytes (two u64).
    pub const STATFS: u64 = 1016;
    /// SYSINFO(which, buf, len): a report as text, one line each, the
    /// first byte of a line its tone (A accent, T text, M muted). 0-3 are
    /// the System Monitor's tabs (sysinfo, cpu, memory, devices), 4 the
    /// version line. Returns the full length (copied up to len).
    pub const SYSINFO: u64 = 1017;
    /// RENAME(old_path, new_path): rename or atomically replace a file.
    pub const RENAME: u64 = 1018;
    /// AUDIO_WRITE(ptr, bytes): queue 48 kHz 16-bit stereo PCM frames (multiple of 4096 B), or (0, 0) to stop.
    pub const AUDIO_WRITE: u64 = 1019;
    /// BOOT_MOD(name_ptr, offset, buf_ptr, len): query size (buf=0,len=0) or read bytes from a multiboot2 module.
    pub const BOOT_MOD: u64 = 1020;
    /// NET_GET(url_ptr, url_len, buf_ptr, buf_len): HTTP/HTTPS GET into buf; returns body bytes or -errno.
    pub const NET_GET: u64 = 1021;
    /// FB_INFO(out_ptr): write [width, height, pitch, bpp] as four u32s.
    pub const FB_INFO: u64 = 1022;
    /// FB_BLIT(x, y, px_ptr, count): blit a horizontal span of 32-bit pixels directly to the framebuffer.
    pub const FB_BLIT: u64 = 1023;
}

/// Error numbers, returned negated.
pub mod errno {
    pub const ENOENT: i64 = 2;
    pub const EAGAIN: i64 = 11;
    pub const EEXIST: i64 = 17;
    pub const EIO: i64 = 5;
    pub const EBADF: i64 = 9;
    pub const ENOMEM: i64 = 12;
    pub const EFAULT: i64 = 14;
    pub const ENOTDIR: i64 = 20;
    pub const EISDIR: i64 = 21;
    pub const EINVAL: i64 = 22;
    pub const ECHILD: i64 = 10;
    pub const EMFILE: i64 = 24;
    pub const EROFS: i64 = 30;
    pub const ENAMETOOLONG: i64 = 36;
    pub const ENOSYS: i64 = 38;
    pub const ENFILE: i64 = 23;
    pub const EFBIG: i64 = 27;
}

#[cfg(not(target_os = "none"))]
mod host {
    use super::{Event, Path};
    pub fn is_async() -> bool {
        false
    }
    pub fn set_async() {}
    pub fn spawn(_: Path, _: &Path, _: &[&[u8]], _: u8, _: bool) -> Result<u32, &'static str> {
        Err("programs run only inside SyllaslopOS")
    }
    pub fn launch(_: &Path, _: &[&[u8]]) -> Result<u32, &'static str> {
        Err("programs run only inside SyllaslopOS")
    }
    pub fn spawn_pipeline(_: Path, _: &[(Path, &[&[u8]])], _: u8, _: bool) -> Result<u32, &'static str> {
        Err("programs run only inside SyllaslopOS")
    }
    pub fn pump(_: u64, _: &mut dyn FnMut(Event<'_>)) {}
    pub fn input(_: u32, _: &[u8]) {}
    pub fn eof(_: u32) {}
    pub fn kill(_: u32) -> bool {
        false
    }
    pub fn kill_owned(_: u8) {}
    pub fn interrupt(_: u32) -> bool {
        false
    }
    pub fn list(_: &mut dyn FnMut(u32, char, u64, &[u8], u8)) {}
    pub fn hz() -> u32 {
        250
    }
}
#[cfg(not(target_os = "none"))]
pub use host::*;

/// Programs only run inside SyllaslopOS.
#[cfg(not(target_os = "none"))]
pub fn run(
    _cwd: Path,
    _program: &Path,
    _args: &[&[u8]],
    _stdin: &[u8],
    _sink: &mut dyn FnMut(&[u8]),
) -> Result<Ran, &'static str> {
    Err("programs run only inside SyllaslopOS")
}
