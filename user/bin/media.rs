//! media: ring-3 Media Player (/bin/media). Plays 8/16-bit PCM WAV files and
//! 4-channel ProTracker MOD songs from /Music (or a path passed in argv[1]),
//! streaming 48 kHz stereo PCM to the kernel via nr::AUDIO_WRITE.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

#[path = "../tracker.rs"]
mod tracker;

const W: u32 = 540;
const H: u32 = 420;
const BG: u32 = 0x0d0d13;
const PANEL: u32 = 0x151520;
const BORDER: u32 = 0x262638;
const SEL: u32 = 0x261f42;
const INK: u32 = 0xe8e6f4;
const MUTED: u32 = 0x8b88a2;
const ACCENT: u32 = 0xb4a0ff;
const GOOD: u32 = 0x6ee7b7;

const MAX_TRACKS: usize = 32;
const MAX_FILE: usize = 512 * 1024;
const FRAMES: usize = 1024;
const RATE: u64 = 48_000;

static mut FILE_BUF: [u8; MAX_FILE] = [0u8; MAX_FILE];
static mut PCM_BUF: [i16; FRAMES * 2] = [0i16; FRAMES * 2];

#[derive(Clone, Copy)]
struct Track {
    path: [u8; 128],
    path_len: usize,
    name_start: usize,
}

impl Track {
    const EMPTY: Self = Self { path: [0; 128], path_len: 0, name_start: 0 };
    fn path(&self) -> &[u8] { &self.path[..self.path_len] }
    fn name(&self) -> &[u8] { &self.path[self.name_start..self.path_len] }
}

struct Wav {
    data_start: usize,
    data_len: usize,
    channels: u16,
    bits: u16,
    rate: u32,
    pos_fp: u64, // 32.32 fixed-point source frame index
    total_frames: u64,
}

