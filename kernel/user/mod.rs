//! User mode: programs from the disk run in ring 3, each in its own
//! window of the address space, and talk to the kernel through SYSCALL.
//! See docs/usermode.md for the design.
//!
//! `memory` and `elf` are plain code with host tests; `process` holds the
//! parts that touch the CPU and runs only in the kernel.

pub mod elf;
pub mod memory;
pub mod window;
#[cfg(target_os = "none")]
mod process;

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

/// System call numbers, shared with the program runtime (user/syl.rs).
#[path = "../../abi/nr.rs"]
pub mod nr;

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

#[cfg(test)]
mod tests {
    use super::nr;

    /// Every number, written out a second time on purpose: abi/nr.rs is the
    /// one table kernel and programs compile, and this is the record of what
    /// it must keep saying. A renumbering fails here, not in a guest.
    const PINNED: [(&str, u64, u64); 37] = [
        ("READ", nr::READ, 0),
        ("WRITE", nr::WRITE, 1),
        ("OPEN", nr::OPEN, 2),
        ("CLOSE", nr::CLOSE, 3),
        ("SEEK", nr::SEEK, 8),
        ("BRK", nr::BRK, 12),
        ("YIELD", nr::YIELD, 24),
        ("SLEEP", nr::SLEEP, 35),
        ("GETPID", nr::GETPID, 39),
        ("EXIT", nr::EXIT, 60),
        ("GETCWD", nr::GETCWD, 79),
        ("CHDIR", nr::CHDIR, 80),
        ("TIME", nr::TIME, 201),
        ("WIN_CREATE", nr::WIN_CREATE, 1000),
        ("WIN_BLIT", nr::WIN_BLIT, 1001),
        ("WIN_EVENT", nr::WIN_EVENT, 1002),
        ("WIN_CLOSE", nr::WIN_CLOSE, 1003),
        ("SPAWN", nr::SPAWN, 1004),
        ("WAIT", nr::WAIT, 1005),
        ("KILL", nr::KILL, 1006),
        ("PIPE", nr::PIPE, 1007),
        ("READDIR", nr::READDIR, 1008),
        ("WALLPAPER", nr::WALLPAPER, 1009),
        ("CLIP_GET", nr::CLIP_GET, 1010),
        ("CLIP_SET", nr::CLIP_SET, 1011),
        ("OPEN_DOC", nr::OPEN_DOC, 1012),
        ("MKDIR", nr::MKDIR, 1013),
        ("REMOVE", nr::REMOVE, 1014),
        ("LIST", nr::LIST, 1015),
        ("STATFS", nr::STATFS, 1016),
        ("SYSINFO", nr::SYSINFO, 1017),
        ("RENAME", nr::RENAME, 1018),
        ("AUDIO_WRITE", nr::AUDIO_WRITE, 1019),
        ("BOOT_MOD", nr::BOOT_MOD, 1020),
        ("NET_GET", nr::NET_GET, 1021),
        ("FB_INFO", nr::FB_INFO, 1022),
        ("FB_BLIT", nr::FB_BLIT, 1023),
    ];

    #[test]
    fn syscall_numbers_keep_their_values() {
        for (name, now, pinned) in PINNED {
            assert_eq!(now, pinned, "{name} was renumbered");
        }
    }

    #[test]
    fn syscall_numbers_are_distinct() {
        for (i, a) in PINNED.iter().enumerate() {
            for b in &PINNED[i + 1..] {
                assert_ne!(a.1, b.1, "{} and {} share a number", a.0, b.0);
            }
        }
    }

    /// A constant added to abi/nr.rs without a row above would go unpinned.
    #[test]
    fn every_number_in_the_table_is_pinned() {
        let table = include_str!("../../abi/nr.rs");
        let declared = table.lines().filter(|l| l.starts_with("pub const ")).count();
        assert_eq!(declared, PINNED.len());
        for (name, _, value) in PINNED {
            let mut line = [0u8; 64];
            let text = format_line(&mut line, name, value);
            assert!(table.lines().any(|l| l == text), "{name} is missing from abi/nr.rs");
        }
    }

    fn format_line<'a>(buffer: &'a mut [u8; 64], name: &str, value: u64) -> &'a str {
        use core::fmt::Write;
        struct Cursor<'b>(&'b mut [u8], usize);
        impl Write for Cursor<'_> {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                let end = self.1 + s.len();
                self.0.get_mut(self.1..end).ok_or(core::fmt::Error)?.copy_from_slice(s.as_bytes());
                self.1 = end;
                Ok(())
            }
        }
        let mut cursor = Cursor(buffer, 0);
        write!(cursor, "pub const {name}: u64 = {value};").expect("the line fits");
        let len = cursor.1;
        core::str::from_utf8(&buffer[..len]).expect("ASCII")
    }
}
