//! Unix-style tools for the console: pwd, cd, ls, cat, head, tail, wc,
//! grep, cp, mv, rm, rmdir, mkdir, touch, cmp, stat, df, find, hexdump,
//! uname, whoami and hostname. They work on the FAT32 volume through
//! `storage::with_fs`, relative to the console's working folder.
//!
//! Arguments split on spaces; "double" or 'single' quotes keep a name
//! with spaces together. There are no pipes or redirection yet.

use core::fmt::{self, Write as _};

use super::commands::Services;
use super::state::{Change, Console, Tone};
use crate::storage::{self, Entry, Error, Volume};

pub const PATH_MAX: usize = 160;
const ARGS: usize = 12;
/// Characters per console line.
const WIDTH: usize = 96;
/// Longest line the text tools see in one piece.
const LONG: usize = 1024;
/// Largest file `cp` and `mv` can copy.
#[cfg(target_os = "none")]
const COPY_MAX: usize = 4 << 20;
#[cfg(not(target_os = "none"))]
const COPY_MAX: usize = 1 << 20;

/// An absolute, normalised path such as `/Music/song.wav`.
#[derive(Clone, Copy)]
pub struct Path {
    buf: [u8; PATH_MAX],
    len: usize,
}

impl Path {
    pub const ROOT: Self = {
        let mut buf = [0u8; PATH_MAX];
        buf[0] = b'/';
        Self { buf, len: 1 }
    };

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    fn push(&mut self, part: &[u8]) -> bool {
        let slash = usize::from(self.len > 1);
        if self.len + slash + part.len() > PATH_MAX {
            return false;
        }
        if slash == 1 {
            self.buf[self.len] = b'/';
            self.len += 1;
        }
        self.buf[self.len..self.len + part.len()].copy_from_slice(part);
        self.len += part.len();
        true
    }

    fn pop(&mut self) {
        self.len = storage::parent(self.bytes()).len();
    }

    /// The last part (empty for the root).
    pub fn name(&self) -> &[u8] {
        let b = self.bytes();
        match b.iter().rposition(|&c| c == b'/') {
            Some(i) => &b[i + 1..],
            None => b,
        }
    }

    fn parent(&self) -> Self {
        let mut p = *self;
        p.pop();
        p
    }
}

/// `arg` taken relative to `cwd`, with `.` and `..` resolved.
pub fn resolve(cwd: &Path, arg: &[u8]) -> Option<Path> {
    let mut p = if arg.first() == Some(&b'/') { Path::ROOT } else { *cwd };
    for part in arg.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
        match part {
            b"." => {}
            b".." => p.pop(),
            _ => {
                if !p.push(part) {
                    return None;
                }
            }
        }
    }
    Some(p)
}

/// Follow `path` from the root, returning it with each name spelled as
/// on disk (FAT names ignore case) and the entry it names.
fn canonical(fs: &mut Volume, path: &Path) -> Result<(Path, Entry), Error> {
    let mut out = Path::ROOT;
    let mut entry = fs.root_entry();
    for part in path.bytes().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
        if !entry.dir {
            return Err(Error::NotADirectory);
        }
        entry = fs.find(entry.cluster, part)?;
        if !out.push(entry.name()) {
            return Err(Error::BadName);
        }
    }
    Ok((out, entry))
}

/// Bytes shown as console text: tabs become spaces, other control and
/// non-ASCII bytes become `?`.
pub struct Text<'a>(pub &'a [u8]);

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &b in self.0 {
            f.write_char(match b {
                b'\t' => ' ',
                0x20..=0x7e => b as char,
                _ => '?',
            })?;
        }
        Ok(())
    }
}

/// Split on spaces, keeping quoted text together.
fn split(text: &str) -> Result<([&str; ARGS], usize), &'static str> {
    let mut out = [""; ARGS];
    let mut n = 0;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b' ' {
            i += 1;
            continue;
        }
        let (start, end, next) = if b[i] == b'"' || b[i] == b'\'' {
            let q = b[i];
            let Some(len) = b[i + 1..].iter().position(|&c| c == q) else {
                return Err("A quote is not closed.");
            };
            (i + 1, i + 1 + len, i + 2 + len)
        } else {
            let len = b[i..].iter().position(|&c| c == b' ').unwrap_or(b.len() - i);
            (i, i + len, i + len)
        };
        if n == ARGS {
            return Err("Too many arguments.");
        }
        out[n] = &text[start..end];
        n += 1;
        i = next;
    }
    Ok((out, n))
}

struct Parsed<'a> {
    set: u32,
    number: Option<usize>,
    operands: [&'a str; ARGS],
    len: usize,
}

impl<'a> Parsed<'a> {
    fn has(&self, flag: u8) -> bool {
        self.set & (1 << (flag - b'a')) != 0
    }

    fn ops(&self) -> &[&'a str] {
        &self.operands[..self.len]
    }
}