fn parse_wav(data: &[u8]) -> Option<Wav> {
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12usize;
    let (mut fmt, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut pcm = None;
    while at + 8 <= data.len() {
        let id = &data[at..at + 4];
        let len = u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        let body = at + 8;
        if body > data.len() { break; }
        let end = body.saturating_add(len).min(data.len());
        if id == b"fmt " && end - body >= 16 {
            fmt = u16::from_le_bytes([data[body], data[body + 1]]);
            channels = u16::from_le_bytes([data[body + 2], data[body + 3]]);
            rate = u32::from_le_bytes([data[body + 4], data[body + 5], data[body + 6], data[body + 7]]);
            bits = u16::from_le_bytes([data[body + 14], data[body + 15]]);
        } else if id == b"data" {
            pcm = Some((body, end - body));
        }
        at = body.saturating_add(len + (len & 1));
    }
    let (data_start, data_len) = pcm?;
    if fmt != 1 || (channels != 1 && channels != 2) || (bits != 8 && bits != 16) || rate == 0 {
        return None;
    }
    let frame_bytes = (channels as usize) * (bits as usize / 8);
    let total_frames = (data_len / frame_bytes) as u64;
    Some(Wav { data_start, data_len, channels, bits, rate, pos_fp: 0, total_frames })
}

impl Wav {
    fn render(&mut self, file: &[u8], out: &mut [i16], gain: i32) -> bool {
        let step_fp = ((self.rate as u64) << 32) / RATE;
        let frame_bytes = (self.channels as usize) * (self.bits as usize / 8);
        let pcm = &file[self.data_start..self.data_start + self.data_len];
        let mut any = false;
        for f in 0..(out.len() / 2) {
            let idx = (self.pos_fp >> 32) as usize;
            if idx as u64 >= self.total_frames {
                out[f * 2] = 0;
                out[f * 2 + 1] = 0;
                continue;
            }
            any = true;
            let off = idx * frame_bytes;
            let (l, r): (i32, i32) = if self.bits == 16 {
                let s0 = i16::from_le_bytes([pcm[off], pcm[off + 1]]) as i32;
                let s1 = if self.channels == 2 {
                    i16::from_le_bytes([pcm[off + 2], pcm[off + 3]]) as i32
                } else { s0 };
                (s0, s1)
            } else {
                let s0 = ((pcm[off] as i32) - 128) << 8;
                let s1 = if self.channels == 2 { ((pcm[off + 1] as i32) - 128) << 8 } else { s0 };
                (s0, s1)
            };
            out[f * 2] = ((l * gain) >> 8).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            out[f * 2 + 1] = ((r * gain) >> 8).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            self.pos_fp += step_fp;
        }
        any
    }

    fn progress(&self) -> (u32, u32) {
        let cur = ((self.pos_fp >> 32) / self.rate.max(1) as u64) as u32;
        let tot = (self.total_frames / self.rate.max(1) as u64) as u32;
        (cur, tot)
    }
}

enum Source {
    None,
    Wav(Wav),
    Mod(tracker::Player, u32, u32), // player, rendered_frames, total_secs
}

fn is_audio_name(name: &[u8]) -> bool {
    if name.len() < 5 { return false; }
    let tail = &name[name.len() - 4..];
    tail.eq_ignore_ascii_case(b".wav") || tail.eq_ignore_ascii_case(b".mod")
}

fn scan_music(tracks: &mut [Track; MAX_TRACKS]) -> usize {
    let mut dir_buf = [0u8; 2048];
    let dir = b"/Music\0";
    let n = syl::syscall(1008, dir.as_ptr() as u64, dir_buf.as_mut_ptr() as u64, dir_buf.len() as u64);
    let mut count = 0usize;
    if n > 0 {
        for line in dir_buf[..n as usize].split(|&b| b == b'\n') {
            if line.is_empty() || line.ends_with(b"/") || !is_audio_name(line) || count >= MAX_TRACKS {
                continue;
            }
            let prefix = b"/Music/";
            if prefix.len() + line.len() > 127 { continue; }
            let t = &mut tracks[count];
            t.path[..prefix.len()].copy_from_slice(prefix);
            t.path[prefix.len()..prefix.len() + line.len()].copy_from_slice(line);
            t.path_len = prefix.len() + line.len();
            t.name_start = prefix.len();
            count += 1;
        }
    }
    count
}

fn load_track(path: &[u8]) -> (usize, Source, &'static [u8]) {
    syl::audio_stop();
    let fd = syl::open(path);
    if fd < 0 {
        return (0, Source::None, b"Could not open file");
    }
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(FILE_BUF) };
    let mut total = 0usize;
    while total < buf.len() {
        let r = syl::read(fd as u64, &mut buf[total..]);
        if r <= 0 { break; }
        total += r as usize;
    }
    let _ = syl::close(fd as u64);
    let data = &buf[..total];
    if let Some(w) = parse_wav(data) {
        return (total, Source::Wav(w), b"WAV PCM");
    }
    if let Ok(m) = tracker::parse(data) {
        let secs = m.seconds();
        return (total, Source::Mod(tracker::Player::new(), 0, secs), b"ProTracker MOD");
    }
    (0, Source::None, b"Unsupported format")
}

fn fmt_time(sec: u32, out: &mut [u8; 8]) -> &[u8] {
    let m = (sec / 60).min(99);
    let s = sec % 60;
    out[0] = b'0' + (m / 10) as u8;
    out[1] = b'0' + (m % 10) as u8;
    out[2] = b':';
    out[3] = b'0' + (s / 10) as u8;
    out[4] = b'0' + (s % 10) as u8;
    &out[..5]
}

