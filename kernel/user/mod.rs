//! User mode: programs from the disk run in ring 3, each in its own
//! window of the address space, and talk to the kernel through SYSCALL.
//! See docs/usermode.md for the design.
//!
//! `memory` and `elf` are plain code with host tests; `process` holds the
//! parts that touch the CPU and runs only in the kernel.

pub mod elf;
pub mod memory;
#[cfg(target_os = "none")]
mod process;

#[cfg(target_os = "none")]
pub use process::{fault, run};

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
}

/// Error numbers, returned negated.
pub mod errno {
    pub const ENOENT: i64 = 2;
    pub const EIO: i64 = 5;
    pub const EBADF: i64 = 9;
    pub const ENOMEM: i64 = 12;
    pub const EFAULT: i64 = 14;
    pub const ENOTDIR: i64 = 20;
    pub const EISDIR: i64 = 21;
    pub const EINVAL: i64 = 22;
    pub const EMFILE: i64 = 24;
    pub const EROFS: i64 = 30;
    pub const ENAMETOOLONG: i64 = 36;
    pub const ENOSYS: i64 = 38;
}

/// Programs only run inside SyllaslopOS.
#[cfg(not(target_os = "none"))]
pub fn run(
    _cwd: Path,
    _program: &Path,
    _args: &[&[u8]],
    _sink: &mut dyn FnMut(&[u8]),
) -> Result<Ran, &'static str> {
    Err("programs run only inside SyllaslopOS")
}