/// Options (single letters from `known`) come before the operands. With
/// `numeric`, `-n N` and `-N` set a count.
fn parse<'a>(
    c: &mut Console,
    text: &'a str,
    known: &[u8],
    numeric: bool,
    usage: &str,
) -> Option<Parsed<'a>> {
    let (words, n) = match split(text) {
        Ok(v) => v,
        Err(problem) => {
            c.log(Tone::Error, format_args!("{problem}"));
            return None;
        }
    };
    let mut p = Parsed { set: 0, number: None, operands: [""; ARGS], len: 0 };
    let mut options = true;
    let mut i = 0;
    while i < n {
        let w = words[i];
        i += 1;
        if options && w == "--" {
            options = false;
            continue;
        }
        if options && w.len() > 1 && w.starts_with('-') {
            let body = &w[1..];
            if numeric && body.bytes().all(|b| b.is_ascii_digit()) {
                p.number = body.parse().ok();
                continue;
            }
            for f in body.bytes() {
                if !f.is_ascii_lowercase() || !known.contains(&f) {
                    c.log(Tone::Error, format_args!("Unknown option {w}. Usage: {usage}"));
                    return None;
                }
                p.set |= 1 << (f - b'a');
                if numeric && f == b'n' {
                    let Some(v) = words[..n].get(i).and_then(|v| v.parse().ok()) else {
                        c.log(Tone::Error, format_args!("-n needs a number. Usage: {usage}"));
                        return None;
                    };
                    p.number = Some(v);
                    i += 1;
                }
            }
            continue;
        }
        options = false;
        p.operands[p.len] = w;
        p.len += 1;
    }
    Some(p)
}

fn usage(c: &mut Console, usage: &str) -> Change {
    c.log(Tone::Error, format_args!("Usage: {usage}"));
    Change::Report
}

fn no_disk(c: &mut Console) -> Change {
    c.log(Tone::Error, format_args!("No disk is mounted."));
    Change::Report
}

fn fail(c: &mut Console, what: &str, e: Error) {
    c.log(Tone::Error, format_args!("{what}: {}", e.message()));
}

fn too_long(c: &mut Console, what: &str) {
    c.log(Tone::Error, format_args!("{what}: the path is too long."));
}

/// Calls `each` with every line of the file, without its line ending; a
/// line longer than `LONG` bytes arrives in pieces. Stops when `each`
/// returns false.
fn lines(fs: &mut Volume, e: &Entry, each: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
    let mut chunk = [0u8; 512];
    let mut line = [0u8; LONG];
    let mut n = 0;
    let mut offset = 0u32;
    loop {
        let got = fs.read(e, offset, &mut chunk)?;
        if got == 0 {
            break;
        }
        offset += got as u32;
        for &b in &chunk[..got] {
            match b {
                b'\n' => {
                    if !each(&line[..n]) {
                        return Ok(());
                    }
                    n = 0;
                }
                b'\r' => {}
                _ => {
                    if n == LONG {
                        if !each(&line[..n]) {
                            return Ok(());
                        }
                        n = 0;
                    }
                    line[n] = b;
                    n += 1;
                }
            }
        }
    }
    if n > 0 {
        each(&line[..n]);
    }
    Ok(())
}

fn binary(fs: &mut Volume, e: &Entry) -> Result<bool, Error> {
    let mut b = [0u8; 512];
    let n = fs.read(e, 0, &mut b)?;
    Ok(b[..n].contains(&0))
}

/// Show a line, wrapped at the console width.
fn show(c: &mut Console, tone: Tone, line: &[u8]) {
    if line.is_empty() {
        c.log(tone, format_args!(""));
    }
    for piece in line.chunks(WIDTH) {
        c.log(tone, format_args!("{}", Text(piece)));
    }
}

/// Open each operand as a file for the text tools, reporting problems.
fn with_file(
    c: &mut Console,
    arg: &str,
    run: &mut dyn FnMut(&mut Console, &mut Volume, &Entry) -> Result<(), Error>,
) -> bool {
    let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
        too_long(c, arg);
        return true;
    };
    let done = storage::with_fs(|fs| match canonical(fs, &path) {
        Err(e) => Err(e),
        Ok((_, e)) if e.dir => Err(Error::NotADirectory),
        Ok((_, e)) => run(c, fs, &e),
    });
    match done {
        None => {
            no_disk(c);
            false
        }
        Some(Err(Error::NotADirectory)) => {
            c.log(Tone::Error, format_args!("{arg}: is a folder or not a file."));
            true
        }
        Some(Err(e)) => {
            fail(c, arg, e);
            true
        }
        Some(Ok(())) => true,
    }
}

pub fn pwd(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "pwd");
    }
    let cwd = c.cwd;
    c.log(Tone::Text, format_args!("{}", Text(cwd.bytes())));
    Change::Report
}

pub fn cd(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "cd [folder]") else {
        return Change::Report;
    };
    if p.len > 1 {
        return usage(c, "cd [folder]");
    }
    let arg = p.ops().first().copied().unwrap_or("/");
    let Some(target) = resolve(&c.cwd, arg.as_bytes()) else {
        too_long(c, arg);
        return Change::Report;
    };
    match storage::with_fs(|fs| canonical(fs, &target)) {
        None => no_disk(c),
        Some(Err(e)) => {
            fail(c, arg, e);
            Change::Report
        }
        Some(Ok((_, e))) if !e.dir => {
            c.log(Tone::Error, format_args!("{arg}: not a folder."));
            Change::Report
        }
        Some(Ok((path, _))) => {
            c.cwd = path;
            Change::Report
        }
    }
}

fn human(bytes: u64, out: &mut impl fmt::Write) -> fmt::Result {
    if bytes < 1024 {
        write!(out, "{bytes} B")
    } else if bytes < 1024 * 1024 {
        write!(out, "{}.{} KiB", bytes / 1024, bytes % 1024 * 10 / 1024)
    } else {
        let mib = bytes * 10 / (1024 * 1024);
        write!(out, "{}.{} MiB", mib / 10, mib % 10)
    }
}

/// A line being packed with short `ls` names.
struct Row {
    buf: [u8; WIDTH],
    len: usize,
}

