use core::fmt::{self, Write};

use super::commands::{self, Services};
use crate::input::Key;

const INPUT: usize = 96;
/// A log line holds a full prompt behind its echo: the working folder
/// (up to 64 bytes shown) and "$ ".
const LINE: usize = INPUT + 2 + 64;
/// Lines the desktop Terminal keeps to scroll back through.
pub const SCROLLBACK: usize = 4000;
const LOG: usize = 48;
/// Help lists every command, so its panel holds more than the log.
const PANEL: usize = 96;
const HISTORY: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    Text,
    Muted,
    Accent,
    Success,
    Error,
    /// An echoed command line: "<folder>$ <command>".
    Command,
}

#[derive(Clone, Copy)]
pub struct Line {
    buf: [u8; LINE],
    len: usize,
    pub tone: Tone,
}

impl Line {
    pub const EMPTY: Self = Self {
        buf: [0; LINE],
        len: 0,
        tone: Tone::Text,
    };

    pub fn format(tone: Tone, args: fmt::Arguments<'_>) -> Self {
        let mut line = Self {
            tone,
            ..Self::EMPTY
        };
        let _ = line.write_fmt(args);
        line
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap_or("")
    }
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes().take(LINE - self.len) {
            // ESC is kept so the Terminal can colour text (SGR sequences).
            self.buf[self.len] = if byte.is_ascii_graphic() || byte == b' ' || byte == 0x1b {
                byte
            } else if byte == b'\t' {
                b' '
            } else {
                b'?'
            };
            self.len += 1;
        }
        Ok(())
    }
}

pub struct Lines<const N: usize> {
    entries: [Line; N],
    start: usize,
    pub len: usize,
}

// SAFETY: zero bytes are an empty line with Tone::Text (the first variant).
unsafe impl crate::arena::Zeroable for Line {}

/// The desktop Terminal's scrollback: a ring of lines in the RAM arena,
/// fed by `Console::log` alongside the short log.
#[derive(Clone, Copy)]
pub struct Tap {
    at: usize,
    cap: usize,
    start: usize,
    len: usize,
}

impl Tap {
    pub fn new(lines: &'static mut [Line]) -> Self {
        Self { at: lines.as_mut_ptr() as usize, cap: lines.len(), start: 0, len: 0 }
    }

    fn slot(&self, i: usize) -> *mut Line {
        (self.at as *mut Line).wrapping_add((self.start + i) % self.cap)
    }

    fn push(&mut self, line: Line) {
        if self.cap == 0 {
            return;
        }
        // SAFETY: the slots belong to this ring alone (carved from the arena).
        unsafe { *self.slot(self.len.min(self.cap - 1) + usize::from(self.len == self.cap)) = line };
        if self.len == self.cap {
            self.start = (self.start + 1) % self.cap;
        } else {
            self.len += 1;
        }
    }

    pub fn get(&self, i: usize) -> Option<&Line> {
        // SAFETY: as above; `i` is inside the ring.
        (i < self.len).then(|| unsafe { &*self.slot(i) })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Empty the ring, keeping its memory.
    pub fn reset(&mut self) {
        self.clear();
    }

    /// Add a line that is already in the short log.
    pub fn seed(&mut self, line: Line) {
        self.push(line);
    }

    fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }
}

