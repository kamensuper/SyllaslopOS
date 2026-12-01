//! The Syllaslop Media Player: plays WAV files from the disk through the
//! sound card. A deck with the track, time and a live visualizer, a seek
//! bar, transport buttons, volume, repeat and shuffle, and a playlist of
//! the other WAV files in the same folder. Skins and visualizer styles
//! make it your own.

use super::apps::Reply;
use super::theme::{self, LINE, SHEEN};
use crate::audio::{self, Buffer, FRAMES, RATE};
use crate::graphics::{mix, Color, Rect, BODY, SMALL};
use crate::input::Key;
use crate::storage::{self, Entry};
use super::canvas::{Painter, Style};

const TRACKS: usize = 48;
const BARS: usize = 32;

/// The PCM layout of a WAV file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wav {
    pub rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub data: u32,
    pub len: u32,
    /// 32-bit IEEE float samples instead of integers.
    pub float: bool,
}

impl Wav {
    pub fn frame(&self) -> u32 {
        self.channels as u32 * self.bits as u32 / 8
    }
    pub fn seconds(&self) -> u32 {
        self.len / (self.rate * self.frame()).max(1)
    }
}

/// Parse the header of a PCM WAV (8 or 16 bit, mono or stereo).
pub fn parse_wav(head: &[u8]) -> Result<Wav, &'static str> {
    if head.len() < 12 || &head[..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("This is not a WAV file.");
    }
    let mut at = 12;
    let mut fmt = None;
    while at + 8 <= head.len() {
        let id = &head[at..at + 4];
        let size = u32::from_le_bytes([head[at + 4], head[at + 5], head[at + 6], head[at + 7]]);
        let body = at + 8;
        if id == b"fmt " && body + 16 <= head.len() {
            let h = &head[body..];
            let format = u16::from_le_bytes([h[0], h[1]]);
            let channels = u16::from_le_bytes([h[2], h[3]]);
            let rate = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
            let bits = u16::from_le_bytes([h[14], h[15]]);
            // WAVE_FORMAT_EXTENSIBLE names the real format in its sub-format GUID.
            let format = if format == 0xfffe && size >= 40 && body + 26 <= head.len() {
                u16::from_le_bytes([h[24], h[25]])
            } else {
                format
            };
            let float = format == 3;
            if format != 1 && !float {
                return Err("Only uncompressed (PCM or float) WAV files can be played.");
            }
            let bits_ok = if float { bits == 32 } else { matches!(bits, 8 | 16 | 24 | 32) };
            if !(1..=2).contains(&channels) || !bits_ok || !(4000..=96000).contains(&rate) {
                return Err("This WAV layout is not supported (8/16/24/32-bit or float, mono/stereo).");
            }
            fmt = Some((rate, channels, bits, float));
        } else if id == b"data" {
            let (rate, channels, bits, float) = fmt.ok_or("The WAV file has no format chunk.")?;
            return Ok(Wav { rate, channels, bits, data: body as u32, len: size, float });
        }
        at = body + size as usize + (size as usize & 1);
    }
    Err("The WAV file has no sound data.")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Visual {
    Bars,
    Mirror,
    Scope,
}

/// A player skin: the deck's colours.
#[derive(Clone, Copy)]
pub struct Skin {
    pub name: &'static str,
    pub top: Color,
    pub bottom: Color,
    pub ink: Color,
    pub dim: Color,
    pub low: Color,
    pub high: Color,
}

pub const SKINS: [Skin; 5] = [
    Skin { name: "Midnight", top: Color(34, 40, 64), bottom: Color(12, 14, 26), ink: Color(232, 238, 255), dim: Color(130, 140, 176), low: Color(64, 140, 255), high: Color(150, 230, 255) },
    Skin { name: "Sunset", top: Color(92, 36, 64), bottom: Color(32, 12, 30), ink: Color(255, 236, 222), dim: Color(206, 150, 160), low: Color(255, 110, 70), high: Color(255, 214, 100) },
    Skin { name: "Mint", top: Color(22, 72, 66), bottom: Color(8, 28, 30), ink: Color(226, 255, 244), dim: Color(130, 190, 176), low: Color(40, 200, 140), high: Color(190, 255, 170) },
    Skin { name: "Graphite", top: Color(70, 70, 76), bottom: Color(26, 26, 30), ink: Color(244, 244, 244), dim: Color(160, 160, 166), low: Color(200, 200, 210), high: Color(255, 255, 255) },
    Skin { name: "Paper", top: Color(250, 247, 238), bottom: Color(226, 220, 204), ink: Color(30, 30, 36), dim: Color(120, 112, 100), low: Color(60, 90, 180), high: Color(200, 70, 60) },
];