impl Row {
    fn add(&mut self, c: &mut Console, name: &[u8], dir: bool) {
        let need = name.len() + usize::from(dir) + if self.len > 0 { 2 } else { 0 };
        if self.len > 0 && self.len + need > WIDTH {
            self.flush(c);
        }
        if self.len > 0 {
            self.put(b"  ");
        }
        self.put(name);
        if dir {
            self.put(b"/");
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len < WIDTH {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
    }

    fn flush(&mut self, c: &mut Console) {
        if self.len > 0 {
            c.log(Tone::Text, format_args!("{}", Text(&self.buf[..self.len])));
            self.len = 0;
        }
    }
}

fn long_entry(c: &mut Console, e: &Entry) {
    if e.dir {
        c.log(Tone::Accent, format_args!("d {:>10}  {}/", "-", Text(e.name())));
    } else {
        c.log(Tone::Text, format_args!("- {:>10}  {}", e.size, Text(e.name())));
    }
}

pub fn ls(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "ls [-l] [path ...]";
    let Some(p) = parse(c, args, b"l", false, USAGE) else {
        return Change::Report;
    };
    let long = p.has(b'l');
    let many = p.len > 1;
    let ops = p.ops();
    let count = ops.len().max(1);
    for i in 0..count {
        let arg = ops.get(i).copied().unwrap_or(".");
        let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
            too_long(c, arg);
            continue;
        };
        let done = storage::with_fs(|fs| -> Result<(), Error> {
            let (path, e) = canonical(fs, &path)?;
            if !e.dir {
                if long {
                    long_entry(c, &e);
                } else {
                    c.log(Tone::Text, format_args!("{}", Text(e.name())));
                }
                return Ok(());
            }
            if many {
                c.log(Tone::Accent, format_args!("{}:", Text(path.bytes())));
            }
            let mut total = 0usize;
            fs.walk(e.cluster, &mut |_| {
                total += 1;
                true
            })?;
            let mut items = [e; 64];
            let n = fs.list(e.cluster, &mut items)?;
            let mut row = Row { buf: [0; WIDTH], len: 0 };
            for item in &items[..n] {
                if long {
                    long_entry(c, item);
                } else {
                    row.add(c, item.name(), item.dir);
                }
            }
            row.flush(c);
            if n == 0 {
                c.log(Tone::Muted, format_args!("(empty folder)"));
            } else if total > n {
                c.log(Tone::Muted, format_args!("... and {} more", total - n));
            }
            Ok(())
        });
        match done {
            None => return no_disk(c),
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(())) => {}
        }
    }
    Change::Report
}

pub fn cat(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"n", false, "cat [-n] file ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "cat [-n] file ...");
    }
    let number = p.has(b'n');
    for &arg in p.ops() {
        let ok = with_file(c, arg, &mut |c, fs, e| {
            if binary(fs, e)? {
                c.log(Tone::Muted, format_args!("{arg}: a binary file ({} bytes); try hexdump.", e.size));
                return Ok(());
            }
            let mut i = 0usize;
            lines(fs, e, &mut |line| {
                i += 1;
                if number {
                    let mut buf = [0u8; WIDTH];
                    let mut w = Fill { buf: &mut buf, len: 0 };
                    let _ = write!(w, "{i:>5}  {}", Text(line));
                    let n = w.len;
                    show(c, Tone::Text, &buf[..n]);
                } else {
                    show(c, Tone::Text, line);
                }
                true
            })
        });
        if !ok {
            break;
        }
    }
    Change::Report
}

/// A `fmt::Write` into a byte buffer that drops what does not fit.
struct Fill<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl fmt::Write for Fill<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            }
        }
        Ok(())
    }
}

pub fn head(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "head [-n lines] file ...";
    let Some(p) = parse(c, args, b"n", true, USAGE) else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, USAGE);
    }
    let want = p.number.unwrap_or(10);
    let many = p.len > 1;
    for &arg in p.ops() {
        if many {
            c.log(Tone::Accent, format_args!("==> {arg} <=="));
        }
        let ok = with_file(c, arg, &mut |c, fs, e| {
            let mut left = want;
            if left == 0 {
                return Ok(());
            }
            lines(fs, e, &mut |line| {
                show(c, Tone::Text, line);
                left -= 1;
                left > 0
            })
        });
        if !ok {
            break;
        }
    }
    Change::Report
}

pub fn tail(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "tail [-n lines] file";
    const KEEP: usize = 48;
    const SAVE: usize = 2 * WIDTH;
    let Some(p) = parse(c, args, b"n", true, USAGE) else {
        return Change::Report;
    };
    if p.len != 1 {
        return usage(c, USAGE);
    }
    let want = p.number.unwrap_or(10);
    if want > KEEP {
        c.log(Tone::Muted, format_args!("Showing the last {KEEP} lines (the console keeps {KEEP})."));
    }
    let want = want.min(KEEP);
    let arg = p.ops()[0];
    with_file(c, arg, &mut |c, fs, e| {
        let mut ring = [([0u8; SAVE], 0usize); KEEP];
        let mut seen = 0usize;
        lines(fs, e, &mut |line| {
            let slot = &mut ring[seen % KEEP];
            let n = line.len().min(SAVE);
            slot.0[..n].copy_from_slice(&line[..n]);
            slot.1 = n;
            seen += 1;
            true
        })?;
        let first = seen.saturating_sub(want);
        for i in first..seen {
            let (buf, n) = ring[i % KEEP];
            show(c, Tone::Text, &buf[..n]);
        }
        Ok(())
    });
    Change::Report
}