impl<const N: usize> Lines<N> {
    const fn new() -> Self {
        Self {
            entries: [Line::EMPTY; N],
            start: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, line: Line) {
        self.entries[(self.start + self.len) % N] = line;
        if self.len == N {
            self.start = (self.start + 1) % N;
        } else {
            self.len += 1;
        }
    }

    pub fn get(&self, index: usize) -> Option<&Line> {
        (index < self.len).then(|| &self.entries[(self.start + index) % N])
    }

    fn clear(&mut self) {
        self.len = 0;
        self.start = 0;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Edit {
    bytes: [u8; INPUT],
    len: usize,
    pub cursor: usize,
}

impl Edit {
    pub const EMPTY: Self = Self {
        bytes: [0; INPUT],
        len: 0,
        cursor: 0,
    };

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(self.bytes()).unwrap_or("")
    }

    pub fn replace(&mut self, bytes: &[u8]) {
        self.len = bytes.len().min(INPUT);
        for (out, &byte) in self.bytes[..self.len].iter_mut().zip(bytes) {
            *out = if (b' '..=b'~').contains(&byte) {
                byte
            } else {
                b'?'
            };
        }
        self.cursor = self.len;
    }

    pub fn apply(&mut self, key: Key) -> bool {
        match key {
            Key::Char(byte @ b' '..=b'~') if self.len < INPUT => {
                self.bytes
                    .copy_within(self.cursor..self.len, self.cursor + 1);
                self.bytes[self.cursor] = byte;
                self.len += 1;
                self.cursor += 1;
            }
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.delete();
            }
            Key::Delete if self.cursor < self.len => self.delete(),
            Key::Left if self.cursor > 0 => self.cursor -= 1,
            Key::Right if self.cursor < self.len => self.cursor += 1,
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.len,
            // Ctrl+C keeps its terminal meaning: abandon the line.
            Key::Erase | Key::Copy => *self = Self::EMPTY,
            Key::Cut => {
                crate::clipboard::set(&self.bytes[..self.len]);
                *self = Self::EMPTY;
            }
            Key::Paste => {
                let mut clip = [0u8; INPUT];
                let n = crate::clipboard::get(&mut clip);
                for &byte in clip[..n].iter().take_while(|&&b| b != b'\n' && b != b'\r') {
                    if (b' '..=b'~').contains(&byte) && self.len < INPUT {
                        self.bytes.copy_within(self.cursor..self.len, self.cursor + 1);
                        self.bytes[self.cursor] = byte;
                        self.len += 1;
                        self.cursor += 1;
                    }
                }
            }
            Key::WordLeft => self.cursor = self.word_start(),
            Key::WordRight => self.cursor = self.word_end(),
            Key::EraseWord => {
                let start = self.word_start();
                self.bytes.copy_within(self.cursor..self.len, start);
                self.len -= self.cursor - start;
                self.cursor = start;
            }
            Key::EraseToEnd => self.len = self.cursor,
            _ => return false,
        }
        true
    }

    /// The start of the word at or before the cursor, as readline defines it.
    fn word_start(&self) -> usize {
        let head = &self.bytes[..self.cursor];
        let word = head
            .iter()
            .rposition(|&byte| byte != b' ')
            .map_or(0, |i| i + 1);
        head[..word]
            .iter()
            .rposition(|&byte| byte == b' ')
            .map_or(0, |i| i + 1)
    }

    fn word_end(&self) -> usize {
        let tail = &self.bytes[self.cursor..self.len];
        let gap = tail
            .iter()
            .position(|&byte| byte != b' ')
            .unwrap_or(tail.len());
        let word = tail[gap..]
            .iter()
            .position(|&byte| byte == b' ')
            .unwrap_or(tail.len() - gap);
        self.cursor + gap + word
    }

    fn delete(&mut self) {
        self.bytes
            .copy_within(self.cursor + 1..self.len, self.cursor);
        self.len -= 1;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum View {
    Activity,
    Help,
    History,
    System,
    Cpu,
    Memory,
    Boot,
    Devices,
    Map,
}

impl View {
    pub fn searchable(self) -> bool {
        matches!(self, Self::Help | Self::History)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Help => "command reference",
            Self::History => "command history",
            Self::System => "system overview",
            Self::Cpu => "processor",
            Self::Memory => "memory map",
            Self::Boot => "boot handoff",
            Self::Devices => "active interfaces",
            Self::Map => "physical memory map",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Theme {
    Graphite,
    Ember,
    Mono,
}

impl Theme {
    pub fn label(self) -> &'static str {
        match self {
            Self::Graphite => "graphite",
            Self::Ember => "ember",
            Self::Mono => "mono",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    None,
    Prompt,
    Panel,
    Report,
    Full,
    Halt,
    Reboot,
}

pub struct Console {
    pub prompt: Edit,
    pub filter: Edit,
    pub view: View,
    pub theme: Theme,
    pub zoom: u32,
    pub scroll: usize,
    pub selected: usize,
    pub hint: Line,
    log: Lines<LOG>,
    panel: Lines<PANEL>,
    history: Lines<HISTORY>,
    recalled: Option<usize>,
    draft: Edit,
    pub fresh: usize,
    /// The working folder for the file commands.
    pub cwd: super::unix::Path,
    /// While set (inside a pipeline or redirection), text lines go here
    /// instead of the screen; Muted and Error lines still show.
    pub capture: Option<super::unix::Capture>,
    /// The previous pipeline stage's output, for commands that read input.
    pub stdin: Option<super::unix::Input>,
    /// Set when the last command reported an error (or `false`/`grep` failed).
    pub failed: bool,
    /// Long scrollback, when the owner gave the console one.
    pub tap: Option<Tap>,
    /// The command running now, for error messages ("cat: x: ...").
    pub current: &'static str,
    /// The program running in the foreground, which gets typed lines.
    pub fg: Option<u32>,
    /// Which Terminal window this console is (programs report to it).
    pub owner: u8,
    /// A program's unfinished output line.
    out_line: [u8; 256],
    out_len: usize,
    /// Characters per line where the console is shown (the Terminal
    /// updates it as it draws), so `ls` can lay out columns.
    pub width: core::cell::Cell<usize>,
}

/// The quote character that opens the word at `at`.
fn text_quote(edit: &Edit, at: usize) -> u8 {
    match edit.bytes().get(at) {
        Some(&q @ (b'"' | b'\'')) => q,
        _ => b'"',
    }
}

impl Console {
    pub fn new() -> Self {
        Self {
            prompt: Edit::EMPTY,
            filter: Edit::EMPTY,
            view: View::Activity,
            theme: Theme::Graphite,
            zoom: 1,
            scroll: 0,
            selected: 0,
            hint: Line::EMPTY,
            log: Lines::new(),
            panel: Lines::new(),
            history: Lines::new(),
            recalled: None,
            draft: Edit::EMPTY,
            fresh: 0,
            cwd: super::unix::Path::ROOT,
            capture: None,
            stdin: None,
            failed: false,
            tap: None,
            current: "slc",
            width: core::cell::Cell::new(96),
            fg: None,
            owner: 0,
            out_line: [0; 256],
            out_len: 0,
        }
    }

    pub fn rows(&self) -> usize {
        if self.view == View::Activity {
            self.tap.map_or(self.log.len, |t| t.len())
        } else {
            self.panel.len
        }
    }

    pub fn row(&self, index: usize) -> Option<&Line> {
        if self.view == View::Activity {
            match &self.tap {
                Some(tap) => tap.get(index),
                None => self.log.get(index),
            }
        } else {
            self.panel.get(index)
        }
    }

    pub fn log(&mut self, tone: Tone, args: fmt::Arguments<'_>) {
        if tone == Tone::Error {
            self.failed = true;
        }
        if !matches!(tone, Tone::Error | Tone::Muted) {
            if let Some(capture) = self.capture.as_mut() {
                capture.line(args);
                return;
            }
        }
        let line = Line::format(tone, args);
        if let Some(tap) = self.tap.as_mut() {
            tap.push(line);
        }
        self.log.push(line);
        self.fresh += 1;
    }

    pub fn detail(&mut self, tone: Tone, args: fmt::Arguments<'_>) {
        self.panel.push(Line::format(tone, args));
    }

    pub fn open(&mut self, view: View) {
        self.view = view;
        self.scroll = 0;
        self.selected = 0;
        self.filter = Edit::EMPTY;
        self.panel.clear();
    }

    pub fn clear(&mut self) -> Change {
        self.open(View::Activity);
        self.log.clear();
        if let Some(tap) = self.tap.as_mut() {
            tap.clear();
        }
        self.scroll = 0;
        self.fresh = 0;
        Change::Report
    }

    pub fn help(&mut self, query: &str) -> Change {
        self.open(View::Help);
        self.filter.replace(query.as_bytes());
        self.refresh_help();
        Change::Report
    }

    fn refresh_help(&mut self) {
        self.panel.clear();
        for priority in 0..4 {
            for command in commands::REGISTRY {
                let query = self.filter.bytes();
                let name = command.name.as_bytes();
                let rank = if name.eq_ignore_ascii_case(query) {
                    0
                } else if name
                    .get(..query.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(query))
                {
                    1
                } else if subsequence(name, query) {
                    2
                } else if matches_text(command.description.as_bytes(), query) {
                    3
                } else {
                    continue;
                };
                if rank == priority {
                    self.detail(
                        Tone::Text,
                        format_args!("{:<20} {}", command.usage, command.description),
                    );
                }
            }
        }
        self.finish_search("No matching commands.");
    }

    pub fn history(&mut self) -> Change {
        self.open(View::History);
        self.refresh_history();
        Change::Report
    }

    fn refresh_history(&mut self) {
        self.panel.clear();
        for index in (0..self.history.len).rev() {
            let line = *self.history.get(index).unwrap();
            if matches_text(line.bytes(), self.filter.bytes()) {
                self.panel.push(line);
            }
        }
        self.finish_search("No matching history.");
    }

    fn finish_search(&mut self, empty: &str) {
        if self.panel.len == 0 {
            self.detail(Tone::Muted, format_args!("{empty}"));
        }
        self.selected = 0;
    }

    pub fn suggestion(&self) -> Option<&[u8]> {
        let typed = self.prompt.bytes();
        if typed.is_empty() || self.prompt.cursor != typed.len() {
            return None;
        }
        let starts = |candidate: &[u8]| {
            candidate.len() > typed.len() && candidate[..typed.len()].eq_ignore_ascii_case(typed)
        };
        (0..self.history.len)
            .rev()
            .filter_map(|index| self.history.get(index).map(Line::bytes))
            .chain(
                commands::REGISTRY
                    .iter()
                    .map(|command| command.name.as_bytes()),
            )
            .find(|candidate| starts(candidate))
            .map(|candidate| &candidate[typed.len()..])
    }

    fn recall(&mut self, older: bool) {
        let next = match (older, self.recalled) {
            (true, Some(index)) => index.checked_sub(1).or(Some(0)),
            (true, None) => {
                self.draft = self.prompt;
                self.history.len.checked_sub(1)
            }
            (false, Some(index)) if index + 1 < self.history.len => Some(index + 1),
            (false, Some(_)) => {
                self.prompt = self.draft;
                None
            }
            (false, None) => None,
        };
        self.recalled = next;
        if let Some(line) = next.and_then(|index| self.history.get(index)) {
            self.prompt.replace(line.bytes());
        }
    }

    fn submit(&mut self, services: &Services) -> Change {
        let input = core::mem::replace(&mut self.prompt, Edit::EMPTY);
        let text = input.text().trim_ascii();
        self.recalled = None;
        self.scroll = 0;
        if text.is_empty() {
            return Change::Prompt;
        }
        if self
            .history
            .len
            .checked_sub(1)
            .and_then(|i| self.history.get(i))
            .map(Line::text)
            != Some(text)
        {
            self.history
                .push(Line::format(Tone::Text, format_args!("{text}")));
        }
        self.echo(text, "");
        commands::run(self, services, text)
    }

    /// Text a program wrote: whole lines go to the log.
    pub fn program_output(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' || self.out_len == self.out_line.len() {
                let n = self.out_len;
                let line = self.out_line;
                self.log(Tone::Text, format_args!("{}", super::unix::Text(&line[..n])));
                self.out_len = 0;
                if b == b'\n' {
                    continue;
                }
            }
            if b != b'\r' {
                self.out_line[self.out_len] = b;
                self.out_len += 1;
            }
        }
    }

    /// Program `pid` ended: finish its last line and report how.
    pub fn program_ended(&mut self, pid: u32, name: &[u8], outcome: crate::user::Outcome, message: &[u8], background: bool) {
        if self.out_len > 0 {
            self.program_output(b"\n");
        }
        let name = core::str::from_utf8(name).unwrap_or("?");
        if outcome == crate::user::Outcome::Faulted {
            self.log(Tone::Error, format_args!("{name}: {}", super::unix::Text(message)));
        }
        if self.fg == Some(pid) {
            self.fg = None;
            self.failed = outcome != crate::user::Outcome::Exited(0);
        } else if background {
            self.log(Tone::Text, format_args!("[{pid}]+  Done    {name}"));
        }
    }

    /// A key while a foreground program runs: Enter sends the line to it,
    /// Ctrl+C stops it, Ctrl+D ends its input; other keys edit the line.
    pub fn foreground_key(&mut self, pid: u32, key: Key) -> Change {
        match key {
            Key::Copy if crate::user::interrupt(pid) => {
                // Its children stopped; the program itself (a shell) goes on.
                self.prompt = Edit::EMPTY;
                if self.out_len > 0 {
                    self.program_output(b"\n");
                }
                self.log(Tone::Text, format_args!("^C"));
            }
            Key::Copy => {
                self.prompt = Edit::EMPTY;
                if self.out_len > 0 {
                    self.program_output(b"\n");
                }
                self.log(Tone::Text, format_args!("^C"));
                self.fg = None;
                self.failed = true;
            }
            Key::Enter => {
                let edit = self.prompt;
                self.prompt = Edit::EMPTY;
                self.log(Tone::Text, format_args!("{}", edit.text()));
                crate::user::input(pid, edit.text().as_bytes());
                crate::user::input(pid, b"\n");
            }
            Key::Eof => crate::user::eof(pid),
            key => {
                self.prompt.apply(key);
            }
        }
        self.scroll = 0;
        Change::Report
    }

    /// The completion hint under the prompt, if any.
    pub fn hint_line(&self) -> Option<&Line> {
        (!self.hint.bytes().is_empty()).then_some(&self.hint)
    }

    /// Log a command line as the prompt showed it: "<folder># <text>"
    /// (root's prompt ends in #).
    fn echo(&mut self, text: &str, tail: &str) {
        let cwd = self.cwd;
        let folder = core::str::from_utf8(cwd.bytes()).unwrap_or("/");
        // Long folders keep their end, which says the most.
        let folder = &folder[folder.len().saturating_sub(64)..];
        self.log(Tone::Command, format_args!("{folder}# {text}{tail}"));
    }

    /// Complete a path in the last word: the folder part as typed, the
    /// name part matched without regard to case.
    fn complete_path(&mut self) -> bool {
        let mut edit = self.prompt;
        let text = edit.text();
        // The last word starts after the last space outside quotes.
        let mut word_start = 0;
        let mut quote = 0u8;
        for (i, b) in text.bytes().enumerate() {
            if quote != 0 {
                if b == quote {
                    quote = 0;
                }
            } else if b == b'"' || b == b'\'' {
                quote = b;
            } else if b == b' ' {
                word_start = i + 1;
            }
        }
        let quoted = matches!(text.as_bytes().get(word_start), Some(b'"' | b'\''));
        let body_start = word_start + usize::from(quoted);
        let word = &text[body_start..];
        let (dir_part, name_part) = match word.rfind('/') {
            Some(i) => (&word[..=i], &word[i + 1..]),
            None => ("", word),
        };
        let Some(dir) = super::unix::resolve(&self.cwd, if dir_part.is_empty() { b"." } else { dir_part.as_bytes() }) else {
            return false;
        };
        let mut names = [[0u8; 64]; 24];
        let mut lens = [0usize; 24];
        let mut dirs = [false; 24];
        let mut count = 0;
        let mut total = 0;
        let found = crate::storage::with_fs(|fs| {
            let Ok((_, e)) = super::unix::canonical(fs, &dir) else {
                return;
            };
            if !e.dir {
                return;
            }
            let _ = fs.walk(e.cluster, &mut |item| {
                let name = item.name();
                if name.len() >= name_part.len() && name[..name_part.len()].eq_ignore_ascii_case(name_part.as_bytes()) {
                    total += 1;
                    if count < names.len() && name.len() <= 64 {
                        names[count][..name.len()].copy_from_slice(name);
                        lens[count] = name.len();
                        dirs[count] = item.dir;
                        count += 1;
                    }
                }
                true
            });
        });
        if found.is_none() || count == 0 {
            return false;
        }
        let first = &names[0][..lens[0]];
        let common = (1..count).fold(lens[0], |n, i| {
            first.iter().zip(&names[i][..lens[i]]).take(n).take_while(|(a, b)| a.eq_ignore_ascii_case(b)).count()
        });
        // Replace the typed name with the shared (on-disk) spelling,
        // opening a quote first when it has a space.
        let mut begin = body_start + dir_part.len();
        let need_quote = !quoted && first[..common].contains(&b' ');
        if begin + common + 3 > INPUT {
            return false;
        }
        if need_quote {
            edit.bytes.copy_within(word_start..begin, word_start + 1);
            edit.bytes[word_start] = b'"';
            begin += 1;
        }
        edit.bytes[begin..begin + common].copy_from_slice(&first[..common]);
        edit.len = begin + common;
        edit.cursor = edit.len;
        if count == 1 {
            if dirs[0] {
                edit.apply(Key::Char(b'/'));
            } else {
                if quoted || need_quote {
                    let close = if quoted { text_quote(&edit, word_start) } else { b'"' };
                    edit.apply(Key::Char(close));
                }
                edit.apply(Key::Char(b' '));
            }
        }
        self.prompt = edit;
        if count > 1 {
            let mut hint = Line::EMPTY;
            hint.tone = Tone::Accent;
            for i in 0..count {
                if i != 0 {
                    let _ = hint.write_str("  ");
                }
                let _ = hint.write_str(core::str::from_utf8(&names[i][..lens[i]]).unwrap_or("?"));
                if dirs[i] {
                    let _ = hint.write_str("/");
                }
            }
            if total > count {
                let _ = hint.write_fmt(format_args!("  (+{})", total - count));
            }
            self.hint = hint;
        }
        true
    }

    fn complete(&mut self) {
        let mut edit = self.prompt;
        if edit.cursor != edit.len {
            return;
        }
        let mut words = edit.text().splitn(2, ' ');
        let first = words.next().unwrap_or("");
        let rest = words.next();
        let mut names: [&str; 24] = [""; 24];
        let mut count = 0;
        commands::complete(first, rest, |match_name| {
            if count < names.len() {
                names[count] = match_name;
                count += 1;
            }
        });
        if count == 0 {
            // Arguments (and names with a /) complete as paths.
            if (rest.is_some() || first.contains('/')) && self.complete_path() {
                return;
            }
            // Like a shell: nothing to offer, nothing printed.
            self.hint = Line::EMPTY;
            return;
        }
        let command_name = rest.is_none();
        let begin = rest.map_or(0, |_| first.len() + 1);
        let common = names[..count].iter().fold(names[0].len(), |length, name| {
            names[0]
                .bytes()
                .zip(name.bytes())
                .take(length)
                .take_while(|(a, b)| a == b)
                .count()
        });
        edit.cursor = begin + common.min(INPUT - begin);
        edit.len = edit.cursor;
        edit.bytes[begin..edit.len].copy_from_slice(&names[0].as_bytes()[..edit.len - begin]);
        if command_name && count == 1 && edit.len < INPUT {
            edit.apply(Key::Char(b' '));
        }
        self.prompt = edit;
        if count > 1 {
            let mut hint = Line::EMPTY;
            hint.tone = Tone::Accent;
            for (index, name) in names[..count].iter().enumerate() {
                if index != 0 {
                    let _ = hint.write_str("  /  ");
                }
                let _ = hint.write_str(name);
            }
            self.hint = hint;
        }
    }

    pub fn event(&mut self, key: Key, services: &Services) -> Change {
        self.fresh = 0;
        self.hint = Line::EMPTY;
        match key {
            Key::Palette => return self.help(""),
            Key::SearchHistory => return self.history(),
            _ => {}
        }
        if let Key::Function(number) = key {
            return match number {
                1 => self.help(""),
                2 => commands::run(self, services, "sysinfo"),
                3 => commands::run(self, services, "cpu"),
                4 => commands::run(self, services, "memory"),
                _ => Change::None,
            };
        }
        if key == Key::Clear {
            return self.clear();
        }
        // Ctrl+C abandons the line, and shows that it did, as shells do.
        if self.view == View::Activity && matches!(key, Key::Copy | Key::Erase) && self.prompt.len > 0 {
            let edit = self.prompt;
            self.echo(edit.text(), "^C");
            self.prompt = Edit::EMPTY;
            self.recalled = None;
            self.scroll = 0;
            return Change::Report;
        }
        if self.view != View::Activity {
            return self.view_event(key);
        }
        match key {
            Key::Enter => self.submit(services),
            Key::Right if self.suggestion().is_some() => {
                let mut edit = self.prompt;
                for &byte in self.suggestion().unwrap() {
                    edit.apply(Key::Char(byte));
                }
                self.prompt = edit;
                self.recalled = None;
                Change::Prompt
            }
            Key::Tab => {
                self.complete();
                Change::Prompt
            }
            Key::Up | Key::Down => {
                self.recall(key == Key::Up);
                Change::Prompt
            }
            Key::PageUp | Key::PageDown => {
                self.scroll = scroll(self.scroll, self.rows(), key == Key::PageUp, 12);
                Change::Panel
            }
            Key::Escape => {
                self.prompt = Edit::EMPTY;
                self.recalled = None;
                Change::Prompt
            }
            key => {
                if self.prompt.apply(key) {
                    Change::Prompt
                } else {
                    Change::None
                }
            }
        }
    }

    fn view_event(&mut self, key: Key) -> Change {
        if key == Key::Escape {
            self.open(View::Activity);
            return Change::Panel;
        }
        if self.view.searchable() {
            match key {
                Key::Enter => {
                    let Some(line) = self.panel.get(self.selected) else {
                        return Change::None;
                    };
                    if line.tone == Tone::Muted {
                        return Change::None;
                    }
                    let bytes = if self.view == View::Help {
                        line.text()
                            .split_ascii_whitespace()
                            .next()
                            .unwrap_or("")
                            .as_bytes()
                    } else {
                        line.bytes()
                    };
                    self.prompt.replace(bytes);
                    if self.view == View::Help {
                        self.prompt.apply(Key::Char(b' '));
                    }
                    self.recalled = None;
                    self.open(View::Activity);
                    return Change::Panel;
                }
                Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                    self.selected = scroll(
                        self.selected,
                        self.rows(),
                        matches!(key, Key::Down | Key::PageDown),
                        if matches!(key, Key::PageUp | Key::PageDown) {
                            5
                        } else {
                            1
                        },
                    );
                    return Change::Panel;
                }
                key if self.filter.apply(key) => {
                    if self.view == View::Help {
                        self.refresh_help();
                    } else {
                        self.refresh_history();
                    }
                    return Change::Panel;
                }
                _ => return Change::None,
            }
        }
        match key {
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                self.scroll = scroll(
                    self.scroll,
                    self.rows(),
                    matches!(key, Key::Down | Key::PageDown),
                    if matches!(key, Key::PageUp | Key::PageDown) {
                        5
                    } else {
                        1
                    },
                );
                Change::Panel
            }
            _ => Change::None,
        }
    }
}

fn scroll(offset: usize, len: usize, forward: bool, step: usize) -> usize {
    if forward {
        (offset + step).min(len.saturating_sub(1))
    } else {
        offset.saturating_sub(step)
    }
}

fn matches_text(text: &[u8], query: &[u8]) -> bool {
    query.is_empty()
        || text
            .windows(query.len())
            .any(|part| part.eq_ignore_ascii_case(query))
}

fn subsequence(text: &[u8], query: &[u8]) -> bool {
    let mut chars = text.iter();
    query
        .iter()
        .all(|needle| chars.by_ref().any(|ch| ch.eq_ignore_ascii_case(needle)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_respects_limits_and_insertion_point() {
        let mut edit = Edit::EMPTY;
        for _ in 0..INPUT {
            assert!(edit.apply(Key::Char(b'a')));
        }
        assert!(!edit.apply(Key::Char(b'b')));
        edit.apply(Key::Home);
        edit.apply(Key::Delete);
        edit.apply(Key::Char(b'b'));
        assert_eq!(edit.bytes()[0], b'b');
        assert_eq!(edit.bytes().len(), INPUT);
        edit.apply(Key::Backspace);
        assert_eq!(edit.bytes()[0], b'a');
    }

    #[test]
    fn word_motion_and_erasure_follow_readline() {
        let mut edit = Edit::EMPTY;
        edit.replace(b"echo  alpha beta ");
        for (key, text, cursor) in [
            (Key::WordLeft, "echo  alpha beta ", 12),
            (Key::WordLeft, "echo  alpha beta ", 6),
            (Key::EraseWord, "alpha beta ", 0),
            (Key::WordLeft, "alpha beta ", 0),
            (Key::WordRight, "alpha beta ", 5),
            (Key::WordRight, "alpha beta ", 10),
            (Key::EraseWord, "alpha  ", 6),
            (Key::WordRight, "alpha  ", 7),
            (Key::WordRight, "alpha  ", 7),
            (Key::Home, "alpha  ", 0),
            (Key::Right, "alpha  ", 1),
            (Key::EraseToEnd, "a", 1),
            (Key::EraseWord, "", 0),
            (Key::EraseWord, "", 0),
        ] {
            assert!(edit.apply(key));
            assert_eq!((edit.text(), edit.cursor), (text, cursor), "{key:?}");
        }
    }

    #[test]
    fn history_preserves_the_draft() {
        let mut model = Console::new();
        let system = Services::default();
        model.prompt.replace(b"echo first");
        assert_eq!(model.event(Key::Enter, &system), Change::Report);
        model.prompt.replace(b"unfinished");
        model.event(Key::Up, &system);
        assert_eq!(model.prompt.bytes(), b"echo first");
        model.event(Key::Down, &system);
        assert_eq!(model.prompt.bytes(), b"unfinished");
    }

    #[test]
    fn deterministic_completion_and_empty_input() {
        let system = Services::default();
        let mut model = Console::new();
        assert_eq!(model.event(Key::Enter, &system), Change::Prompt);
        assert_eq!(model.rows(), 0);
        model.prompt.replace(b"sys");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"sysinfo ");
        model.prompt.replace(b"theme e");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"theme ember");
    }

    #[test]
    fn completion_ignores_case_like_command_lookup() {
        let system = Services::default();
        let mut model = Console::new();
        model.prompt.replace(b"SYS");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"sysinfo ");
        model.prompt.replace(b"Theme E");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"Theme ember");
        assert_eq!(model.event(Key::Enter, &system), Change::Full);
        assert_eq!(model.theme, Theme::Ember);
    }