fn draw(
    cv: &mut syl::Canvas,
    cw: u32,
    ch: u32,
    tracks: &[Track],
    selected: usize,
    playing: bool,
    status: &[u8],
    cur_sec: u32,
    tot_sec: u32,
    peak: u32,
    vol: i32,
) {
    cv.clear(BG);

    // Header + now playing card
    let pad = 12i32;
    let pw = cw.saturating_sub(24).max(120);
    cv.fill_rect(pad, pad, pw, 92, PANEL);
    cv.fill_rect(pad, pad, pw, 1, BORDER);
    cv.fill_rect(pad, pad + 91, pw, 1, BORDER);

    let title = tracks.get(selected).map(|t| t.name()).unwrap_or(b"No tracks in /Music");
    cv.text(pad + 12, pad + 12, title, INK, 1);
    let badge = if playing { b"PLAYING" as &[u8] } else { b"PAUSED" };
    cv.text(pad + 12, pad + 32, badge, if playing { GOOD } else { ACCENT }, 1);
    cv.text(pad + 84, pad + 32, status, MUTED, 1);

    // Progress bar + time
    let mut t1 = [0u8; 8];
    let mut t2 = [0u8; 8];
    let s1 = fmt_time(cur_sec, &mut t1);
    let s2 = fmt_time(tot_sec, &mut t2);
    cv.text(pad + 12, pad + 54, s1, MUTED, 1);
    let bx = pad + 62;
    let bw = pw.saturating_sub(124).max(40);
    cv.fill_rect(bx, pad + 59, bw, 6, BORDER);
    let fill_w = if tot_sec > 0 { ((cur_sec.min(tot_sec) as u64 * bw as u64) / tot_sec as u64) as u32 } else { 0 };
    cv.fill_rect(bx, pad + 59, fill_w, 6, ACCENT);
    cv.text(bx + bw as i32 + 10, pad + 54, s2, MUTED, 1);

    // Live level meter
    let mw = pw.saturating_sub(24).max(40);
    let level_w = ((peak.min(32767) as u64 * mw as u64) / 32767) as u32;
    cv.fill_rect(pad + 12, pad + 76, mw, 4, 0x1e1e2c);
    cv.fill_rect(pad + 12, pad + 76, level_w, 4, GOOD);

    // Transport buttons row
    let by = pad + 104;
    let labels: [&[u8]; 4] = [b"Prev", if playing { b"Pause" } else { b"Play" }, b"Stop", b"Next"];
    for (i, lbl) in labels.iter().enumerate() {
        let x = pad + i as i32 * 84;
        let bg = if i == 1 && playing { SEL } else { PANEL };
        cv.fill_rect(x, by, 76, 28, bg);
        cv.fill_rect(x, by, 76, 1, BORDER);
        cv.fill_rect(x, by + 27, 76, 1, BORDER);
        let tw = syl::Canvas::text_width(lbl, 1) as i32;
        cv.text(x + (76 - tw) / 2, by + 7, lbl, if i == 1 { ACCENT } else { INK }, 1);
    }
    let mut vbuf = [b'V', b'o', b'l', b' ', b'0', b'0', b'0', b'%'];
    let pct = ((vol * 100) / 256).clamp(0, 100) as u8;
    vbuf[4] = if pct >= 100 { b'1' } else { b' ' };
    vbuf[5] = b'0' + ((pct / 10) % 10);
    vbuf[6] = b'0' + (pct % 10);
    cv.text(pad + 346, by + 7, &vbuf, MUTED, 1);

    // Playlist
    let ly = by + 40;
    let lh = ch.saturating_sub((ly + 12) as u32).max(40);
    cv.fill_rect(pad, ly, pw, lh, PANEL);
    cv.fill_rect(pad, ly, pw, 1, BORDER);
    let rows = (lh / 24) as usize;
    for (i, t) in tracks.iter().enumerate().take(rows) {
        let ry = ly + 4 + (i as i32) * 24;
        if i == selected {
            cv.fill_rect(pad + 2, ry, pw.saturating_sub(4), 22, SEL);
        }
        cv.text(pad + 12, ry + 4, t.name(), if i == selected { ACCENT } else { INK }, 1);
    }
    if tracks.is_empty() {
        cv.text(pad + 12, ly + 12, b"Drop .wav or .mod files into /Music", MUTED, 1);
    }
}