pub fn wc(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "wc file ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "wc file ...");
    }
    let mut sum = (0u64, 0u64, 0u64);
    for &arg in p.ops() {
        let ok = with_file(c, arg, &mut |c, fs, e| {
            let (mut l, mut w, mut inside) = (0u64, 0u64, false);
            let mut chunk = [0u8; 512];
            let mut offset = 0u32;
            loop {
                let got = fs.read(e, offset, &mut chunk)?;
                if got == 0 {
                    break;
                }
                offset += got as u32;
                for &b in &chunk[..got] {
                    if b == b'\n' {
                        l += 1;
                    }
                    let space = b.is_ascii_whitespace();
                    if !space && !inside {
                        w += 1;
                    }
                    inside = !space;
                }
            }
            sum = (sum.0 + l, sum.1 + w, sum.2 + e.size as u64);
            c.log(Tone::Text, format_args!("{l:>7} {w:>7} {:>7} {arg}", e.size));
            Ok(())
        });
        if !ok {
            return Change::Report;
        }
    }
    if p.len > 1 {
        c.log(Tone::Text, format_args!("{:>7} {:>7} {:>7} total", sum.0, sum.1, sum.2));
    }
    Change::Report
}

fn contains(hay: &[u8], needle: &[u8], fold: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    hay.windows(needle.len())
        .any(|w| if fold { w.eq_ignore_ascii_case(needle) } else { w == needle })
}

pub fn grep(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "grep [-i] [-v] [-n] [-c] text file ...";
    let Some(p) = parse(c, args, b"ivnc", false, USAGE) else {
        return Change::Report;
    };
    if p.len < 2 {
        return usage(c, USAGE);
    }
    let (fold, invert, number, count) = (p.has(b'i'), p.has(b'v'), p.has(b'n'), p.has(b'c'));
    let needle = p.ops()[0].as_bytes();
    let many = p.len > 2;
    for &arg in &p.ops()[1..] {
        let ok = with_file(c, arg, &mut |c, fs, e| {
            let mut i = 0usize;
            let mut hits = 0usize;
            lines(fs, e, &mut |line| {
                i += 1;
                if contains(line, needle, fold) != invert {
                    hits += 1;
                    if !count {
                        let mut buf = [0u8; LONG + 128];
                        let mut w = Fill { buf: &mut buf, len: 0 };
                        if many {
                            let _ = write!(w, "{arg}:");
                        }
                        if number {
                            let _ = write!(w, "{i}:");
                        }
                        let _ = write!(w, "{}", Text(line));
                        let n = w.len;
                        show(c, Tone::Text, &buf[..n]);
                    }
                }
                true
            })?;
            if count {
                if many {
                    c.log(Tone::Text, format_args!("{arg}:{hits}"));
                } else {
                    c.log(Tone::Text, format_args!("{hits}"));
                }
            }
            Ok(())
        });
        if !ok {
            break;
        }
    }
    Change::Report
}

#[cfg(target_os = "none")]
fn with_buffer<T>(f: impl FnOnce(Option<&mut [u8]>) -> T) -> T {
    static mut BUF: (usize, usize) = (0, 0);
    // SAFETY: the kernel runs on one CPU and a command never re-enters
    // another, so this is the only reference to the slot.
    let slot = unsafe { &mut *core::ptr::addr_of_mut!(BUF) };
    if slot.0 == 0 {
        if let Some(s) = crate::arena::ram().slice::<u8>(COPY_MAX) {
            *slot = (s.as_mut_ptr() as usize, s.len());
        }
    }
    if slot.0 == 0 {
        return f(None);
    }
    // SAFETY: carved from the arena once, never freed, used only here.
    f(Some(unsafe { core::slice::from_raw_parts_mut(slot.0 as *mut u8, slot.1) }))
}

#[cfg(not(target_os = "none"))]
fn with_buffer<T>(f: impl FnOnce(Option<&mut [u8]>) -> T) -> T {
    let mut v = std::vec![0u8; COPY_MAX];
    f(Some(&mut v))
}

enum Moved {
    Done,
    Folder,
    Same,
    TooBig(u32),
    NoMemory,
}

/// Copy the file `from` to `to` (a folder, or a new or existing file),
/// then delete `from` when `remove` is set.
fn copy(fs: &mut Volume, from: &Path, to: &Path, remove: bool) -> Result<Moved, Error> {
    let (from, src) = canonical(fs, from)?;
    if src.dir {
        return Ok(Moved::Folder);
    }
    let (dir, name) = match canonical(fs, to) {
        Ok((path, e)) if e.dir => {
            let mut target = path;
            if !target.push(src.name()) {
                return Err(Error::BadName);
            }
            (e, target)
        }
        Ok((path, _)) => (canonical(fs, &path.parent())?.1, path),
        Err(Error::NotFound) => {
            let (_, parent) = canonical(fs, &to.parent())?;
            if !parent.dir {
                return Err(Error::NotADirectory);
            }
            (parent, *to)
        }
        Err(e) => return Err(e),
    };
    if name.bytes().eq_ignore_ascii_case(from.bytes()) {
        return Ok(Moved::Same);
    }
    if src.size as usize > COPY_MAX {
        return Ok(Moved::TooBig(src.size));
    }
    with_buffer(|buf| {
        let Some(buf) = buf else {
            return Ok(Moved::NoMemory);
        };
        let n = fs.read(&src, 0, &mut buf[..src.size as usize])?;
        fs.write_file(dir.cluster, name.name(), &buf[..n])?;
        if remove {
            fs.remove(&src)?;
        }
        Ok(Moved::Done)
    })
}