    #[test]
    fn tab_completes_paths_and_quotes_names_with_spaces() {
        let system = Services::default();
        let mut model = Console::new();
        model.prompt.replace(b"cat /doc");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"cat /Documents/");
        model.prompt.replace(b"cat /Documents/w");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"cat \"/Documents/Welcome notes.txt\" ");
        model.prompt.replace(b"ls /Music/zzz");
        model.event(Key::Tab, &system);
        assert_eq!(model.prompt.bytes(), b"ls /Music/zzz");
        assert!(model.hint_line().is_none());
        model.prompt.replace(b"cat /Documents/");
        model.event(Key::Tab, &system);
        assert!(model.hint_line().is_some_and(|h| h.text().contains("To do.md")), "{:?}", model.hint_line().map(|h| h.text()));
    }

    #[test]
    fn a_full_prompt_is_echoed_without_truncation() {
        let system = Services::default();
        let mut model = Console::new();
        let mut input = [b'x'; INPUT];
        input[..5].copy_from_slice(b"echo ");
        model.prompt.replace(&input);
        model.event(Key::Enter, &system);
        assert_eq!(model.row(0).unwrap().tone, Tone::Command);
        assert_eq!(&model.row(0).unwrap().bytes()[..3], b"/# ");
        assert_eq!(&model.row(0).unwrap().bytes()[3..], input);
        assert_eq!(model.row(1).unwrap().bytes(), &input[5..]);
    }

    #[test]
    fn palette_stages_confirmation_commands_without_running_them() {
        let mut state = Console::new();
        let services = Services::default();
        state.help("hlt");
        assert!(state.row(0).unwrap().text().starts_with("halt "));
        assert_eq!(state.event(Key::Enter, &services), Change::Panel);
        assert_eq!(state.prompt.bytes(), b"halt ");
        assert_eq!(state.rows(), 0);
        assert_eq!(state.event(Key::Enter, &services), Change::Report);
    }

    #[test]
    fn palette_ranks_names_before_description_matches() {
        let mut state = Console::new();
        state.help("memory");
        assert!(state.row(0).unwrap().text().starts_with("memory "));
    }

    #[test]
    fn log_overwrites_the_oldest_entry() {
        let mut log = Lines::<2>::new();
        for n in 1..4 {
            log.push(Line::format(Tone::Text, format_args!("{n}")));
        }
        assert_eq!(log.get(0).unwrap().text(), "2");
        assert_eq!(log.get(1).unwrap().text(), "3");
        assert!(log.get(2).is_none());
    }

    #[test]
    fn the_line_editor_cuts_and_pastes_through_the_clipboard() {
        let mut line = Edit::EMPTY;
        for b in b"echo hi" {
            line.apply(Key::Char(*b));
        }
        line.apply(Key::Cut);
        assert_eq!(line.text(), "");
        line.apply(Key::Paste);
        line.apply(Key::Paste);
        assert_eq!(line.text(), "echo hiecho hi");
        // Ctrl+C keeps its terminal meaning: abandon the line.
        line.apply(Key::Copy);
        assert_eq!(line.text(), "");
        crate::clipboard::set(b"ls\nrm -rf /");
        line.apply(Key::Paste);
        assert_eq!(line.text(), "ls", "a paste stops at the first line break");
    }
}