pub struct Media {
    folder: [u8; 256],
    folder_len: usize,
    tracks: [Option<Entry>; TRACKS],
    count: usize,
    current: Option<usize>,
    wav: Option<Wav>,
    pos: u32,
    phase: u32,
    pub playing: bool,
    pub volume: u8,
    pub repeat: bool,
    pub shuffle: bool,
    pub visual: Visual,
    pub skin: usize,
    levels: [u8; BARS],
    scope: [i8; 128],
    message: [u8; 96],
    message_len: usize,
    seed: u32,
    frames_out: u32,
    /// A tracker module playing from MODULE (instead of a WAV stream).
    tracker: Option<audio::tracker::Player>,
    module_len: usize,
}

/// The module being played: tracker songs are small, so they are read
/// whole and mixed from memory.
const MODULE_MAX: usize = 1 << 20;
static mut MODULE: [u8; MODULE_MAX] = [0; MODULE_MAX];

fn module_bytes() -> &'static mut [u8; MODULE_MAX] {
    // SAFETY: only the Media Player touches it, on the desktop's one thread.
    unsafe { &mut *core::ptr::addr_of_mut!(MODULE) }
}

fn is_track(e: &Entry) -> bool {
    let ext = e.extension();
    ext.eq_ignore_ascii_case(b"wav") || ext.eq_ignore_ascii_case(b"mod")
}

// Layout.
fn deck(c: Rect) -> Rect {
    Rect::new(c.x, c.y, c.w, 196)
}
fn visual_area(c: Rect) -> Rect {
    let d = deck(c);
    Rect::new(d.x + 16, d.y + 62, d.w.saturating_sub(32), 84)
}
fn seek(c: Rect) -> Rect {
    let d = deck(c);
    Rect::new(d.x + 16, d.y + 160, d.w.saturating_sub(32), 10)
}
fn controls(c: Rect) -> Rect {
    Rect::new(c.x, c.y + 196, c.w, 52)
}
/// Transport buttons: previous, play/pause, stop, next.
pub fn transport(c: Rect, i: usize) -> Rect {
    let r = controls(c);
    let w = if i == 1 { 52 } else { 40 };
    let x = r.x + 14 + [0, 46, 104, 150][i];
    Rect::new(x, r.y + 8 + if i == 1 { 0 } else { 6 }, w, if i == 1 { 36 } else { 28 })
}
/// Toggles: repeat, shuffle, visualizer, skin.
pub fn toggle(c: Rect, i: usize) -> Rect {
    let r = controls(c);
    Rect::new(r.x + 206 + i as u32 * 70, r.y + 14, 64, 24)
}
fn volume_bar(c: Rect) -> Rect {
    let r = controls(c);
    Rect::new(r.right().saturating_sub(120), r.y + 22, 100, 8)
}
fn playlist(c: Rect) -> Rect {
    Rect::new(c.x, c.y + 248, c.w, c.h.saturating_sub(248))
}
fn track_row(c: Rect, i: usize) -> Rect {
    let p = playlist(c);
    Rect::new(p.x + 8, p.y + 26 + i as u32 * 22, p.w.saturating_sub(16), 22)
}

fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

fn clock_text(seconds: u32, out: &mut [u8]) -> usize {
    let mut n = crate::web::format_number((seconds / 60) as i64, out);
    out[n] = b':';
    n += 1;
    out[n] = b'0' + (seconds % 60 / 10) as u8;
    out[n + 1] = b'0' + (seconds % 10) as u8;
    n + 2
}