fn copy_command(c: &mut Console, args: &str, remove: bool) -> Change {
    let u = if remove { "mv file destination" } else { "cp file destination" };
    let Some(p) = parse(c, args, b"", false, u) else {
        return Change::Report;
    };
    if p.len != 2 {
        return usage(c, u);
    }
    let (a, b) = (p.ops()[0], p.ops()[1]);
    let (Some(from), Some(to)) = (resolve(&c.cwd, a.as_bytes()), resolve(&c.cwd, b.as_bytes()))
    else {
        too_long(c, a);
        return Change::Report;
    };
    match storage::with_fs(|fs| copy(fs, &from, &to, remove)) {
        None => return no_disk(c),
        Some(Err(e)) => fail(c, a, e),
        Some(Ok(Moved::Done)) => {}
        Some(Ok(Moved::Folder)) => {
            c.log(Tone::Error, format_args!("{a}: is a folder; only files can be copied or moved."));
        }
        Some(Ok(Moved::Same)) => c.log(Tone::Error, format_args!("{a} and {b} are the same file.")),
        Some(Ok(Moved::TooBig(size))) => c.log(
            Tone::Error,
            format_args!("{a}: {size} bytes is more than the {} MiB copy limit.", COPY_MAX >> 20),
        ),
        Some(Ok(Moved::NoMemory)) => c.log(Tone::Error, format_args!("Not enough memory to copy.")),
    }
    Change::Report
}

pub fn cp(c: &mut Console, _: &Services, args: &str) -> Change {
    copy_command(c, args, false)
}

pub fn mv(c: &mut Console, _: &Services, args: &str) -> Change {
    copy_command(c, args, true)
}

/// Run `each` on every operand's entry; `each` returns the problem to
/// report, if any.
fn each_entry(
    c: &mut Console,
    p: &Parsed<'_>,
    each: &mut dyn FnMut(&mut Volume, &Path, Entry) -> Result<(), Error>,
    folder_problem: &str,
    want_dir: bool,
) -> Change {
    for &arg in p.ops() {
        let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
            too_long(c, arg);
            continue;
        };
        let done = storage::with_fs(|fs| {
            let (path, e) = canonical(fs, &path)?;
            if path.len == 1 {
                return Err(Error::BadName);
            }
            if e.dir != want_dir {
                return Ok(false);
            }
            each(fs, &path, e).map(|_| true)
        });
        match done {
            None => return no_disk(c),
            Some(Err(Error::BadName)) => c.log(Tone::Error, format_args!("{arg}: the top folder cannot be removed.")),
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(false)) => c.log(Tone::Error, format_args!("{arg}: {folder_problem}")),
            Some(Ok(true)) => {}
        }
    }
    Change::Report
}

pub fn rm(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "rm file ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "rm file ...");
    }
    each_entry(c, &p, &mut |fs, _, e| fs.remove(&e), "is a folder; use rmdir.", false)
}

pub fn rmdir(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "rmdir folder ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "rmdir folder ...");
    }
    each_entry(c, &p, &mut |fs, _, e| fs.remove(&e), "is a file; use rm.", true)
}

pub fn mkdir(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "mkdir [-p] folder ...";
    let Some(p) = parse(c, args, b"p", false, USAGE) else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, USAGE);
    }
    let parents = p.has(b'p');
    for &arg in p.ops() {
        let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
            too_long(c, arg);
            continue;
        };
        let done = storage::with_fs(|fs| -> Result<(), Error> {
            if parents {
                let mut dir = fs.root_entry();
                for part in path.bytes().split(|&b| b == b'/').filter(|p| !p.is_empty()) {
                    dir = match fs.find(dir.cluster, part) {
                        Ok(e) if e.dir => e,
                        Ok(_) => return Err(Error::Exists),
                        Err(Error::NotFound) => fs.mkdir(dir.cluster, part)?,
                        Err(e) => return Err(e),
                    };
                }
                return Ok(());
            }
            let (_, parent) = canonical(fs, &path.parent())?;
            if !parent.dir {
                return Err(Error::NotADirectory);
            }
            fs.mkdir(parent.cluster, path.name()).map(|_| ())
        });
        match done {
            None => return no_disk(c),
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(())) => {}
        }
    }
    Change::Report
}

pub fn touch(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "touch file ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "touch file ...");
    }
    for &arg in p.ops() {
        let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
            too_long(c, arg);
            continue;
        };
        let done = storage::with_fs(|fs| match canonical(fs, &path) {
            Ok(_) => Ok(()),
            Err(Error::NotFound) => {
                let (_, parent) = canonical(fs, &path.parent())?;
                if !parent.dir {
                    return Err(Error::NotADirectory);
                }
                fs.write_file(parent.cluster, path.name(), b"").map(|_| ())
            }
            Err(e) => Err(e),
        });
        match done {
            None => return no_disk(c),
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(())) => {}
        }
    }
    Change::Report
}

pub fn cmp(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "cmp file1 file2") else {
        return Change::Report;
    };
    if p.len != 2 {
        return usage(c, "cmp file1 file2");
    }
    let (a, b) = (p.ops()[0], p.ops()[1]);
    let (Some(pa), Some(pb)) = (resolve(&c.cwd, a.as_bytes()), resolve(&c.cwd, b.as_bytes())) else {
        too_long(c, a);
        return Change::Report;
    };
    // (byte, line) of the first difference, and which file ended first.
    let done = storage::with_fs(|fs| -> Result<Option<(u64, u64, u8)>, (u8, Error)> {
        let (_, ea) = canonical(fs, &pa).map_err(|e| (0, e))?;
        let (_, eb) = canonical(fs, &pb).map_err(|e| (1, e))?;
        if ea.dir {
            return Err((0, Error::NotADirectory));
        }
        if eb.dir {
            return Err((1, Error::NotADirectory));
        }
        let (mut x, mut y) = ([0u8; 512], [0u8; 512]);
        let mut offset = 0u32;
        let mut line = 1u64;
        loop {
            let n = fs.read(&ea, offset, &mut x).map_err(|e| (0, e))?;
            let m = fs.read(&eb, offset, &mut y).map_err(|e| (1, e))?;
            for i in 0..n.min(m) {
                if x[i] != y[i] {
                    return Ok(Some((offset as u64 + i as u64 + 1, line, 2)));
                }
                if x[i] == b'\n' {
                    line += 1;
                }
            }
            if n != m {
                return Ok(Some((offset as u64 + n.min(m) as u64 + 1, line, if n < m { 0 } else { 1 })));
            }
            if n == 0 {
                return Ok(None);
            }
            offset += n as u32;
        }
    });
    match done {
        None => return no_disk(c),
        Some(Err((which, Error::NotADirectory))) => {
            let name = if which == 0 { a } else { b };
            c.log(Tone::Error, format_args!("{name}: is a folder."));
        }
        Some(Err((which, e))) => fail(c, if which == 0 { a } else { b }, e),
        Some(Ok(None)) => c.log(Tone::Muted, format_args!("The files are identical.")),
        Some(Ok(Some((byte, line, 2)))) => {
            c.log(Tone::Text, format_args!("{a} {b} differ: byte {byte}, line {line}"));
        }
        Some(Ok(Some((byte, _, ended)))) => {
            let short = if ended == 0 { a } else { b };
            c.log(Tone::Text, format_args!("cmp: end of file on {short} after byte {}", byte - 1));
        }
    }
    Change::Report
}

