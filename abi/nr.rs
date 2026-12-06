//! System call numbers: the one table the kernel (kernel/user/mod.rs) and
//! the program runtime (user/syl.rs) both include, so the two sides cannot
//! disagree. 0-201 follow Linux x86-64; 1000 and up are SyllaslopOS's own.
//!
//! A number is ABI: programs on a data disk kept from an earlier build
//! carry it. Add at the end, never renumber; the host test in
//! kernel/user/mod.rs pins every value.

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
