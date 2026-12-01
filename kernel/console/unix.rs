//! Unix-style tools for the console: pwd, cd, ls, cat, head, tail, wc,
//! grep, cp, mv, rm, rmdir, mkdir, touch, cmp, stat, df, find, hexdump,
//! uname, whoami and hostname. They work on the FAT32 volume through
//! `storage::with_fs`, relative to the console's working folder.
//!
//! Arguments split on spaces; "double" or 'single' quotes keep a name
//! with spaces together. `shell` adds pipes (`|`), redirection (`<`, `>`,
//! `>>`) and command lists (`;`, `&&`, `||`). There are no processes:
//! each stage runs to the end and its output is buffered for the next.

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

    pub fn parent(&self) -> Self {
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
pub fn canonical(fs: &mut Volume, path: &Path) -> Result<(Path, Entry), Error> {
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
                b'\t' => '\t',
                0x1b => '\x1b',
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

/// What a file error says, in the words Unix tools use.
fn unix_message(e: Error) -> &'static str {
    match e {
        Error::Io => "Input/output error",
        Error::NotFound => "No such file or directory",
        Error::Exists => "File exists",
        Error::Full => "No space left on device",
        Error::BadName => "Invalid file name",
        Error::NotEmpty => "Directory not empty",
        Error::NotADirectory => "Not a directory",
    }
}

fn fail(c: &mut Console, what: &str, e: Error) {
    let cmd = c.current;
    c.log(Tone::Error, format_args!("{cmd}: {what}: {}", unix_message(e)));
}

fn too_long(c: &mut Console, what: &str) {
    c.log(Tone::Error, format_args!("{what}: the path is too long."));
}

/// Cuts a byte stream into lines without their endings (`\r` dropped);
/// a line longer than `LONG` bytes arrives in pieces.
struct Splitter {
    line: [u8; LONG],
    n: usize,
}

impl Splitter {
    fn new() -> Self {
        Self { line: [0; LONG], n: 0 }
    }

    /// Returns false once `each` asks to stop.
    fn feed(&mut self, data: &[u8], each: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        for &b in data {
            match b {
                b'\n' => {
                    let n = self.n;
                    self.n = 0;
                    if !each(&self.line[..n]) {
                        return false;
                    }
                }
                b'\r' => {}
                _ => {
                    if self.n == LONG {
                        self.n = 0;
                        if !each(&self.line[..LONG]) {
                            return false;
                        }
                    }
                    self.line[self.n] = b;
                    self.n += 1;
                }
            }
        }
        true
    }

    fn finish(&mut self, each: &mut dyn FnMut(&[u8]) -> bool) {
        if self.n > 0 {
            let n = self.n;
            self.n = 0;
            each(&self.line[..n]);
        }
    }
}

/// Calls `each` with every line of the file. Stops when `each` returns false.
fn lines(fs: &mut Volume, e: &Entry, each: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
    let mut chunk = [0u8; 512];
    let mut s = Splitter::new();
    let mut offset = 0u32;
    loop {
        let got = fs.read(e, offset, &mut chunk)?;
        if got == 0 {
            break;
        }
        offset += got as u32;
        if !s.feed(&chunk[..got], each) {
            return Ok(());
        }
    }
    s.finish(each);
    Ok(())
}

/// Lines of the file `src`, or of the piped input when `src` is None.
/// Returns false when the command should stop (no disk).
fn read_text(
    c: &mut Console,
    src: Option<&str>,
    each: &mut dyn FnMut(&mut Console, &[u8]) -> bool,
) -> bool {
    match src {
        None => {
            let data = c.stdin.map_or(&b""[..], |i| i.bytes());
            let mut s = Splitter::new();
            if s.feed(data, &mut |l| each(c, l)) {
                s.finish(&mut |l| each(c, l));
            }
            true
        }
        Some(arg) => with_file(c, arg, &mut |c, fs, e| lines(fs, e, &mut |l| each(c, l))),
    }
}

/// The files named, or the piped input (None) when no file is named.
fn sources<'a>(
    c: &mut Console,
    ops: &[&'a str],
    text: &str,
) -> Option<([Option<&'a str>; ARGS], usize)> {
    let mut out = [None; ARGS];
    if ops.is_empty() {
        if c.stdin.is_none() {
            usage(c, text);
            return None;
        }
        return Some((out, 1));
    }
    for (i, &a) in ops.iter().enumerate() {
        out[i] = Some(a);
    }
    Some((out, ops.len()))
}

fn binary(fs: &mut Volume, e: &Entry) -> Result<bool, Error> {
    let mut b = [0u8; 512];
    let n = fs.read(e, 0, &mut b)?;
    Ok(b[..n].contains(&0))
}

/// Show a line, wrapped at the console width.
fn show(c: &mut Console, tone: Tone, line: &[u8]) {
    // Into a pipe the bytes go as they are, so `tr ' ' '\n'` really
    // splits lines for the next command.
    if let Some(capture) = c.capture.as_mut() {
        if !matches!(tone, Tone::Muted | Tone::Error) {
            capture.put(line);
            capture.put(b"\n");
            return;
        }
    }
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
            let cmd = c.current;
            c.log(Tone::Error, format_args!("{cmd}: {arg}: Is a directory"));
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
            c.log(Tone::Error, format_args!("cd: {arg}: Not a directory"));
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
/// Folders show in bold blue (SGR), as `ls --color` does.
const FOLDER_ON: &[u8] = b"\x1b[1;34m";
const FOLDER_OFF: &[u8] = b"\x1b[0m";

struct Row {
    buf: [u8; 4 * WIDTH],
    len: usize,
    /// Characters that show (escapes excluded).
    shown: usize,
}

impl Row {
    fn add(&mut self, c: &mut Console, name: &[u8], dir: bool) {
        let need = name.len() + usize::from(dir) + if self.shown > 0 { 2 } else { 0 };
        if self.shown > 0 && self.shown + need > WIDTH {
            self.flush(c);
        }
        if self.shown > 0 {
            self.put(b"  ", true);
        }
        if dir {
            self.put(FOLDER_ON, false);
        }
        self.put(name, true);
        if dir {
            self.put(b"/", true);
            self.put(FOLDER_OFF, false);
        }
    }

    fn put(&mut self, bytes: &[u8], shows: bool) {
        if self.len + bytes.len() > self.buf.len() {
            return;
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        if shows {
            self.shown += bytes.len();
        }
    }

    fn flush(&mut self, c: &mut Console) {
        if self.len > 0 {
            c.log(Tone::Text, format_args!("{}", Text(&self.buf[..self.len])));
            self.len = 0;
            self.shown = 0;
        }
    }
}

/// Names in columns that fit the window, filled top to bottom, as GNU
/// `ls` lays them out; folders in bold blue.
fn grid(c: &mut Console, items: &[Entry]) {
    let n = items.len();
    if n == 0 {
        return;
    }
    let width = c.width.get().clamp(20, 200);
    let len = |i: usize| items[i].name().len();
    let mut widths = [0usize; 64];
    let mut cols = n.min(widths.len());
    let rows = loop {
        let rows = n.div_ceil(cols);
        let used = n.div_ceil(rows);
        let mut total = 0;
        for col in 0..used {
            widths[col] = (col * rows..((col + 1) * rows).min(n)).map(len).max().unwrap_or(0);
            total += widths[col] + if col + 1 < used { 2 } else { 0 };
        }
        if total <= width || cols == 1 {
            cols = used;
            break rows;
        }
        cols -= 1;
    };
    for r in 0..rows {
        let mut row = Row { buf: [0; 4 * WIDTH], len: 0, shown: 0 };
        for col in 0..cols {
            let i = col * rows + r;
            if i >= n {
                break;
            }
            let e = &items[i];
            if e.dir {
                row.put(FOLDER_ON, false);
            }
            row.put(e.name(), true);
            if e.dir {
                row.put(FOLDER_OFF, false);
            }
            if (col + 1) * rows + r < n {
                for _ in 0..widths[col] - e.name().len() + 2 {
                    row.put(b" ", true);
                }
            }
        }
        row.flush(c);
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
            let mut row = Row { buf: [0; 4 * WIDTH], len: 0, shown: 0 };
            for item in &items[..n] {
                if long {
                    long_entry(c, item);
                } else if c.capture.is_some() {
                    c.log(Tone::Text, format_args!("{}", Text(item.name())));
                }
            }
            if !long && c.capture.is_none() {
                grid(c, &items[..n]);
            }
            row.flush(c);
            if n == 0 {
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
    const USAGE: &str = "cat [-n] [file ...]";
    let Some(p) = parse(c, args, b"n", false, USAGE) else {
        return Change::Report;
    };
    let Some((srcs, n)) = sources(c, p.ops(), USAGE) else {
        return Change::Report;
    };
    let number = p.has(b'n');
    let mut i = 0usize;
    for &src in &srcs[..n] {
        if let Some(arg) = src {
            let mut text = false;
            let ok = with_file(c, arg, &mut |c, fs, e| {
                if binary(fs, e)? {
                    c.log(Tone::Muted, format_args!("cat: {arg}: binary file ({} bytes), see hexdump", e.size));
                } else {
                    text = true;
                }
                Ok(())
            });
            if !ok {
                break;
            }
            if !text {
                continue;
            }
        }
        let ok = read_text(c, src, &mut |c, line| {
            i += 1;
            if number {
                let mut buf = [0u8; LONG + 16];
                let mut w = Fill { buf: &mut buf, len: 0 };
                let _ = write!(w, "{i:>5}  {}", Text(line));
                let n = w.len;
                show(c, Tone::Text, &buf[..n]);
            } else {
                show(c, Tone::Text, line);
            }
            true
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
    const USAGE: &str = "head [-n lines] [file ...]";
    let Some(p) = parse(c, args, b"n", true, USAGE) else {
        return Change::Report;
    };
    let Some((srcs, n)) = sources(c, p.ops(), USAGE) else {
        return Change::Report;
    };
    let want = p.number.unwrap_or(10);
    for &src in &srcs[..n] {
        if n > 1 {
            c.log(Tone::Accent, format_args!("==> {} <==", src.unwrap_or("")));
        }
        let mut left = want;
        if left == 0 {
            continue;
        }
        let ok = read_text(c, src, &mut |c, line| {
            show(c, Tone::Text, line);
            left -= 1;
            left > 0
        });
        if !ok {
            break;
        }
    }
    Change::Report
}

pub fn tail(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "tail [-n lines] [file]";
    const KEEP: usize = 48;
    const SAVE: usize = 2 * WIDTH;
    let Some(p) = parse(c, args, b"n", true, USAGE) else {
        return Change::Report;
    };
    if p.len > 1 {
        return usage(c, USAGE);
    }
    let Some((srcs, _)) = sources(c, p.ops(), USAGE) else {
        return Change::Report;
    };
    let want = p.number.unwrap_or(10);
    if want > KEEP {
        c.log(Tone::Muted, format_args!("Showing the last {KEEP} lines (the console keeps {KEEP})."));
    }
    let want = want.min(KEEP);
    let mut ring = [([0u8; SAVE], 0usize); KEEP];
    let mut seen = 0usize;
    read_text(c, srcs[0], &mut |_, line| {
        let slot = &mut ring[seen % KEEP];
        let n = line.len().min(SAVE);
        slot.0[..n].copy_from_slice(&line[..n]);
        slot.1 = n;
        seen += 1;
        true
    });
    for i in seen.saturating_sub(want)..seen {
        let (buf, n) = ring[i % KEEP];
        show(c, Tone::Text, &buf[..n]);
    }
    Change::Report
}

#[derive(Clone, Copy, Default)]
struct Counts {
    lines: u64,
    words: u64,
    bytes: u64,
    inside: bool,
}

impl Counts {
    fn add(&mut self, data: &[u8]) {
        for &b in data {
            if b == b'\n' {
                self.lines += 1;
            }
            let space = b.is_ascii_whitespace();
            if !space && !self.inside {
                self.words += 1;
            }
            self.inside = !space;
        }
        self.bytes += data.len() as u64;
    }
}

pub fn wc(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "wc [-l] [-w] [-c] [file ...]";
    let Some(p) = parse(c, args, b"lwc", false, USAGE) else {
        return Change::Report;
    };
    let Some((srcs, n)) = sources(c, p.ops(), USAGE) else {
        return Change::Report;
    };
    let all = !(p.has(b'l') || p.has(b'w') || p.has(b'c'));
    let pick = [all || p.has(b'l'), all || p.has(b'w'), all || p.has(b'c')];
    let report = |c: &mut Console, k: &Counts, name: Option<&str>| {
        let mut buf = [0u8; 160];
        let mut w = Fill { buf: &mut buf, len: 0 };
        let mut first = true;
        for (on, v) in pick.iter().zip([k.lines, k.words, k.bytes]) {
            if *on {
                let _ = write!(w, "{}{v:>7}", if first { "" } else { " " });
                first = false;
            }
        }
        if let Some(name) = name {
            let _ = write!(w, " {name}");
        }
        let len = w.len;
        c.log(Tone::Text, format_args!("{}", Text(&buf[..len])));
    };
    let mut sum = Counts::default();
    for &src in &srcs[..n] {
        let mut k = Counts::default();
        match src {
            None => k.add(c.stdin.map_or(&b""[..], |i| i.bytes())),
            Some(arg) => {
                let mut opened = false;
                let ok = with_file(c, arg, &mut |_, fs, e| {
                    let mut chunk = [0u8; 512];
                    let mut offset = 0u32;
                    loop {
                        let got = fs.read(e, offset, &mut chunk)?;
                        if got == 0 {
                            break;
                        }
                        offset += got as u32;
                        k.add(&chunk[..got]);
                    }
                    opened = true;
                    Ok(())
                });
                if !ok {
                    return Change::Report;
                }
                if !opened {
                    continue;
                }
            }
        }
        sum = Counts {
            lines: sum.lines + k.lines,
            words: sum.words + k.words,
            bytes: sum.bytes + k.bytes,
            inside: false,
        };
        report(c, &k, src);
    }
    if n > 1 {
        report(c, &sum, Some("total"));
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
    const USAGE: &str = "grep [-i] [-v] [-n] [-c] text [file ...]";
    let Some(p) = parse(c, args, b"ivnc", false, USAGE) else {
        return Change::Report;
    };
    if p.len < 1 {
        return usage(c, USAGE);
    }
    let (fold, invert, number, count) = (p.has(b'i'), p.has(b'v'), p.has(b'n'), p.has(b'c'));
    let needle = p.ops()[0].as_bytes();
    let Some((srcs, n)) = sources(c, &p.ops()[1..], USAGE) else {
        return Change::Report;
    };
    let many = n > 1;
    let mut total = 0usize;
    for &src in &srcs[..n] {
        let name = src.unwrap_or("(input)");
        let mut i = 0usize;
        let mut hits = 0usize;
        let ok = read_text(c, src, &mut |c, line| {
            i += 1;
            if contains(line, needle, fold) != invert {
                hits += 1;
                if !count {
                    let mut buf = [0u8; LONG + 128];
                    let mut w = Fill { buf: &mut buf, len: 0 };
                    if many {
                        let _ = write!(w, "{name}:");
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
        });
        if !ok {
            break;
        }
        if count {
            if many {
                c.log(Tone::Text, format_args!("{name}:{hits}"));
            } else {
                c.log(Tone::Text, format_args!("{hits}"));
            }
        }
        total += hits;
    }
    if total == 0 {
        // No match is a failure for `&&` and `||`, as in Unix.
        c.failed = true;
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
            let cmd = c.current;
            c.log(Tone::Error, format_args!("{cmd}: {a}: Is a directory (folders cannot be copied yet)"));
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
            Some(Err(Error::BadName)) => {
                let cmd = c.current;
                c.log(Tone::Error, format_args!("{cmd}: {arg}: cannot remove the root folder"))
            }
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(false)) => {
                let cmd = c.current;
                c.log(Tone::Error, format_args!("{cmd}: {arg}: {folder_problem}"))
            }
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
    each_entry(c, &p, &mut |fs, _, e| fs.remove(&e), "Is a directory", false)
}

pub fn rmdir(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "rmdir folder ...") else {
        return Change::Report;
    };
    if p.len == 0 {
        return usage(c, "rmdir folder ...");
    }
    each_entry(c, &p, &mut |fs, _, e| fs.remove(&e), "Not a directory", true)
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
            c.log(Tone::Error, format_args!("slc: {name}: Is a directory"));
        }
        Some(Err((which, e))) => fail(c, if which == 0 { a } else { b }, e),
        Some(Ok(None)) => {}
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
        Some(Err(Error::NotADirectory)) => c.log(Tone::Error, format_args!("find: {start}: Not a directory")),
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
    Change::Report
}

pub fn hostname(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "hostname");
    }
    c.log(Tone::Text, format_args!("syllaslop"));
    Change::Report
}

// ---------------------------------------------------------------------
// The shell: pipes, redirection and command lists.

/// Size of each pipe buffer.
const PIPE: usize = 256 << 10;
/// Most lines `sort` can order at once.
const INDEX: usize = 32 * 1024;

/// Text captured from a command while it runs in a pipeline. The buffer
/// is one of the two pipe buffers (see `pipe_buffers`).
#[derive(Clone, Copy)]
pub struct Capture {
    at: usize,
    cap: usize,
    len: usize,
    cut: bool,
}

impl Capture {
    pub fn line(&mut self, args: fmt::Arguments<'_>) {
        let _ = fmt::Write::write_fmt(self, args);
        self.put(b"\n");
    }

    fn put(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len < self.cap {
                // SAFETY: `at..at + cap` is a pipe buffer that nothing else
                // touches while this capture is active.
                unsafe { *((self.at + self.len) as *mut u8) = b };
                self.len += 1;
            } else {
                self.cut = true;
            }
        }
    }
}

impl fmt::Write for Capture {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.put(s.as_bytes());
        Ok(())
    }
}

/// The previous stage's output.
#[derive(Clone, Copy)]
pub struct Input {
    at: usize,
    len: usize,
}

impl Input {
    pub fn bytes(&self) -> &'static [u8] {
        // SAFETY: a pipe buffer, not written while it is someone's input.
        unsafe { core::slice::from_raw_parts(self.at as *const u8, self.len) }
    }
}

#[cfg(target_os = "none")]
fn pipe_buffers() -> Option<[usize; 2]> {
    static mut BUFS: [usize; 2] = [0, 0];
    // SAFETY: one CPU, and commands never run at the same time.
    let b = unsafe { &mut *core::ptr::addr_of_mut!(BUFS) };
    if b[0] == 0 {
        let x = crate::arena::ram().slice::<u8>(PIPE)?.as_mut_ptr() as usize;
        let y = crate::arena::ram().slice::<u8>(PIPE)?.as_mut_ptr() as usize;
        *b = [x, y];
    }
    Some(*b)
}

#[cfg(not(target_os = "none"))]
fn pipe_buffers() -> Option<[usize; 2]> {
    std::thread_local! {
        static BUFS: core::cell::Cell<[usize; 2]> = const { core::cell::Cell::new([0, 0]) };
    }
    BUFS.with(|b| {
        if b.get()[0] == 0 {
            let x = std::vec::Vec::leak(std::vec![0u8; PIPE]).as_mut_ptr() as usize;
            let y = std::vec::Vec::leak(std::vec![0u8; PIPE]).as_mut_ptr() as usize;
            b.set([x, y]);
        }
        Some(b.get())
    })
}

#[cfg(target_os = "none")]
fn with_index<T>(f: impl FnOnce(Option<&mut [[u32; 2]]>) -> T) -> T {
    static mut AT: usize = 0;
    // SAFETY: as for `with_buffer`.
    let at = unsafe { &mut *core::ptr::addr_of_mut!(AT) };
    if *at == 0 {
        if let Some(s) = crate::arena::ram().slice::<[u32; 2]>(INDEX) {
            *at = s.as_mut_ptr() as usize;
        }
    }
    if *at == 0 {
        return f(None);
    }
    // SAFETY: carved from the arena once, used only here.
    f(Some(unsafe { core::slice::from_raw_parts_mut(*at as *mut [u32; 2], INDEX) }))
}

#[cfg(not(target_os = "none"))]
fn with_index<T>(f: impl FnOnce(Option<&mut [[u32; 2]]>) -> T) -> T {
    let mut v = std::vec![[0u32; 2]; INDEX];
    f(Some(&mut v))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Seq,
    And,
    Or,
    Pipe,
    Write,
    Append,
    Read,
}

/// The shell operator starting at `i`, if any, and its length.
fn op_at(b: &[u8], i: usize) -> Option<(Op, usize)> {
    let next = b.get(i + 1).copied();
    match (b[i], next) {
        (b'&', Some(b'&')) => Some((Op::And, 2)),
        (b'|', Some(b'|')) => Some((Op::Or, 2)),
        (b'|', _) => Some((Op::Pipe, 1)),
        (b';', _) => Some((Op::Seq, 1)),
        (b'>', Some(b'>')) => Some((Op::Append, 2)),
        (b'>', _) => Some((Op::Write, 1)),
        (b'<', _) => Some((Op::Read, 1)),
        _ => None,
    }
}

/// Calls `each(position, op, length)` for every operator outside quotes,
/// until it returns false.
fn scan(text: &str, each: &mut dyn FnMut(usize, Op, usize) -> bool) {
    let b = text.as_bytes();
    let mut quote = 0u8;
    let mut i = 0;
    while i < b.len() {
        let x = b[i];
        if quote != 0 {
            if x == quote {
                quote = 0;
            }
            i += 1;
        } else if x == b'"' || x == b'\'' {
            quote = x;
            i += 1;
        } else if let Some((op, len)) = op_at(b, i) {
            if !each(i, op, len) {
                return;
            }
            i += len;
        } else {
            i += 1;
        }
    }
}

/// Whether `text` needs the shell. `calc` and `base` keep `|`, `&`, `<`
/// and `>` for their own arithmetic.
pub fn is_shell(text: &str) -> bool {
    let first = text.trim_start().split(' ').next().unwrap_or("");
    if ["calc", "base"].iter().any(|n| first.eq_ignore_ascii_case(n)) {
        return false;
    }
    let mut found = false;
    scan(text, &mut |_, _, _| {
        found = true;
        false
    });
    found
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() >= 2 && (b[0] == b'"' || b[0] == b'\'') && b[b.len() - 1] == b[0] {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Run a line of commands joined by `;`, `&&` and `||`, each of which
/// may be a pipeline.
pub fn shell(c: &mut Console, s: &Services, text: &str) -> Change {
    const ITEMS: usize = 16;
    let mut items = [(Op::Seq, ""); ITEMS];
    let mut n = 0;
    let mut start = 0;
    let mut conn = Op::Seq;
    let mut too_many = false;
    scan(text, &mut |i, op, len| {
        if matches!(op, Op::Seq | Op::And | Op::Or) {
            if n == ITEMS - 1 {
                too_many = true;
                return false;
            }
            items[n] = (conn, &text[start..i]);
            n += 1;
            conn = op;
            start = i + len;
        }
        true
    });
    if too_many {
        c.log(Tone::Error, format_args!("Too many commands on one line ({ITEMS} at most)."));
        return Change::Report;
    }
    items[n] = (conn, &text[start..]);
    n += 1;
    let mut ok = true;
    let mut change = Change::Report;
    for &(conn, item) in &items[..n] {
        let item = item.trim();
        if item.is_empty() {
            if conn == Op::Seq {
                continue;
            }
            c.log(Tone::Error, format_args!("A command is missing next to && or ||."));
            return Change::Report;
        }
        if (conn == Op::And && !ok) || (conn == Op::Or && ok) {
            continue;
        }
        let (step, success) = pipeline(c, s, item);
        ok = success;
        if !matches!(step, Change::Report | Change::None) {
            change = step;
        }
    }
    c.failed = !ok;
    change
}

fn pipeline(c: &mut Console, s: &Services, text: &str) -> (Change, bool) {
    const STAGES: usize = 8;
    let mut stages = [""; STAGES];
    let mut n = 0;
    let mut start = 0;
    let mut too_many = false;
    scan(text, &mut |i, op, len| {
        if op == Op::Pipe {
            if n == STAGES - 1 {
                too_many = true;
                return false;
            }
            stages[n] = &text[start..i];
            n += 1;
            start = i + len;
        }
        true
    });
    if too_many {
        c.log(Tone::Error, format_args!("Too many commands in one pipeline ({STAGES} at most)."));
        return (Change::Report, false);
    }
    stages[n] = &text[start..];
    n += 1;
    // Redirections, taken from the end of each stage.
    let mut input: Option<&str> = None;
    let mut output: Option<(&str, bool)> = None;
    for k in 0..n {
        loop {
            let st = stages[k];
            let mut last = None;
            scan(st, &mut |i, op, len| {
                if matches!(op, Op::Write | Op::Append | Op::Read) {
                    last = Some((i, op, len));
                }
                true
            });
            let Some((i, op, len)) = last else {
                break;
            };
            let raw = st[i + len..].trim();
            let target = unquote(raw);
            stages[k] = &st[..i];
            if target.is_empty() || (target.len() == raw.len() && raw.contains(' ')) {
                c.log(Tone::Error, format_args!("Redirect to one file name (quote names with spaces)."));
                return (Change::Report, false);
            }
            match op {
                Op::Read if k == 0 && input.is_none() => input = Some(target),
                Op::Write | Op::Append if k == n - 1 && output.is_none() => {
                    output = Some((target, op == Op::Append))
                }
                _ => {
                    c.log(Tone::Error, format_args!("Use < once on the first command, and > or >> once on the last."));
                    return (Change::Report, false);
                }
            }
        }
        if stages[k].trim().is_empty() {
            c.log(Tone::Error, format_args!("A command is missing next to |."));
            return (Change::Report, false);
        }
    }
    if n == 1 && input.is_none() && output.is_none() {
        c.failed = false;
        let change = super::commands::run_single(c, s, stages[0].trim());
        return (change, !c.failed);
    }
    if input.is_none() && output.is_none() {
        if let Some(change) = program_pipeline(c, &stages[..n]) {
            return (change, true);
        }
    }
    let Some(bufs) = pipe_buffers() else {
        c.log(Tone::Error, format_args!("Not enough memory for a pipe."));
        return (Change::Report, false);
    };
    let mut stdin: Option<Input> = None;
    let mut next = 0;
    if let Some(name) = input {
        match load(c, name, bufs[0]) {
            Some(len) => {
                stdin = Some(Input { at: bufs[0], len });
                next = 1;
            }
            None => return (Change::Report, false),
        }
    }
    let mut change = Change::Report;
    let mut ok = true;
    for (k, stage) in stages[..n].iter().enumerate() {
        let stage = stage.trim();
        let capture = k + 1 < n || output.is_some();
        c.stdin = stdin;
        c.capture = capture.then_some(Capture { at: bufs[next], cap: PIPE, len: 0, cut: false });
        c.failed = false;
        let step = super::commands::run_single(c, s, stage);
        ok = !c.failed;
        let captured = c.capture.take();
        c.stdin = None;
        if !matches!(step, Change::Report | Change::None) {
            change = step;
        }
        if let Some(cap) = captured {
            if cap.cut {
                c.log(Tone::Muted, format_args!("{stage}: output cut at {} KiB.", PIPE >> 10));
            }
            stdin = Some(Input { at: cap.at, len: cap.len });
            next ^= 1;
        }
    }
    if let (Some((name, append)), Some(data)) = (output, stdin) {
        if !save(c, name, data.bytes(), append) {
            ok = false;
        }
    }
    (change, ok)
}

/// In the desktop, a pipeline of programs only (no built-in commands)
/// runs all at once, joined by kernel pipes, as one job of this
/// Terminal. None: run it stage by stage instead.
fn program_pipeline(c: &mut Console, stages: &[&str]) -> Option<Change> {
    const MOST: usize = 8;
    if !crate::user::is_async() || c.capture.is_some() || c.stdin.is_some() || stages.len() < 2 || stages.len() > MOST {
        return None;
    }
    let mut words = [([""; ARGS], 0usize); MOST];
    for (k, stage) in stages.iter().enumerate() {
        let (w, n) = split(stage.trim()).ok()?;
        if n == 0 || super::commands::is_builtin(w[0]) || !is_program(&c.cwd, w[0]) {
            return None;
        }
        words[k] = (w, n);
    }
    let last = stages.len() - 1;
    let background = words[last].1 > 1 && words[last].0[words[last].1 - 1] == "&";
    if background {
        words[last].1 -= 1;
    }
    if words[..last].iter().any(|(w, n)| w[..*n].contains(&"&")) {
        return None;
    }
    let mut argv = [[&b""[..]; ARGS]; MOST];
    let mut paths = [Path::ROOT; MOST];
    for k in 0..stages.len() {
        let (w, n) = &words[k];
        for i in 0..*n {
            argv[k][i] = w[i].as_bytes();
        }
        let Some(p) = program_path(c, w[0]) else {
            too_long(c, w[0]);
            return Some(Change::Report);
        };
        paths[k] = p;
    }
    let list: [(Path, &[&[u8]]); MOST] = core::array::from_fn(|k| (paths[k], &argv[k][..words[k].1]));
    match crate::user::spawn_pipeline(c.cwd, &list[..stages.len()], c.owner, background) {
        Err(e) => c.log(Tone::Error, format_args!("slc: {e}")),
        Ok(pid) if background => c.log(Tone::Text, format_args!("[{pid}] {pid}")),
        Ok(pid) => c.fg = Some(pid),
    }
    Some(Change::Report)
}

/// Read the file `name` into the pipe buffer at `at`; returns its length.
fn load(c: &mut Console, name: &str, at: usize) -> Option<usize> {
    let Some(path) = resolve(&c.cwd, name.as_bytes()) else {
        too_long(c, name);
        return None;
    };
    let got = storage::with_fs(|fs| -> Result<Option<usize>, Error> {
        let (_, e) = canonical(fs, &path)?;
        if e.dir {
            return Err(Error::NotADirectory);
        }
        if e.size as usize > PIPE {
            return Ok(None);
        }
        // SAFETY: the pipe buffer at `at` is free until the first stage runs.
        let buf = unsafe { core::slice::from_raw_parts_mut(at as *mut u8, PIPE) };
        fs.read(&e, 0, &mut buf[..e.size as usize]).map(Some)
    });
    match got {
        None => {
            no_disk(c);
            None
        }
        Some(Err(Error::NotADirectory)) => {
            c.log(Tone::Error, format_args!("slc: {name}: Is a directory"));
            None
        }
        Some(Err(e)) => {
            fail(c, name, e);
            None
        }
        Some(Ok(None)) => {
            c.log(Tone::Error, format_args!("{name}: larger than the {} KiB a pipe holds.", PIPE >> 10));
            None
        }
        Some(Ok(Some(n))) => Some(n),
    }
}

/// Write (or with `append`, add) `data` to the file `name`.
fn save(c: &mut Console, name: &str, data: &[u8], append: bool) -> bool {
    let Some(path) = resolve(&c.cwd, name.as_bytes()) else {
        too_long(c, name);
        return false;
    };
    let done = storage::with_fs(|fs| -> Result<bool, Error> {
        let (_, parent) = canonical(fs, &path.parent())?;
        if !parent.dir {
            return Err(Error::NotADirectory);
        }
        let old = match fs.find(parent.cluster, path.name()) {
            Ok(e) if e.dir => return Err(Error::Exists),
            Ok(e) => Some(e),
            Err(Error::NotFound) => None,
            Err(e) => return Err(e),
        };
        match old {
            Some(old) if append && old.size > 0 => with_buffer(|buf| {
                let Some(buf) = buf else {
                    return Ok(false);
                };
                let total = old.size as usize + data.len();
                if total > buf.len() {
                    return Ok(false);
                }
                let n = fs.read(&old, 0, &mut buf[..old.size as usize])?;
                buf[n..n + data.len()].copy_from_slice(data);
                fs.write_file(parent.cluster, path.name(), &buf[..n + data.len()])?;
                Ok(true)
            }),
            _ => fs.write_file(parent.cluster, path.name(), data).map(|_| true),
        }
    });
    match done {
        None => {
            no_disk(c);
            false
        }
        Some(Err(Error::Exists)) => {
            c.log(Tone::Error, format_args!("slc: {name}: Is a directory"));
            false
        }
        Some(Err(e)) => {
            fail(c, name, e);
            false
        }
        Some(Ok(false)) => {
            c.log(Tone::Error, format_args!("{name}: too large to add to ({} MiB at most).", COPY_MAX >> 20));
            false
        }
        Some(Ok(true)) => true,
    }
}

// ---------------------------------------------------------------------
// Text tools that read piped input.

/// Load the file `arg` whole and hand its bytes to `run`.
fn whole_file(c: &mut Console, arg: &str, run: &mut dyn FnMut(&mut Console, &[u8])) {
    let Some(path) = resolve(&c.cwd, arg.as_bytes()) else {
        too_long(c, arg);
        return;
    };
    with_buffer(|buf| {
        let Some(buf) = buf else {
            c.log(Tone::Error, format_args!("Not enough memory to read {arg}."));
            return;
        };
        let got = storage::with_fs(|fs| -> Result<Option<usize>, Error> {
            let (_, e) = canonical(fs, &path)?;
            if e.dir {
                return Err(Error::NotADirectory);
            }
            if e.size as usize > buf.len() {
                return Ok(None);
            }
            fs.read(&e, 0, &mut buf[..e.size as usize]).map(Some)
        });
        match got {
            None => {
                no_disk(c);
            }
            Some(Err(Error::NotADirectory)) => {
                let cmd = c.current;
                c.log(Tone::Error, format_args!("{cmd}: {arg}: Is a directory"))
            }
            Some(Err(e)) => fail(c, arg, e),
            Some(Ok(None)) => c.log(Tone::Error, format_args!("{arg}: larger than {} MiB.", COPY_MAX >> 20)),
            Some(Ok(Some(n))) => run(c, &buf[..n]),
        }
    })
}

/// The leading number of a line, for `sort -n` (non-numbers are 0).
fn leading_number(b: &[u8]) -> i64 {
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    let negative = b.get(i) == Some(&b'-');
    if negative {
        i += 1;
    }
    let mut v: i64 = 0;
    while let Some(d) = b.get(i).filter(|d| d.is_ascii_digit()) {
        v = v.saturating_mul(10).saturating_add((d - b'0') as i64);
        i += 1;
    }
    if negative {
        -v
    } else {
        v
    }
}

fn sort_lines(c: &mut Console, data: &[u8], reverse: bool, numeric: bool, unique: bool) {
    with_index(|index| {
        let Some(index) = index else {
            c.log(Tone::Error, format_args!("Not enough memory to sort."));
            return;
        };
        let mut n = 0;
        let mut start = 0;
        let mut i = 0;
        while start < data.len() {
            let end = data[start..].iter().position(|&b| b == b'\n').map_or(data.len(), |p| start + p);
            let trimmed = if end > start && data[end - 1] == b'\r' { end - 1 } else { end };
            if n == index.len() {
                c.log(Tone::Error, format_args!("Too many lines to sort ({INDEX} at most)."));
                return;
            }
            index[n] = [start as u32, trimmed as u32];
            n += 1;
            start = end + 1;
            i += 1;
        }
        let _ = i;
        let line = |r: &[u32; 2]| &data[r[0] as usize..r[1] as usize];
        index[..n].sort_unstable_by(|a, b| {
            let (x, y) = (line(a), line(b));
            let order = if numeric {
                leading_number(x).cmp(&leading_number(y)).then_with(|| x.cmp(y))
            } else {
                x.cmp(y)
            };
            if reverse {
                order.reverse()
            } else {
                order
            }
        });
        let mut previous: Option<&[u8]> = None;
        for r in &index[..n] {
            let l = line(r);
            if unique && previous == Some(l) {
                continue;
            }
            show(c, Tone::Text, l);
            previous = Some(l);
        }
    })
}

pub fn sort(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "sort [-r] [-n] [-u] [file]";
    let Some(p) = parse(c, args, b"rnu", false, USAGE) else {
        return Change::Report;
    };
    if p.len > 1 {
        return usage(c, USAGE);
    }
    let (reverse, numeric, unique) = (p.has(b'r'), p.has(b'n'), p.has(b'u'));
    match p.ops().first() {
        None => {
            let Some(input) = c.stdin else {
                return usage(c, USAGE);
            };
            sort_lines(c, input.bytes(), reverse, numeric, unique);
        }
        Some(&arg) => whole_file(c, arg, &mut |c, data| sort_lines(c, data, reverse, numeric, unique)),
    }
    Change::Report
}

pub fn uniq(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "uniq [-c] [file]";
    let Some(p) = parse(c, args, b"c", false, USAGE) else {
        return Change::Report;
    };
    if p.len > 1 {
        return usage(c, USAGE);
    }
    let Some((srcs, _)) = sources(c, p.ops(), USAGE) else {
        return Change::Report;
    };
    let count = p.has(b'c');
    let emit = |c: &mut Console, line: &[u8], times: usize| {
        if count {
            let mut buf = [0u8; LONG + 16];
            let mut w = Fill { buf: &mut buf, len: 0 };
            let _ = write!(w, "{times:>7} {}", Text(line));
            let n = w.len;
            show(c, Tone::Text, &buf[..n]);
        } else {
            show(c, Tone::Text, line);
        }
    };
    let mut previous = [0u8; LONG];
    let mut len = 0usize;
    let mut times = 0usize;
    read_text(c, srcs[0], &mut |c, line| {
        if times > 0 && line == &previous[..len] {
            times += 1;
        } else {
            if times > 0 {
                emit(c, &previous[..len], times);
            }
            previous[..line.len()].copy_from_slice(line);
            len = line.len();
            times = 1;
        }
        true
    });
    if times > 0 {
        emit(c, &previous[..len], times);
    }
    Change::Report
}

/// Expand a `tr` set: ranges such as `a-z` and the escapes `\n`, `\t`, `\\`.
fn expand(set: &[u8], out: &mut [u8; 256]) -> usize {
    let mut raw = [0u8; 256];
    let mut m = 0;
    let mut i = 0;
    while i < set.len() && m < raw.len() {
        let b = if set[i] == b'\\' && i + 1 < set.len() {
            i += 1;
            match set[i] {
                b'n' => b'\n',
                b't' => b'\t',
                x => x,
            }
        } else {
            set[i]
        };
        raw[m] = b;
        m += 1;
        i += 1;
    }
    let mut n = 0;
    let mut k = 0;
    while k < m && n < out.len() {
        if k + 2 < m && raw[k + 1] == b'-' && raw[k] <= raw[k + 2] {
            for b in raw[k]..=raw[k + 2] {
                if n < out.len() {
                    out[n] = b;
                    n += 1;
                }
            }
            k += 3;
        } else {
            out[n] = raw[k];
            n += 1;
            k += 1;
        }
    }
    n
}

pub fn tr(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "tr [-d] set1 [set2]";
    let Some(p) = parse(c, args, b"d", false, USAGE) else {
        return Change::Report;
    };
    let delete = p.has(b'd');
    if p.len != if delete { 1 } else { 2 } {
        return usage(c, USAGE);
    }
    if c.stdin.is_none() {
        c.log(Tone::Error, format_args!("tr reads piped input, e.g. cat notes.txt | tr a-z A-Z"));
        return Change::Report;
    }
    let (mut a, mut b) = ([0u8; 256], [0u8; 256]);
    let na = expand(p.ops()[0].as_bytes(), &mut a);
    let nb = if delete { 0 } else { expand(p.ops()[1].as_bytes(), &mut b) };
    if !delete && nb == 0 {
        return usage(c, USAGE);
    }
    let mut map = [0u8; 256];
    for (i, m) in map.iter_mut().enumerate() {
        *m = i as u8;
    }
    let mut gone = [false; 256];
    for i in 0..na {
        if delete {
            gone[a[i] as usize] = true;
        } else {
            map[a[i] as usize] = b[i.min(nb - 1)];
        }
    }
    read_text(c, None, &mut |c, line| {
        let mut out = [0u8; LONG];
        let mut k = 0;
        for &x in line {
            if !gone[x as usize] {
                out[k] = map[x as usize];
                k += 1;
            }
        }
        show(c, Tone::Text, &out[..k]);
        true
    });
    Change::Report
}

/// A list of 1-based positions such as `1,3-5,7-`.
fn ranges(text: &str, out: &mut [(usize, usize); 16]) -> Option<usize> {
    let mut n = 0;
    for part in text.split(',') {
        if n == out.len() {
            return None;
        }
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (
                if a.is_empty() { 1 } else { a.parse().ok()? },
                if b.is_empty() { usize::MAX } else { b.parse().ok()? },
            ),
            None => {
                let v = part.parse().ok()?;
                (v, v)
            }
        };
        if a == 0 || a > b {
            return None;
        }
        out[n] = (a, b);
        n += 1;
    }
    Some(n)
}

pub fn cut(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "cut -d char -f list [file]  |  cut -c list [file]";
    let Ok((words, n)) = split(args) else {
        return usage(c, USAGE);
    };
    let mut delim = b'\t';
    let mut list: Option<(&str, bool)> = None;
    let mut files = [""; ARGS];
    let mut nf = 0;
    let mut i = 0;
    while i < n {
        let w = words[i];
        i += 1;
        let (flag, value) = match w.as_bytes() {
            [b'-', f @ (b'd' | b'f' | b'c')] => {
                let Some(&v) = words[..n].get(i) else {
                    return usage(c, USAGE);
                };
                i += 1;
                (*f, v)
            }
            [b'-', f @ (b'd' | b'f' | b'c'), ..] => (*f, &w[2..]),
            _ => {
                files[nf] = w;
                nf += 1;
                continue;
            }
        };
        match flag {
            b'd' => {
                delim = match value {
                    "\\t" => b'\t',
                    v if v.len() == 1 => v.as_bytes()[0],
                    _ => return usage(c, USAGE),
                }
            }
            f => list = Some((value, f == b'c')),
        }
    }
    let Some((list, chars)) = list else {
        return usage(c, USAGE);
    };
    let mut r = [(0usize, 0usize); 16];
    let Some(nr) = ranges(list, &mut r) else {
        c.log(Tone::Error, format_args!("Not a list of positions: {list} (try 1,3-5,7-)"));
        return Change::Report;
    };
    let r = &r[..nr];
    let wanted = |pos: usize| r.iter().any(|&(a, b)| (a..=b).contains(&pos));
    if nf > 1 {
        return usage(c, USAGE);
    }
    let Some((srcs, _)) = sources(c, &files[..nf], USAGE) else {
        return Change::Report;
    };
    read_text(c, srcs[0], &mut |c, line| {
        let mut out = [0u8; LONG];
        let mut k = 0;
        if chars {
            for (i, &b) in line.iter().enumerate() {
                if wanted(i + 1) {
                    out[k] = b;
                    k += 1;
                }
            }
        } else if !line.contains(&delim) {
            show(c, Tone::Text, line);
            return true;
        } else {
            for (i, field) in line.split(|&b| b == delim).enumerate() {
                if wanted(i + 1) {
                    if k > 0 && k < LONG {
                        out[k] = delim;
                        k += 1;
                    }
                    let take = field.len().min(LONG - k);
                    out[k..k + take].copy_from_slice(&field[..take]);
                    k += take;
                }
            }
        }
        show(c, Tone::Text, &out[..k]);
        true
    });
    Change::Report
}

enum Address<'a> {
    All,
    Line(usize),
    Match(&'a [u8]),
}

pub fn sed(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "sed [-n] 's/old/new/[g]' | '[N or /text/]p' | '[N or /text/]d' [file]";
    let Some(p) = parse(c, args, b"n", false, USAGE) else {
        return Change::Report;
    };
    if p.len == 0 || p.len > 2 {
        return usage(c, USAGE);
    }
    let quiet = p.has(b'n');
    let script = p.ops()[0].as_bytes();
    // Address.
    let (address, rest) = if script.first().is_some_and(u8::is_ascii_digit) {
        let digits = script.iter().take_while(|b| b.is_ascii_digit()).count();
        let n = core::str::from_utf8(&script[..digits]).ok().and_then(|t| t.parse().ok()).unwrap_or(0);
        (Address::Line(n), &script[digits..])
    } else if script.first() == Some(&b'/') {
        let Some(end) = script[1..].iter().position(|&b| b == b'/') else {
            return usage(c, USAGE);
        };
        (Address::Match(&script[1..1 + end]), &script[end + 2..])
    } else {
        (Address::All, script)
    };
    // Command.
    let (command, old, new, global) = match rest {
        [b'p'] => (b'p', &b""[..], &b""[..], false),
        [b'd'] => (b'd', &b""[..], &b""[..], false),
        [b's', d, body @ ..] => {
            let mut parts = body.splitn(3, |b| b == d);
            let (Some(old), Some(new), Some(flags)) = (parts.next(), parts.next(), parts.next()) else {
                return usage(c, USAGE);
            };
            if old.is_empty() || flags.iter().any(|&f| f != b'g') {
                return usage(c, USAGE);
            }
            (b's', old, new, flags.contains(&b'g'))
        }
        _ => return usage(c, USAGE),
    };
    let Some((srcs, _)) = sources(c, &p.ops()[1..], USAGE) else {
        return Change::Report;
    };
    let mut number = 0usize;
    read_text(c, srcs[0], &mut |c, line| {
        number += 1;
        let hit = match address {
            Address::All => true,
            Address::Line(n) => n == number,
            Address::Match(t) => contains(line, t, false),
        };
        match command {
            b'p' => {
                if !quiet {
                    show(c, Tone::Text, line);
                }
                if hit {
                    show(c, Tone::Text, line);
                }
            }
            b'd' => {
                if !hit && !quiet {
                    show(c, Tone::Text, line);
                }
            }
            _ => {
                if !hit {
                    if !quiet {
                        show(c, Tone::Text, line);
                    }
                    return true;
                }
                let mut out = [0u8; 2 * LONG];
                let mut k = 0;
                let mut i = 0;
                let mut done = false;
                while i < line.len() {
                    if !done && line[i..].starts_with(old) {
                        for &b in new {
                            if k < out.len() {
                                out[k] = b;
                                k += 1;
                            }
                        }
                        i += old.len();
                        done = !global;
                    } else {
                        if k < out.len() {
                            out[k] = line[i];
                            k += 1;
                        }
                        i += 1;
                    }
                }
                if !quiet {
                    show(c, Tone::Text, &out[..k]);
                }
            }
        }
        true
    });
    Change::Report
}

pub fn rev(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "rev [file]") else {
        return Change::Report;
    };
    if p.len > 1 {
        return usage(c, "rev [file]");
    }
    let Some((srcs, _)) = sources(c, p.ops(), "rev [file]") else {
        return Change::Report;
    };
    read_text(c, srcs[0], &mut |c, line| {
        let mut out = [0u8; LONG];
        for (k, &b) in line.iter().rev().enumerate() {
            out[k] = b;
        }
        show(c, Tone::Text, &out[..line.len()]);
        true
    });
    Change::Report
}

pub fn tee(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "tee [-a] file";
    let Some(p) = parse(c, args, b"a", false, USAGE) else {
        return Change::Report;
    };
    if p.len != 1 {
        return usage(c, USAGE);
    }
    let Some(input) = c.stdin else {
        c.log(Tone::Error, format_args!("tee reads piped input, e.g. ls | tee list.txt"));
        return Change::Report;
    };
    save(c, p.ops()[0], input.bytes(), p.has(b'a'));
    read_text(c, None, &mut |c, line| {
        show(c, Tone::Text, line);
        true
    });
    Change::Report
}

pub fn seq(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "seq [first [step]] last";
    const MAX: usize = 10_000;
    let mut v = [0i64; 3];
    let mut n = 0;
    for w in args.split_ascii_whitespace() {
        let Some(x) = w.parse::<i64>().ok().filter(|_| n < 3) else {
            return usage(c, USAGE);
        };
        v[n] = x;
        n += 1;
    }
    let (first, step, last) = match n {
        1 => (1, 1, v[0]),
        2 => (v[0], 1, v[1]),
        3 => (v[0], v[1], v[2]),
        _ => return usage(c, USAGE),
    };
    if step == 0 {
        c.log(Tone::Error, format_args!("The step cannot be 0."));
        return Change::Report;
    }
    let mut x = first;
    let mut count = 0;
    while (step > 0 && x <= last) || (step < 0 && x >= last) {
        if count == MAX {
            c.log(Tone::Muted, format_args!("Stopped after {MAX} numbers."));
            break;
        }
        c.log(Tone::Text, format_args!("{x}"));
        count += 1;
        let Some(next) = x.checked_add(step) else {
            break;
        };
        x = next;
    }
    Change::Report
}

pub fn yes(c: &mut Console, _: &Services, args: &str) -> Change {
    const MAX: usize = 1000;
    let text = if args.is_empty() { "y" } else { args };
    for _ in 0..MAX {
        c.log(Tone::Text, format_args!("{text}"));
    }

    Change::Report
}

pub fn basename(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "basename path [suffix]";
    let Some(p) = parse(c, args, b"", false, USAGE) else {
        return Change::Report;
    };
    if p.len == 0 || p.len > 2 {
        return usage(c, USAGE);
    }
    let path = p.ops()[0].trim_end_matches('/');
    let mut name = path.rsplit('/').next().unwrap_or("");
    if path.is_empty() {
        name = "/";
    }
    if let Some(&suffix) = p.ops().get(1) {
        if name.len() > suffix.len() && name.ends_with(suffix) {
            name = &name[..name.len() - suffix.len()];
        }
    }
    c.log(Tone::Text, format_args!("{name}"));
    Change::Report
}

pub fn dirname(c: &mut Console, _: &Services, args: &str) -> Change {
    let Some(p) = parse(c, args, b"", false, "dirname path") else {
        return Change::Report;
    };
    if p.len != 1 {
        return usage(c, "dirname path");
    }
    let path = p.ops()[0].trim_end_matches('/');
    let dir = match path.rfind('/') {
        None if p.ops()[0].starts_with('/') => "/",
        None => ".",
        Some(0) => "/",
        Some(i) => path[..i].trim_end_matches('/'),
    };
    c.log(Tone::Text, format_args!("{}", if dir.is_empty() { "/" } else { dir }));
    Change::Report
}

pub fn r#true(_: &mut Console, _: &Services, _: &str) -> Change {
    Change::Report
}

pub fn r#false(c: &mut Console, _: &Services, _: &str) -> Change {
    c.failed = true;
    Change::Report
}

pub fn sleep(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "sleep seconds (0.1 to 10)";
    let ms = match args.split_once('.') {
        Some((a, b)) if b.len() <= 3 => a
            .parse::<u64>()
            .ok()
            .zip(fraction_ms(b))
            .map(|(s, f)| s * 1000 + f),
        Some(_) => None,
        None => args.parse::<u64>().ok().map(|s| s * 1000),
    };
    let Some(ms) = ms else {
        return usage(c, USAGE);
    };
    if ms > 10_000 {
        c.log(Tone::Error, format_args!("sleep waits at most 10 seconds here (the desktop pauses meanwhile)."));
        return Change::Report;
    }
    let Some(start) = crate::timer::now_ms() else {
        c.log(Tone::Muted, format_args!("The clock is not calibrated, so sleep returns at once."));
        return Change::Report;
    };
    while crate::timer::now_ms().is_some_and(|now| now - start < ms) {
        core::hint::spin_loop();
    }
    Change::Report
}

/// Milliseconds in a decimal fraction of up to three digits ("5" is 500).
fn fraction_ms(digits: &str) -> Option<u64> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: u64 = digits.parse().ok()?;
    Some(v * [100, 10, 1][digits.len() - 1])
}

// ---------------------------------------------------------------------
// Programs: real ring-3 processes loaded from the disk (kernel/user).

/// The path a program name refers to: as given when it has a `/`,
/// otherwise in /bin.
fn program_path(c: &Console, name: &str) -> Option<Path> {
    if name.contains('/') {
        return resolve(&c.cwd, name.as_bytes());
    }
    let mut p = Path::ROOT;
    (p.push(b"bin") && p.push(name.as_bytes())).then_some(p)
}

/// Whether `name` is a program: a word naming a file in /bin, or a path
/// with a `/` (`/bin/cp`, `./hello`) naming a file. Runs without `run`.
pub fn is_program(cwd: &Path, name: &str) -> bool {
    let p = if name.contains('/') {
        match resolve(cwd, name.as_bytes()) {
            Some(p) => p,
            None => return false,
        }
    } else {
        if name.is_empty() || name.contains('.') {
            return false;
        }
        let mut p = Path::ROOT;
        if !(p.push(b"bin") && p.push(name.as_bytes())) {
            return false;
        }
        p
    };
    matches!(storage::with_fs(|fs| canonical(fs, &p)), Some(Ok((_, e))) if !e.dir)
}

/// Run a program with `words[0]` as its name. In the desktop it runs
/// alongside everything else: in the foreground of this Terminal, or in
/// the background with a final `&`. In a pipeline, or in the text
/// console, it runs to the end first.
pub fn exec(c: &mut Console, words: &[&str]) -> Change {
    let name = words[0];
    let background = words.len() > 1 && words[words.len() - 1] == "&";
    let words = if background { &words[..words.len() - 1] } else { words };
    // At the end of a pipeline (input from a pipe) it runs to the end too,
    // reading that input; otherwise it would wait for typed lines.
    if crate::user::is_async() && c.capture.is_none() && c.stdin.is_none() {
        let Some(path) = program_path(c, name) else {
            too_long(c, name);
            return Change::Report;
        };
        let mut argv: [&[u8]; ARGS] = [b""; ARGS];
        for (i, w) in words.iter().enumerate() {
            argv[i] = w.as_bytes();
        }
        match crate::user::spawn(c.cwd, &path, &argv[..words.len()], c.owner, background) {
            Err(e) => c.log(Tone::Error, format_args!("slc: {name}: {e}")),
            Ok(pid) if background => c.log(Tone::Text, format_args!("[{pid}] {pid}")),
            Ok(pid) => c.fg = Some(pid),
        }
        return Change::Report;
    }
    let Some(path) = program_path(c, name) else {
        too_long(c, name);
        return Change::Report;
    };
    let mut argv: [&[u8]; ARGS] = [b""; ARGS];
    for (i, w) in words.iter().enumerate() {
        argv[i] = w.as_bytes();
    }
    let mut pending = [0u8; LONG];
    let mut len = 0usize;
    let cwd = c.cwd;
    let stdin = c.stdin.map_or(&b""[..], |i| i.bytes());
    let result = crate::user::run(cwd, &path, &argv[..words.len()], stdin, &mut |bytes| {
        for &b in bytes {
            if b == b'\n' {
                show(c, Tone::Text, &pending[..len]);
                len = 0;
            } else if b != b'\r' {
                if len == LONG {
                    show(c, Tone::Text, &pending[..len]);
                    len = 0;
                }
                pending[len] = b;
                len += 1;
            }
        }
    });
    if len > 0 {
        show(c, Tone::Text, &pending[..len]);
    }
    match result {
        Err(e) => c.log(Tone::Error, format_args!("slc: {name}: {e}")),
        Ok(ran) => match ran.outcome {
            crate::user::Outcome::Exited(0) => {}
            // Like a shell: a non-zero status is silent but fails && chains.
            crate::user::Outcome::Exited(_) => c.failed = true,
            crate::user::Outcome::Faulted => {
                c.log(Tone::Error, format_args!("{name}: {}", Text(ran.message())));
            }
        },
    }
    Change::Report
}

pub fn ps(c: &mut Console, _: &Services, args: &str) -> Change {
    if !args.is_empty() {
        return usage(c, "ps");
    }
    c.log(Tone::Text, format_args!("  PID TTY      STAT     TIME CMD"));
    let hz = u64::from(crate::user::hz());
    let mut lines = [(0u32, ' ', 0u64, [0u8; 32], 0usize, 0u8); 16];
    let mut n = 0;
    crate::user::list(&mut |pid, stat, ticks, name, owner| {
        if n < lines.len() {
            let mut buf = [0u8; 32];
            let k = name.len().min(32);
            buf[..k].copy_from_slice(&name[..k]);
            lines[n] = (pid, stat, ticks, buf, k, owner);
            n += 1;
        }
    });
    for &(pid, stat, ticks, name, k, owner) in &lines[..n] {
        let secs = ticks / hz.max(1);
        c.log(
            Tone::Text,
            format_args!("{pid:>5} pts/{owner:<4} {stat:<4} {:>2}:{:02}:{:02} {}", secs / 3600, secs / 60 % 60, secs % 60, Text(&name[..k])),
        );
    }
    Change::Report
}

pub fn kill(c: &mut Console, _: &Services, args: &str) -> Change {
    let args = args.trim_start_matches("-9").trim();
    let Ok(pid) = args.parse::<u32>() else {
        return usage(c, "kill pid");
    };
    if !crate::user::kill(pid) {
        c.log(Tone::Error, format_args!("kill: ({pid}) - No such process"));
    }
    Change::Report
}

pub fn run(c: &mut Console, _: &Services, args: &str) -> Change {
    const USAGE: &str = "run program [arguments ...]";
    let (words, n) = match split(args) {
        Ok(v) => v,
        Err(problem) => {
            c.log(Tone::Error, format_args!("{problem}"));
            return Change::Report;
        }
    };
    if n == 0 {
        return usage(c, USAGE);
    }
    exec(c, &words[..n])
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
        assert!(out(&mut c, "cmp poem.txt copy.txt").is_empty());
        assert_eq!(out(&mut c, "cp poem.txt ./POEM.TXT"), ["poem.txt and ./POEM.TXT are the same file."]);
        assert!(out(&mut c, "mkdir -p sub/deeper").is_empty());
        assert!(out(&mut c, "mv copy.txt sub").is_empty());
        assert_eq!(out(&mut c, "ls"), ["\x1b[1;34msub\x1b[0m  poem.txt"]);
        assert_eq!(out(&mut c, "ls -l sub"), [std::format!("d {:>10}  deeper/", "-"), std::format!("- {:>10}  copy.txt", 38)]);
        assert!(out(&mut c, "cd sub").is_empty());
        assert_eq!(out(&mut c, "head -1 ../poem.txt"), ["one fish"]);
        assert!(out(&mut c, "touch \"new file.txt\"").is_empty());
        assert_eq!(out(&mut c, "find /unix-a -name *.TXT").len(), 3);
        assert_eq!(out(&mut c, "find").len(), 4);
        assert_eq!(out(&mut c, "rmdir ..")[0], "rmdir: ..: Directory not empty");
        assert_eq!(out(&mut c, "rm deeper"), ["rm: deeper: Is a directory"]);
        assert!(out(&mut c, "rm copy.txt \"new file.txt\"").is_empty());
        assert!(out(&mut c, "rmdir deeper").is_empty());
        assert!(out(&mut c, "ls").is_empty());
        assert_eq!(out(&mut c, "cat nope.txt"), ["cat: nope.txt: No such file or directory"]);
        assert_eq!(out(&mut c, "cd ../poem.txt"), ["cd: ../poem.txt: Not a directory"]);
        assert_eq!(out(&mut c, "cat ."), ["cat: .: Is a directory"]);
        assert!(out(&mut c, "cd").is_empty());
        assert_eq!(out(&mut c, "pwd"), ["/"]);
        assert!(out(&mut c, "mv /unix-a/poem.txt /unix-a/sub/moved.txt").is_empty());
        assert_eq!(out(&mut c, "ls /unix-a/sub"), ["moved.txt"]);
        assert_eq!(out(&mut c, "rm /"), ["rm: /: cannot remove the root folder"]);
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
        assert!(ls.iter().any(|l| l.contains("Documents")) && ls.iter().any(|l| l.contains("README.TXT")), "{ls:?}");
        // Columns fit the width and fill top to bottom.
        c.width.set(30);
        let narrow = out(&mut c, "ls /");
        assert!(narrow.len() > 1 && narrow.iter().all(|l| l.replace("\x1b[1;34m", "").replace("\x1b[0m", "").len() <= 30), "{narrow:?}");
        let wc = out(&mut c, "wc /README.TXT /Documents/../README.TXT");
        assert!(wc[2].ends_with("total"));
    }

    #[test]
    fn pipes_redirection_and_lists() {
        let mut c = Console::new();
        assert!(out(&mut c, "mkdir /unix-p").is_empty());
        assert!(out(&mut c, "cd /unix-p").is_empty());
        assert!(out(&mut c, "seq 5 > n.txt").is_empty());
        assert_eq!(out(&mut c, "cat n.txt"), ["1", "2", "3", "4", "5"]);
        assert!(out(&mut c, "seq 6 7 >> n.txt").is_empty());
        assert_eq!(out(&mut c, "wc < n.txt"), [std::format!("{:>7} {:>7} {:>7}", 7, 7, 14)]);
        assert_eq!(out(&mut c, "wc -l n.txt"), [std::format!("{:>7} n.txt", 7)]);
        assert_eq!(out(&mut c, "cat n.txt | sort -nr | head -3"), ["7", "6", "5"]);
        assert_eq!(out(&mut c, "cat n.txt | tail -2"), ["6", "7"]);
        assert_eq!(out(&mut c, "seq 3 | tr 123 abc"), ["a", "b", "c"]);
        assert_eq!(out(&mut c, "seq 2 2 7"), ["2", "4", "6"]);
        storage::with_fs(|fs| {
            let d = fs.open(b"/unix-p").unwrap();
            fs.write_file(d.cluster, b"fruit.txt", b"pear\napple\npear\nfig\napple\npear\n").unwrap();
        })
        .unwrap();
        let counted = [std::format!("{:>7} apple", 2), std::format!("{:>7} fig", 1), std::format!("{:>7} pear", 3)];
        assert_eq!(out(&mut c, "sort fruit.txt | uniq -c"), counted);
        assert_eq!(out(&mut c, "sort -u fruit.txt"), ["apple", "fig", "pear"]);
        assert_eq!(out(&mut c, "sort -r fruit.txt | uniq"), ["pear", "fig", "apple"]);
        assert_eq!(out(&mut c, "cat fruit.txt | grep -v pear | rev"), ["elppa", "gif", "elppa"]);
        assert_eq!(out(&mut c, "sed s/pear/plum/ fruit.txt | head -1"), ["plum"]);
        assert_eq!(out(&mut c, "sed -n 2p fruit.txt"), ["apple"]);
        assert_eq!(out(&mut c, "sed /p/d fruit.txt"), ["fig"]);
        assert_eq!(out(&mut c, "echo a,b,c | cut -d , -f 2-"), ["b,c"]);
        assert_eq!(out(&mut c, "echo hello | cut -c 2-4"), ["ell"]);
        assert_eq!(out(&mut c, "echo one | tee t.txt"), ["one"]);
        assert_eq!(out(&mut c, "cat t.txt"), ["one"]);
        assert_eq!(out(&mut c, "ls | grep fruit"), ["fruit.txt"]);
        assert_eq!(out(&mut c, "ls | wc -l"), [std::format!("{:>7}", 3)]);
        assert_eq!(out(&mut c, "yes | head -2"), ["y", "y"]);
        let words = [std::format!("{:>7} a", 1), std::format!("{:>7} b", 2), std::format!("{:>7} c", 1)];
        assert_eq!(out(&mut c, "echo b a c b | tr ' ' '\\n' | sort | uniq -c"), words);
        // Lists.
        assert!(out(&mut c, "false && echo no").is_empty());
        assert_eq!(out(&mut c, "false || echo yes"), ["yes"]);
        assert_eq!(out(&mut c, "true; echo a ; echo b"), ["a", "b"]);
        assert!(out(&mut c, "grep zzz fruit.txt && echo found").is_empty());
        assert_eq!(out(&mut c, "grep fig fruit.txt && echo found"), ["fig", "found"]);
        assert_eq!(out(&mut c, "cat nope.txt || echo fallback"), ["cat: nope.txt: No such file or directory", "fallback"]);
        assert_eq!(out(&mut c, "echo \"a | b\""), ["\"a | b\""]);
        // Paths and the odds and ends.
        assert_eq!(out(&mut c, "basename /a/b/song.wav .wav"), ["song"]);
        assert_eq!(out(&mut c, "dirname /a/b/song.wav"), ["/a/b"]);
        assert_eq!(out(&mut c, "dirname song"), ["."]);
        assert!(out(&mut c, "calc 6 | 1").iter().any(|l| l.contains('7')));
        assert_eq!(out(&mut c, "echo hi | | wc"), ["A command is missing next to |."]);
        assert_eq!(out(&mut c, "echo hi > a > b").len(), 1);
        assert!(out(&mut c, "sleep 11")[0].contains("at most 10"));
        assert!(out(&mut c, "tr a b")[0].contains("piped input"));
        assert!(out(&mut c, "sort < missing.txt")[0].contains("No such file"));
        assert!(fraction_ms("5") == Some(500) && fraction_ms("25") == Some(250) && fraction_ms("x").is_none());
    }
}