pub fn stat(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "stat path") else {
        return Change::Report;
    };
    if p.len != 1 {
        return usage(c, "stat path");
    }
    let arg = p.ops()[0];
    let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
        too_long(c, arg);
        return Change::Report;
    };
    match storage::with_fs(|fs| {
        let found = canonical(fs, &path);
        found.map(|(path, e)| (path, e, fs.cluster_bytes()))
    }) {
        None => return no_disk(c),
        Some(Err(e)) => fail(c, arg, e),
        Some(Ok((path, e, cluster))) => {
            c.log(Tone::Text, format_args!("  Path: {}", Text(path.bytes())));
            c.log(Tone::Text, format_args!("  Type: {}", if e.dir { "folder" } else { "file" }));
            if !e.dir {
                let mut buf = [0u8; 24];
                let mut w = Fill { buf: &mut buf, len: 0 };
                let _ = human(e.size as u64, &mut w);
                let n = w.len;
                c.log(Tone::Text, format_args!("  Size: {} bytes ({})", e.size, Text(&buf[..n])));
                let used = (e.size as u64).div_ceil(cluster as u64);
                c.log(Tone::Text, format_args!("Blocks: {used} of {cluster} bytes, from cluster {}", e.cluster));
            } else {
                c.log(Tone::Text, format_args!("  From: cluster {}", e.cluster));
            }
        }
    }
    Change::Report
}

pub fn df(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "df");
    }
    let Some((total, free)) = storage::with_fs(|fs| (fs.total_bytes(), fs.free_bytes())) else {
        return no_disk(c);
    };
    let used = total.saturating_sub(free);
    let mut b = [[0u8; 16]; 3];
    let mut lens = [0usize; 3];
    for (i, v) in [total, used, free].into_iter().enumerate() {
        let mut w = Fill { buf: &mut b[i], len: 0 };
        let _ = human(v, &mut w);
        lens[i] = w.len;
    }
    let percent = if total == 0 { 0 } else { used * 100 / total };
    c.log(Tone::Accent, format_args!("{:<12}{:>12}{:>12}{:>12}  Use%  Mounted on", "Filesystem", "Size", "Used", "Free"));
    c.log(
        Tone::Text,
        format_args!(
            "{:<12}{:>12}{:>12}{:>12}  {:>3}%  /",
            "ide0 fat32",
            Text(&b[0][..lens[0]]).to_padded(),
            Text(&b[1][..lens[1]]).to_padded(),
            Text(&b[2][..lens[2]]).to_padded(),
            percent
        ),
    );
    Change::Report
}

/// Text that respects width and alignment flags (plain `Text` ignores
/// them).
struct Padded<'a>(&'a [u8]);

impl<'a> Text<'a> {
    fn to_padded(&self) -> Padded<'a> {
        Padded(self.0)
    }
}

impl fmt::Display for Padded<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(core::str::from_utf8(self.0).unwrap_or("?"))
    }
}

/// Shell-style wildcard match, ignoring case: `*` any run, `?` one byte.
pub fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&name[n])) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, n));
            p += 1;
        } else if let Some((sp, sn)) = star {
            p = sp + 1;
            n = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&b| b == b'*')
}

pub fn find(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "find [folder] [-name pattern]";
    const DEPTH: usize = 24;
    const MAX: usize = 400;
    let Ok((words, n)) = split(args) else {
        return usage(c, USAGE);
    };
    let words = &words[..n];
    let (start, pattern) = match words {
        [] => (".", None),
        [dir] => (*dir, None),
        ["-name", pat] => (".", Some(*pat)),
        [dir, "-name", pat] => (*dir, Some(*pat)),
        _ => return usage(c, USAGE),
    };
    let Some(path) = resolve(&c.cwd, start.as_bytes()) else {
        too_long(c, start);
        return Change::Report;
    };
    let mut shown = 0usize;
    let done = storage::with_fs(|fs| -> Result<(), Error> {
        let (path, e) = canonical(fs, &path)?;
        if !e.dir {
            return Err(Error::NotADirectory);
        }
        if pattern.is_none() {
            c.log(Tone::Text, format_args!("{}", Text(path.bytes())));
            shown += 1;
        }
        let mut stack = [(Path::ROOT, 0u32); DEPTH];
        let mut top = 1;
        stack[0] = (path, e.cluster);
        let mut skipped = false;
        while top > 0 && shown < MAX {
            top -= 1;
            let (dir, cluster) = stack[top];
            fs.walk(cluster, &mut |item| {
                let mut child = dir;
                if !child.push(item.name()) {
                    return true;
                }
                let hit = pattern.map_or(true, |p| glob(p.as_bytes(), item.name()));
                if hit && shown < MAX {
                    c.log(Tone::Text, format_args!("{}", Text(child.bytes())));
                    shown += 1;
                }
                if item.dir {
                    if top < DEPTH {
                        stack[top] = (child, item.cluster);
                        top += 1;
                    } else {
                        skipped = true;
                    }
                }
                shown < MAX
            })?;
        }
        if shown >= MAX {
            c.log(Tone::Muted, format_args!("Stopped after {MAX} results."));
        } else if skipped {
            c.log(Tone::Muted, format_args!("Some folders were too deep to search."));
        }
        Ok(())
    });
    match done {
        None => return no_disk(c),
        Some(Err(Error::NotADirectory)) => c.log(Tone::Error, format_args!("{start}: not a folder.")),
        Some(Err(e)) => fail(c, start, e),
        Some(Ok(())) => {}
    }
    Change::Report
}