impl Media {
    pub fn new() -> Self {
        Self {
            folder: [0; 256],
            folder_len: 0,
            tracks: [None; TRACKS],
            count: 0,
            current: None,
            wav: None,
            pos: 0,
            phase: 0,
            playing: false,
            volume: 80,
            repeat: true,
            shuffle: false,
            visual: Visual::Bars,
            skin: 0,
            levels: [0; BARS],
            scope: [0; 128],
            message: [0; 96],
            message_len: 0,
            seed: 0x5eed_1234,
            frames_out: 0,
            tracker: None,
            module_len: 0,
        }
    }

    fn say(&mut self, text: &[u8]) {
        self.message_len = copy(&mut self.message, text);
    }

    pub fn track_name(&self) -> &[u8] {
        match self.current.and_then(|i| self.tracks[i].as_ref()) {
            Some(e) => {
                let n = e.name();
                &n[..n.iter().rposition(|&b| b == b'.').unwrap_or(n.len())]
            }
            None => b"No track",
        }
    }

    pub fn opened(&mut self) {
        if self.count == 0 {
            self.load_folder(b"/Music");
        }
    }

    /// Fill the playlist with the WAV files in `folder`.
    pub fn load_folder(&mut self, folder: &[u8]) {
        self.folder_len = copy(&mut self.folder, folder);
        let mut found = [None; TRACKS];
        let mut count = 0;
        let result = storage::with_fs(|fs| {
            let dir = fs.open(folder)?;
            fs.walk(dir.cluster, &mut |e| {
                if !e.dir && is_track(e) && count < TRACKS {
                    found[count] = Some(*e);
                    count += 1;
                }
                count < TRACKS
            })
        });
        match result {
            Some(Ok(())) => {
                self.tracks = found;
                self.count = count;
                if count == 0 {
                    self.say(b"No WAV files in this folder.");
                }
            }
            Some(Err(e)) => self.say(e.message().as_bytes()),
            None => self.say(b"No disk is attached."),
        }
    }

    /// Open `path` (from Files): load its folder and play it.
    pub fn open_path(&mut self, path: &[u8]) {
        let mut folder = [0u8; 256];
        let n = copy(&mut folder, storage::parent(path));
        self.load_folder(&folder[..n]);
        let name = &path[path.iter().rposition(|&b| b == b'/').map_or(0, |p| p + 1)..];
        if let Some(i) = (0..self.count).find(|&i| self.tracks[i].is_some_and(|e| e.name() == name)) {
            self.play_track(i);
        }
    }

    pub fn play_track(&mut self, i: usize) {
        audio::stop();
        let Some(entry) = self.tracks.get(i).copied().flatten() else { return };
        self.tracker = None;
        if entry.extension().eq_ignore_ascii_case(b"mod") {
            let buf = module_bytes();
            let size = (entry.size as usize).min(MODULE_MAX);
            let read = storage::with_fs(|fs| fs.read(&entry, 0, &mut buf[..size]));
            let Some(Ok(n)) = read else {
                return self.say(b"The file could not be read.");
            };
            match audio::tracker::parse(&buf[..n]) {
                Ok(module) => {
                    // A stand-in format so the deck's time and seek bar work:
                    // the song's length as 48 kHz stereo 16-bit.
                    let seconds = module.seconds().max(1);
                    self.wav = Some(Wav { rate: RATE, channels: 2, bits: 16, data: 0, len: seconds * RATE * 4, float: false });
                    self.tracker = Some(audio::tracker::Player::new());
                    self.module_len = n;
                    self.current = Some(i);
                    self.pos = 0;
                    self.phase = 0;
                    self.playing = true;
                    self.frames_out = 0;
                    self.message_len = 0;
                }
                Err(e) => {
                    self.playing = false;
                    self.say(e.as_bytes());
                }
            }
            return;
        }
        let mut head = [0u8; 512];
        let read = storage::with_fs(|fs| fs.read(&entry, 0, &mut head));
        match read {
            Some(Ok(n)) => match parse_wav(&head[..n]) {
                Ok(wav) => {
                    self.wav = Some(wav);
                    self.current = Some(i);
                    self.pos = 0;
                    self.phase = 0;
                    self.playing = true;
                    self.frames_out = 0;
                    self.message_len = 0;
                }
                Err(e) => {
                    self.playing = false;
                    self.say(e.as_bytes());
                }
            },
            _ => self.say(b"The file could not be read."),
        }
    }