fn main(args: syl::Args) -> i32 {
    let mut win = match syl::Window::open(W, H, b"Media Player") {
        Ok(w) => w,
        Err(_) => return 1,
    };

    let mut tracks = [Track::EMPTY; MAX_TRACKS];
    let mut count = scan_music(&mut tracks);
    let mut selected = 0usize;

    if let Some(arg) = args.get(1) {
        if !arg.is_empty() && arg.len() < 128 {
            if let Some(idx) = (0..count).find(|&i| tracks[i].path() == arg) {
                selected = idx;
            } else if count < MAX_TRACKS {
                let t = &mut tracks[count];
                t.path[..arg.len()].copy_from_slice(arg);
                t.path_len = arg.len();
                t.name_start = arg.iter().rposition(|&c| c == b'/').map(|i| i + 1).unwrap_or(0);
                selected = count;
                count += 1;
            }
        }
    }

    let (mut file_len, mut src, mut status) = if count > 0 {
        load_track(tracks[selected].path())
    } else {
        (0, Source::None, b"Idle" as &[u8])
    };
    let mut playing = !matches!(src, Source::None);
    let mut vol: i32 = 220;
    let mut peak: u32 = 0;

    let mut ev = syl::Event::default();
    loop {
        if playing {
            let file = unsafe { &(&*core::ptr::addr_of!(FILE_BUF))[..file_len] };
            let pcm = unsafe { &mut *core::ptr::addr_of_mut!(PCM_BUF) };
            let produced = match &mut src {
                Source::Wav(w) => w.render(file, pcm, vol),
                Source::Mod(pl, frames, _) => {
                    if let Ok(m) = tracker::parse(file) {
                        let ok = pl.render(&m, pcm, vol);
                        if ok { *frames += FRAMES as u32; }
                        ok
                    } else { false }
                }
                Source::None => false,
            };
            if produced {
                let mut mx = 0i32;
                for &s in pcm.iter().step_by(16) {
                    let a = (s as i32).abs();
                    if a > mx { mx = a; }
                }
                peak = mx as u32;
                let res = syl::audio_write(pcm);
                if res < 0 {
                    status = b"No AC97 audio device";
                    playing = false;
                }
            } else if count > 0 {
                selected = (selected + 1) % count;
                let (fl, s, st) = load_track(tracks[selected].path());
                file_len = fl; src = s; status = st;
                playing = !matches!(src, Source::None);
            } else {
                playing = false;
            }
        } else {
            peak = peak.saturating_sub(2000);
        }

        let (cur_sec, tot_sec) = match &src {
            Source::Wav(w) => w.progress(),
            Source::Mod(_, frames, tot) => (*frames / RATE as u32, *tot),
            Source::None => (0, 0),
        };
        let (cw, ch) = (win.w, win.h);
        {
            let mut cv = win.canvas();
            draw(&mut cv, cw, ch, &tracks[..count], selected, playing, status, cur_sec, tot_sec, peak, vol);
        }
        win.present();

        let wait_ms = if playing { 18 } else { 100 };
        let r = syl::win_event_timeout(win.id, &mut ev, wait_ms);
        if r == 0 {
            break;
        }
        if r == 1 {
            match ev.kind {
                syl::EV_RESIZE => win.resize(ev.a as u32, ev.b as u32, 420, 300),
                syl::EV_KEY => match ev.a {
                    0x1b | 0x71 | 0x51 => break, // Esc / q / Q
                    0x20 => {                    // Space
                        playing = !playing;
                        if !playing { syl::audio_stop(); }
                    }
                    0x73 | 0x53 => {             // s / S
                        playing = false;
                        syl::audio_stop();
                        if count > 0 {
                            let (fl, s, st) = load_track(tracks[selected].path());
                            file_len = fl; src = s; status = st;
                        }
                    }
                    0x2b | 0x3d => vol = (vol + 20).min(256), // + / =
                    0x2d => vol = (vol - 20).max(0),          // -
                    0x101 | 0x6b if count > 0 => {            // Up / k
                        selected = (selected + count - 1) % count;
                        let (fl, s, st) = load_track(tracks[selected].path());
                        file_len = fl; src = s; status = st;
                        playing = !matches!(src, Source::None);
                    }
                    0x102 | 0x6a if count > 0 => {            // Down / j
                        selected = (selected + 1) % count;
                        let (fl, s, st) = load_track(tracks[selected].path());
                        file_len = fl; src = s; status = st;
                        playing = !matches!(src, Source::None);
                    }
                    _ => {}
                },
                syl::EV_DOWN => {
                    let (x, y) = (ev.a, ev.b);
                    // Transport buttons at y = 116..144
                    if (116..=144).contains(&y) && x >= 12 {
                        let btn = (x - 12) / 84;
                        match btn {
                            0 if count > 0 => {
                                selected = (selected + count - 1) % count;
                                let (fl, s, st) = load_track(tracks[selected].path());
                                file_len = fl; src = s; status = st;
                                playing = !matches!(src, Source::None);
                            }
                            1 => {
                                playing = !playing;
                                if !playing { syl::audio_stop(); }
                            }
                            2 => {
                                playing = false;
                                syl::audio_stop();
                            }
                            3 if count > 0 => {
                                selected = (selected + 1) % count;
                                let (fl, s, st) = load_track(tracks[selected].path());
                                file_len = fl; src = s; status = st;
                                playing = !matches!(src, Source::None);
                            }
                            _ => {}
                        }
                    } else if y >= 160 && count > 0 {
                        let idx = ((y - 160) / 24) as usize;
                        if idx < count {
                            selected = idx;
                            let (fl, s, st) = load_track(tracks[selected].path());
                            file_len = fl; src = s; status = st;
                            playing = !matches!(src, Source::None);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    syl::audio_stop();
    0
}