pub fn hexdump(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "hexdump [-n bytes] file";
    let Some(p) = parse(c, args, b"n", true, USAGE) else {
        return Change::Report;
    };
    if p.len != 1 {
        return usage(c, USAGE);
    }
    let want = p.number.unwrap_or(256).min(4096) as u32;
    let arg = p.ops()[0];
    with_file(c, arg, &mut |c, fs, e| {
        let mut row = [0u8; 16];
        let mut offset = 0u32;
        while offset < want.min(e.size) {
            let take = (want.min(e.size) - offset).min(16) as usize;
            let n = fs.read(e, offset, &mut row[..take])?;
            if n == 0 {
                break;
            }
            let mut buf = [0u8; WIDTH];
            let mut w = Fill { buf: &mut buf, len: 0 };
            let _ = write!(w, "{offset:08x}  ");
            for i in 0..16 {
                if i < n {
                    let _ = write!(w, "{:02x} ", row[i]);
                } else {
                    let _ = w.write_str("   ");
                }
                if i == 7 {
                    let _ = w.write_str(" ");
                }
            }
            let _ = w.write_str(" |");
            for &b in &row[..n] {
                let _ = w.write_char(if (0x20..0x7f).contains(&b) { b as char } else { '.' });
            }
            let _ = w.write_str("|");
            let len = w.len;
            c.log(Tone::Text, format_args!("{}", Text(&buf[..len])));
            offset += n as u32;
        }
        if e.size > want {
            c.log(Tone::Muted, format_args!("... {} more bytes (use -n to see more, up to 4096)", e.size - want));
        }
        Ok(())
    });
    Change::Report
}

pub fn uname(c: &mut Console, _: &Services, args: &str) -> Change {
    match args {
        "" | "-s" => c.log(Tone::Text, format_args!("SyllaslopOS")),
        "-a" => c.log(
            Tone::Text,
            format_args!("SyllaslopOS syllaslop {} x86_64", super::commands::VERSION),
        ),
        "-m" => c.log(Tone::Text, format_args!("x86_64")),
        "-r" => c.log(Tone::Text, format_args!("{}", super::commands::VERSION)),
        "-n" => c.log(Tone::Text, format_args!("syllaslop")),
        _ => return usage(c, "uname [-a | -s | -n | -r | -m]"),
    }
    Change::Report
}

pub fn whoami(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "whoami");
    }
    c.log(Tone::Text, format_args!("root"));
    c.log(Tone::Muted, format_args!("SyllaslopOS has one user, with full access to everything."));
    Change::Report
}