    fn next_track(&mut self, step: isize) {
        if self.count == 0 {
            return;
        }
        let i = if self.shuffle {
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.seed >> 8) as usize % self.count
        } else {
            let cur = self.current.unwrap_or(0) as isize;
            (cur + step).rem_euclid(self.count as isize) as usize
        };
        self.play_track(i);
    }

    pub fn toggle_play(&mut self) {
        if self.wav.is_none() {
            if self.count > 0 {
                self.play_track(0);
            }
            return;
        }
        self.playing = !self.playing;
        if !self.playing {
            audio::stop();
        }
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.pos = 0;
        self.phase = 0;
        self.levels = [0; BARS];
        self.scope = [0; 128];
        audio::stop();
    }

    /// Render one buffer of 48 kHz stereo from the current track. Returns
    /// false at the end of the track.
    fn render(&mut self, out: &mut Buffer) -> bool {
        if let Some(player) = self.tracker.as_mut() {
            let Ok(module) = audio::tracker::parse(&module_bytes()[..self.module_len]) else {
                return false;
            };
            let more = player.render(&module, out, self.volume as i32);
            let mut peaks = [0i32; BARS];
            for j in 0..FRAMES {
                let v = (out[j * 2] as i32 + out[j * 2 + 1] as i32) / 2;
                let bar = j * BARS / FRAMES;
                peaks[bar] = peaks[bar].max(v.abs());
                if j % (FRAMES / 128) == 0 {
                    self.scope[j / (FRAMES / 128)] = (v >> 8) as i8;
                }
            }
            for (level, peak) in self.levels.iter_mut().zip(peaks) {
                let target = (peak * 255 / 20000).min(255) as u8;
                *level = if target > *level { target } else { level.saturating_sub(24) };
            }
            if let Some(w) = self.wav {
                self.pos = (self.pos + (FRAMES * 4) as u32).min(w.len);
            }
            self.frames_out = self.frames_out.wrapping_add(FRAMES as u32);
            return more;
        }
        let (Some(wav), Some(entry)) = (self.wav, self.current.and_then(|i| self.tracks[i])) else {
            return false;
        };
        if self.pos >= wav.len {
            return false;
        }
        let step = ((wav.rate as u64) << 16) / RATE as u64;
        let frame = wav.frame() as usize;
        let need = (((self.phase as u64 + step * (FRAMES as u64 - 1)) >> 16) + 2) as usize;
        let mut src = [0u8; 8 * 1024];
        let want = (need * frame).min(src.len()).min((wav.len - self.pos) as usize);
        let got = storage::with_fs(|fs| fs.read(&entry, wav.data + self.pos, &mut src[..want]))
            .and_then(Result::ok)
            .unwrap_or(0);
        let frames_in = got / frame.max(1);
        if frames_in == 0 {
            self.pos = wav.len;
            return false;
        }
        let sample = |i: usize, ch: usize| -> i32 {
            let ch = ch.min(wav.channels as usize - 1);
            let at = i * frame + ch * (wav.bits as usize / 8);
            match (wav.bits, wav.float) {
                (8, _) => (src[at] as i32 - 128) << 8,
                (16, _) => i16::from_le_bytes([src[at], src[at + 1]]) as i32,
                (24, _) => i32::from_le_bytes([0, src[at], src[at + 1], src[at + 2]]) >> 16,
                (_, false) => i32::from_le_bytes([src[at], src[at + 1], src[at + 2], src[at + 3]]) >> 16,
                (_, true) => {
                    let v = f32::from_le_bytes([src[at], src[at + 1], src[at + 2], src[at + 3]]);
                    if v.is_nan() { 0 } else { (v * 32767.0).clamp(-32768.0, 32767.0) as i32 }
                }
            }
        };
        let gain = self.volume as i32;
        let mut phase = self.phase as u64;
        let mut peaks = [0i32; BARS];
        for j in 0..FRAMES {
            let idx = (phase >> 16) as usize;
            let (l, r) = if idx < frames_in { (sample(idx, 0), sample(idx, 1)) } else { (0, 0) };
            let (l, r) = (l * gain / 100, r * gain / 100);
            out[j * 2] = l.clamp(-32768, 32767) as i16;
            out[j * 2 + 1] = r.clamp(-32768, 32767) as i16;
            let bar = j * BARS / FRAMES;
            peaks[bar] = peaks[bar].max(((l + r) / 2).abs());
            if j % (FRAMES / 128) == 0 {
                self.scope[j / (FRAMES / 128)] = (((l + r) / 2) >> 8) as i8;
            }
            phase += step;
        }
        let consumed = ((phase >> 16) as usize).min(frames_in);
        self.phase = (phase & 0xffff) as u32;
        self.pos += (consumed * frame) as u32;
        for (level, peak) in self.levels.iter_mut().zip(peaks) {
            let target = (peak * 255 / 20000).min(255) as u8;
            *level = if target > *level { target } else { level.saturating_sub(24) };
        }
        self.frames_out = self.frames_out.wrapping_add(FRAMES as u32);
        true
    }

    /// Keep the sound card fed. Returns true when the window should redraw.
    pub fn pump(&mut self) -> bool {
        if !self.playing {
            return false;
        }
        let before = self.frames_out;
        let mut ended = false;
        let result = audio::feed(&mut |buffer| {
            if self.render(buffer) {
                true
            } else {
                ended = true;
                false
            }
        });
        if let Err(message) = result {
            self.playing = false;
            self.say(message.as_bytes());
            return true;
        }
        if ended {
            if self.repeat || self.current.is_some_and(|c| c + 1 < self.count) {
                self.next_track(1);
            } else {
                self.stop();
            }
            return true;
        }
        // Redraw about every 4 buffers (~85 ms).
        self.frames_out / (FRAMES as u32 * 4) != before / (FRAMES as u32 * 4)
    }

    pub fn key(&mut self, key: Key) -> Reply {
        match key {
            Key::Char(b' ') | Key::Enter => self.toggle_play(),
            Key::Right => self.next_track(1),
            Key::Left => self.next_track(-1),
            Key::Up => self.volume = (self.volume + 5).min(100),
            Key::Down => self.volume = self.volume.saturating_sub(5),
            Key::Char(b's') => self.stop(),
            Key::Char(b'v') => self.cycle_visual(),
            Key::Char(b'k') => self.skin = (self.skin + 1) % SKINS.len(),
            _ => return Reply::Ignored,
        }
        Reply::Redraw
    }

    fn cycle_visual(&mut self) {
        self.visual = match self.visual {
            Visual::Bars => Visual::Mirror,
            Visual::Mirror => Visual::Scope,
            Visual::Scope => Visual::Bars,
        };
    }

    pub fn click(&mut self, c: Rect, x: u32, y: u32) -> Reply {
        if transport(c, 0).contains(x, y) {
            self.next_track(-1);
        } else if transport(c, 1).contains(x, y) {
            self.toggle_play();
        } else if transport(c, 2).contains(x, y) {
            self.stop();
        } else if transport(c, 3).contains(x, y) {
            self.next_track(1);
        } else if toggle(c, 0).contains(x, y) {
            self.repeat = !self.repeat;
        } else if toggle(c, 1).contains(x, y) {
            self.shuffle = !self.shuffle;
        } else if toggle(c, 2).contains(x, y) {
            self.cycle_visual();
        } else if toggle(c, 3).contains(x, y) {
            self.skin = (self.skin + 1) % SKINS.len();
        } else if volume_bar(c).inset(0).contains(x, y) || Rect::new(volume_bar(c).x, volume_bar(c).y - 8, volume_bar(c).w, 24).contains(x, y) {
            let v = volume_bar(c);
            self.volume = ((x.saturating_sub(v.x)) * 100 / v.w).min(100) as u8;
        } else if self.tracker.is_none() && Rect::new(seek(c).x, seek(c).y - 6, seek(c).w, 22).contains(x, y) {
            if let Some(wav) = self.wav {
                let s = seek(c);
                let f = wav.frame();
                let target = (wav.len as u64 * (x.saturating_sub(s.x)) as u64 / s.w.max(1) as u64) as u32;
                self.pos = target / f * f;
                self.phase = 0;
                audio::stop();
            }
        } else if let Some(i) = (0..self.count).find(|&i| track_row(c, i).contains(x, y)) {
            self.play_track(i);
        } else {
            return Reply::Ignored;
        }
        Reply::Redraw
    }

    pub fn draw(&self, painter: &mut Painter<'_>, c: Rect, style: &Style) {
        let skin = SKINS[self.skin];
        // Deck.
        let d = deck(c);
        painter.gradient(d, skin.top, skin.bottom);
        let back = move |y: u32| super::canvas::shade(d, skin.top, skin.bottom, y);
        painter.label(Rect::new(d.x + 16, d.y + 12, d.w.saturating_sub(120), BODY.h), self.track_name(), &BODY, skin.ink, None, true, &back);
        let mut info = [0u8; 120];
        let mut n = 0;
        if self.tracker.is_some() {
            n += copy(&mut info[n..], b"ProTracker module  4 channels  mixed at 48 kHz");
        } else if let Some(w) = self.wav {
            n += crate::web::format_number(w.rate as i64, &mut info[n..]);
            n += copy(&mut info[n..], b" Hz  ");
            n += copy(&mut info[n..], if w.channels == 2 { b"stereo  " } else { b"mono  " });
            n += crate::web::format_number(w.bits as i64, &mut info[n..]);
            n += copy(&mut info[n..], if w.float { b"-bit float".as_slice() } else { b"-bit" });
        } else {
            n += copy(&mut info[n..], b"Pick a track below, or open a WAV or MOD from Files");
        }
        painter.label(Rect::new(d.x + 16, d.y + 36, d.w.saturating_sub(32), SMALL.h), &info[..n], &SMALL, skin.dim, None, false, &back);
        let (elapsed, total) = match self.wav {
            Some(w) => (self.pos / (w.rate * w.frame()).max(1), w.seconds()),
            None => (0, 0),
        };
        let mut t = [0u8; 24];
        let mut k = clock_text(elapsed, &mut t);
        k += copy(&mut t[k..], b" / ");
        k += clock_text(total, &mut t[k..]);
        let tw = k as u32 * BODY.w;
        painter.label(Rect::new(d.right().saturating_sub(tw + 16), d.y + 12, tw, BODY.h), &t[..k], &BODY, skin.ink, None, false, &back);

        // Visualizer.
        let v = visual_area(c);
        match self.visual {
            Visual::Bars | Visual::Mirror => {
                let bw = v.w / BARS as u32;
                for (i, &level) in self.levels.iter().enumerate() {
                    let h = (level as u32 * v.h / 255).max(2);
                    let x = v.x + i as u32 * bw;
                    let (y, hh) = if self.visual == Visual::Bars {
                        (v.bottom() - h, h)
                    } else {
                        (v.y + v.h / 2 - h / 2, h)
                    };
                    // Each bar shades from the skin's low to high colour.
                    for row in 0..hh {
                        let level = ((v.bottom() - (y + row)) * 255 / v.h.max(1)).min(255) as u8;
                        painter.fill(Rect::new(x + 1, y + row, bw.saturating_sub(3), 1), mix(skin.low, skin.high, level));
                    }
                }
            }
            Visual::Scope => {
                let mid = v.y + v.h / 2;
                painter.fill(Rect::new(v.x, mid, v.w, 1), mix(skin.bottom, skin.dim, 80));
                let mut last: Option<(i32, i32)> = None;
                for (i, &s) in self.scope.iter().enumerate() {
                    let x = (v.x + i as u32 * v.w / 128) as i32;
                    let y = mid as i32 - (s as i32 * v.h as i32 / 256);
                    if let Some(p) = last {
                        painter.line(p, (x, y), 2, skin.high);
                    }
                    last = Some((x, y));
                }
            }
        }

        // Seek bar.
        let s = seek(c);
        theme::rounded(painter, s, mix(skin.bottom, LINE, 120), mix(skin.bottom, Color(0, 0, 0), 60), mix(skin.top, skin.bottom, 128));
        if let Some(w) = self.wav {
            let filled = (s.w as u64 * self.pos as u64 / w.len.max(1) as u64) as u32;
            if filled > 2 {
                theme::rounded(painter, Rect::new(s.x, s.y, filled.min(s.w), s.h), skin.low, skin.high, skin.low);
            }
        }

        // Controls.
        let r = controls(c);
        painter.gradient(r, mix(skin.bottom, Color(255, 255, 255), 30), skin.bottom);
        for i in 0..4 {
            let b = transport(c, i);
            let lit = i == 1;
            let (top, bottom) = if lit { (skin.high, skin.low) } else { (mix(skin.top, SHEEN, 50), skin.top) };
            theme::rounded(painter, b, mix(skin.bottom, LINE, 150), top, bottom);
            let ink = if lit { skin.bottom } else { skin.ink };
            let (cx, cy) = ((b.x + b.w / 2) as i32, (b.y + b.h / 2) as i32);
            let tri = |p: &mut Painter<'_>, x: i32, dir: i32| {
                for k in 0..7 {
                    let h = 7 - k;
                    p.fill(Rect::new((x + dir * k) as u32, (cy - h) as u32, 1, (2 * h) as u32), ink);
                }
            };
            match i {
                0 => {
                    tri(painter, cx + 2, -1);
                    painter.fill(Rect::new((cx - 8) as u32, (cy - 7) as u32, 2, 14), ink);
                }
                1 if self.playing => {
                    painter.fill(Rect::new((cx - 7) as u32, (cy - 8) as u32, 5, 16), ink);
                    painter.fill(Rect::new((cx + 2) as u32, (cy - 8) as u32, 5, 16), ink);
                }
                1 => tri(painter, cx - 4, 1),
                2 => painter.fill(Rect::new((cx - 6) as u32, (cy - 6) as u32, 12, 12), ink),
                _ => {
                    tri(painter, cx - 3, 1);
                    painter.fill(Rect::new((cx + 6) as u32, (cy - 7) as u32, 2, 14), ink);
                }
            }
        }
        let labels: [(&[u8], bool); 4] = [
            (b"Repeat", self.repeat),
            (b"Shuffle", self.shuffle),
            (match self.visual { Visual::Bars => b"Bars", Visual::Mirror => b"Mirror", Visual::Scope => b"Scope" }, true),
            (skin.name.as_bytes(), true),
        ];
        for (i, (label, on)) in labels.iter().enumerate() {
            let b = toggle(c, i);
            let (top, bottom, ink) = if *on && i < 2 { (skin.high, skin.low, skin.bottom) } else { (mix(skin.top, SHEEN, 40), skin.top, skin.ink) };
            theme::rounded(painter, b, mix(skin.bottom, LINE, 150), top, bottom);
            let bk = theme::rounded_back(b, top, bottom);
            painter.label(super::canvas::centred(b, label, &SMALL), label, &SMALL, ink, None, false, &bk);
        }
        let vb = volume_bar(c);
        let rb = move |y: u32| super::canvas::shade(r, mix(skin.bottom, Color(255, 255, 255), 30), skin.bottom, y);
        painter.label(Rect::new(vb.x.saturating_sub(36), vb.y - 4, 32, SMALL.h), b"Vol", &SMALL, skin.dim, None, false, &rb);
        theme::rounded(painter, vb, mix(skin.bottom, LINE, 120), mix(skin.bottom, Color(0, 0, 0), 60), skin.bottom);
        let vf = vb.w * self.volume as u32 / 100;
        if vf > 3 {
            theme::rounded(painter, Rect::new(vb.x, vb.y, vf, vb.h), skin.low, skin.high, skin.low);
        }
        let knob = Rect::new((vb.x + vf).saturating_sub(5), vb.y - 4, 10, 16);
        theme::rounded(painter, knob, LINE, Color(255, 255, 255), Color(210, 210, 214));

        // Playlist.
        let p = playlist(c);
        let paper = mix(skin.bottom, Color(255, 255, 255), if self.skin == 4 { 200 } else { 24 });
        let pink = if self.skin == 4 { skin.ink } else { skin.ink };
        painter.fill(p, paper);
        let plain = move |_: u32| paper;
        let mut head = [0u8; 280];
        let mut hn = copy(&mut head, b"Playlist  ");
        hn += copy(&mut head[hn..], &self.folder[..self.folder_len]);
        painter.label(Rect::new(p.x + 10, p.y + 5, p.w.saturating_sub(20), SMALL.h), &head[..hn], &SMALL, skin.dim, None, true, &plain);
        let mut inside = painter.clipped(p);
        for i in 0..self.count {
            let Some(e) = self.tracks[i] else { continue };
            let row = track_row(c, i);
            let now = self.current == Some(i);
            let (top, bottom) = (mix(style.select, SHEEN, 30), style.select);
            if now {
                theme::rounded(&mut inside, row, mix(style.select, LINE, 70), top, bottom);
            }
            let lit = theme::rounded_back(row, top, bottom);
            let back: &dyn Fn(u32) -> Color = if now { &lit } else { &plain };
            let ink = if now { style.select_ink } else { pink };
            super::icons::draw(&mut inside, super::icons::Icon::AudioFile, row.x + 4, row.y + 3, 16, back);
            inside.label(Rect::new(row.x + 26, row.y + 3, row.w.saturating_sub(30), SMALL.h), e.name(), &SMALL, ink, None, now, back);
        }
        if self.message_len > 0 {
            let m = Rect::new(p.x + 10, p.bottom().saturating_sub(22), p.w.saturating_sub(20), SMALL.h);
            painter.label(m, &self.message[..self.message_len], &SMALL, skin.dim, None, false, &plain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_headers_parse() {
        let mut h = std::vec::Vec::new();
        h.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&[1, 0, 2, 0]);
        h.extend_from_slice(&44100u32.to_le_bytes());
        h.extend_from_slice(&176400u32.to_le_bytes());
        h.extend_from_slice(&[4, 0, 16, 0]);
        h.extend_from_slice(b"LIST\x04\0\0\0abcd");
        h.extend_from_slice(b"data");
        h.extend_from_slice(&1000u32.to_le_bytes());
        let w = parse_wav(&h).unwrap();
        assert_eq!(w, Wav { rate: 44100, channels: 2, bits: 16, data: 56, len: 1000, float: false });
        // 24-bit PCM and 32-bit float (plain and WAVE_FORMAT_EXTENSIBLE).
        let make = |format: u16, bits: u16, extensible_sub: Option<u16>| {
            let mut h = std::vec::Vec::new();
            h.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
            let size: u32 = if extensible_sub.is_some() { 40 } else { 16 };
            h.extend_from_slice(&size.to_le_bytes());
            h.extend_from_slice(&format.to_le_bytes());
            h.extend_from_slice(&2u16.to_le_bytes());
            h.extend_from_slice(&48000u32.to_le_bytes());
            h.extend_from_slice(&(48000u32 * 2 * bits as u32 / 8).to_le_bytes());
            h.extend_from_slice(&(2 * bits / 8).to_le_bytes());
            h.extend_from_slice(&bits.to_le_bytes());
            if let Some(sub) = extensible_sub {
                h.extend_from_slice(&22u16.to_le_bytes());
                h.extend_from_slice(&bits.to_le_bytes());
                h.extend_from_slice(&3u32.to_le_bytes());
                h.extend_from_slice(&sub.to_le_bytes());
                h.extend_from_slice(&[0; 14]);
            }
            h.extend_from_slice(b"data");
            h.extend_from_slice(&96u32.to_le_bytes());
            parse_wav(&h)
        };
        let w = make(1, 24, None).unwrap();
        assert_eq!((w.bits, w.float), (24, false));
        let w = make(3, 32, None).unwrap();
        assert_eq!((w.bits, w.float), (32, true));
        let w = make(0xfffe, 32, Some(3)).unwrap();
        assert!(w.float);
        assert!(make(3, 16, None).is_err(), "16-bit float does not exist");
        assert!(make(2, 16, None).is_err(), "ADPCM is not supported");
        assert!(parse_wav(b"RIFF\0\0\0\0AVI ").is_err());
    }

    #[test]
    fn tracks_play_to_the_end_and_advance() {
        let mut m = Media::new();
        m.opened();
        assert_eq!(m.count, 3);
        m.repeat = false;
        m.play_track(0);
        let first = m.current;
        let wav = m.wav.unwrap();
        assert_eq!((wav.rate, wav.channels, wav.bits), (22050, 1, 16));
        let mut redraws = 0;
        for _ in 0..2000 {
            if m.pump() {
                redraws += 1;
            }
            if m.current != first {
                break;
            }
        }
        assert!(redraws > 5);
        assert_eq!(m.current, Some(1), "advanced to the next track");
        m.key(Key::Char(b' '));
        assert!(!m.playing);
        m.key(Key::Down);
        assert_eq!(m.volume, 75);
    }
}