pub fn hostname(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "hostname");
    }
    c.log(Tone::Text, format_args!("syllaslop"));
    Change::Report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::{String, ToString};
    use std::vec::Vec;

    fn out(c: &mut Console, cmd: &str) -> Vec<String> {
        let start = c.fresh;
        super::super::commands::run(c, &Services::default(), cmd);
        let n = (c.fresh - start).min(c.rows());
        (c.rows() - n..c.rows()).map(|i| c.row(i).unwrap().text().to_string()).collect()
    }

    #[test]
    fn paths_resolve_and_arguments_split() {
        let cwd = resolve(&Path::ROOT, b"/Music/Loops").unwrap();
        assert_eq!(resolve(&cwd, b"..").unwrap().bytes(), b"/Music");
        assert_eq!(resolve(&cwd, b"../../..").unwrap().bytes(), b"/");
        assert_eq!(resolve(&cwd, b"./a//b/").unwrap().bytes(), b"/Music/Loops/a/b");
        assert_eq!(resolve(&cwd, b"/x/../y").unwrap().bytes(), b"/y");
        assert_eq!(cwd.name(), b"Loops");
        let (w, n) = split(r#"cp "High Tatras.png" 'a b'  c"#).unwrap();
        assert_eq!(&w[..n], ["cp", "High Tatras.png", "a b", "c"]);
        assert!(split("cat \"open").is_err());
        assert!(glob(b"*.WAV", b"Syllaslop Chime.wav"));
        assert!(glob(b"s?l*", b"Syllaslop"));
        assert!(!glob(b"*.png", b"notes.txt"));
        assert!(glob(b"*", b""));
    }

    #[test]
    fn file_tools_work_together() {
        let mut c = Console::new();
        assert_eq!(out(&mut c, "pwd"), ["/"]);
        assert!(out(&mut c, "mkdir /unix-a").is_empty());
        assert!(out(&mut c, "cd /UNIX-A").is_empty());
        assert_eq!(out(&mut c, "pwd"), ["/unix-a"]);
        storage::with_fs(|fs| {
            let d = fs.open(b"/unix-a").unwrap();
            fs.write_file(d.cluster, b"poem.txt", b"one fish\r\ntwo fish\nred fish\nblue fish\n").unwrap();
        })
        .unwrap();
        assert_eq!(out(&mut c, "cat poem.txt"), ["one fish", "two fish", "red fish", "blue fish"]);
        assert_eq!(out(&mut c, "cat -n poem.txt")[2], "    3  red fish");
        assert_eq!(out(&mut c, "head -n 2 poem.txt"), ["one fish", "two fish"]);
        assert_eq!(out(&mut c, "head -1 poem.txt"), ["one fish"]);
        assert_eq!(out(&mut c, "tail -2 poem.txt"), ["red fish", "blue fish"]);
        assert_eq!(out(&mut c, "tail poem.txt").len(), 4);
        assert_eq!(out(&mut c, "wc poem.txt"), [std::format!("{:>7} {:>7} {:>7} poem.txt", 4, 8, 38)]);
        assert!(out(&mut c, "grep RED poem.txt").is_empty());
        assert_eq!(out(&mut c, "grep -in RED poem.txt"), ["3:red fish"]);
        assert_eq!(out(&mut c, "grep -c fish poem.txt"), ["4"]);
        assert_eq!(out(&mut c, "grep -v o poem.txt"), ["red fish", "blue fish"]);
        assert!(out(&mut c, "cp poem.txt copy.txt").is_empty());
        assert_eq!(out(&mut c, "cmp poem.txt copy.txt"), ["The files are identical."]);
        assert_eq!(out(&mut c, "cp poem.txt ./POEM.TXT"), ["poem.txt and ./POEM.TXT are the same file."]);
        assert!(out(&mut c, "mkdir -p sub/deeper").is_empty());
        assert!(out(&mut c, "mv copy.txt sub").is_empty());
        assert_eq!(out(&mut c, "ls"), ["sub/  poem.txt"]);
        assert_eq!(out(&mut c, "ls -l sub"), [std::format!("d {:>10}  deeper/", "-"), std::format!("- {:>10}  copy.txt", 38)]);
        assert!(out(&mut c, "cd sub").is_empty());
        assert_eq!(out(&mut c, "head -1 ../poem.txt"), ["one fish"]);
        assert!(out(&mut c, "touch \"new file.txt\"").is_empty());
        assert_eq!(out(&mut c, "find /unix-a -name *.TXT").len(), 3);
        assert_eq!(out(&mut c, "find").len(), 4);
        assert_eq!(out(&mut c, "rmdir ..")[0], "..: The folder is not empty.");
        assert_eq!(out(&mut c, "rm deeper"), ["deeper: is a folder; use rmdir."]);
        assert!(out(&mut c, "rm copy.txt \"new file.txt\"").is_empty());
        assert!(out(&mut c, "rmdir deeper").is_empty());
        assert_eq!(out(&mut c, "ls"), ["(empty folder)"]);
        assert_eq!(out(&mut c, "cat nope.txt"), ["nope.txt: No such file or folder."]);
        assert_eq!(out(&mut c, "cd ../poem.txt"), ["../poem.txt: not a folder."]);
        assert_eq!(out(&mut c, "cat ."), [".: is a folder or not a file."]);
        assert!(out(&mut c, "cd").is_empty());
        assert_eq!(out(&mut c, "pwd"), ["/"]);
        assert!(out(&mut c, "mv /unix-a/poem.txt /unix-a/sub/moved.txt").is_empty());
        assert_eq!(out(&mut c, "ls /unix-a/sub"), ["moved.txt"]);
        assert_eq!(out(&mut c, "rm /"), ["/: the top folder cannot be removed."]);
        assert_eq!(out(&mut c, "grep x").len(), 1);
        assert_eq!(out(&mut c, "ls -z")[0], "Unknown option -z. Usage: ls [-l] [path ...]");
    }

    #[test]
    fn system_and_disk_tools() {
        let mut c = Console::new();
        assert_eq!(out(&mut c, "find / -name *chime*"), ["/Music/Syllaslop Chime.wav"]);
        assert!(out(&mut c, "find /Music -name *.WAV").len() >= 2);
        let cat = out(&mut c, "cat \"/Music/Syllaslop Chime.wav\"");
        assert!(cat[0].contains("binary file"), "{cat:?}");
        let hex = out(&mut c, "hexdump -n 20 \"/Music/Syllaslop Chime.wav\"");
        assert!(hex[0].starts_with("00000000  52 49 46 46 "), "{hex:?}");
        assert!(hex[0].ends_with("|RIFF....WAVEfmt |"), "{hex:?}");
        assert!(hex[1].starts_with("00000010  "));
        assert!(hex[2].contains("more bytes"));
        let df = out(&mut c, "df");
        assert!(df[0].ends_with("Mounted on") && df[1].starts_with("ide0 fat32") && df[1].ends_with("%  /"), "{df:?}");
        let stat = out(&mut c, "stat /README.TXT");
        assert_eq!(stat[0], "  Path: /README.TXT");
        assert_eq!(stat[1], "  Type: file");
        assert_eq!(out(&mut c, "uname"), ["SyllaslopOS"]);
        assert!(out(&mut c, "uname -a")[0].ends_with("x86_64"));
        assert_eq!(out(&mut c, "hostname"), ["syllaslop"]);
        assert_eq!(out(&mut c, "whoami")[0], "root");
        let ls = out(&mut c, "ls /");
        assert!(ls[0].contains("Documents/") && ls.iter().any(|l| l.contains("README.TXT")), "{ls:?}");
        let wc = out(&mut c, "wc /README.TXT /Documents/../README.TXT");
        assert!(wc[2].ends_with("total"));
    }
}
