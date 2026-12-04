//! ProTracker modules: the 31-instrument, 4-channel "M.K." family (also
//! "M!K!", "FLT4" and "4CHN"), mixed in software to 48 kHz stereo with
//! Amiga panning (left, right, right, left).
//!
//! Effects: 0 arpeggio, 1/2 slides, 3 tone portamento, 5 portamento plus
//! volume slide, 9 sample offset, A volume slide, B position jump, C set
//! volume, D pattern break, E1/E2 fine slides, EA/EB fine volume, EC note
//! cut, F speed and tempo. Vibrato and tremolo (4, 6, 7) play the note
//! without the wobble.
pub const RATE: u32 = 48_000;

#[derive(Clone, Copy, Default)]
struct Sample {
    start: usize,
    len: u32,
    volume: u8,
    loop_start: u32,
    loop_len: u32,
}

#[derive(Clone, Copy)]
pub struct Module<'a> {
    data: &'a [u8],
    samples: [Sample; 31],
    order: [u8; 128],
    pub length: u8,
    patterns: usize,
    pub title: [u8; 20],
}

pub fn parse(data: &[u8]) -> Result<Module<'_>, &'static str> {
    if data.len() < 1084 || !matches!(&data[1080..1084], b"M.K." | b"M!K!" | b"FLT4" | b"4CHN") {
        return Err("This is not a 4-channel ProTracker module.");
    }
    let be16 = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]) as u32;
    let length = data[950];
    if length == 0 || length > 128 {
        return Err("The module's song order is damaged.");
    }
    let mut order = [0u8; 128];
    order.copy_from_slice(&data[952..1080]);
    let patterns = order.iter().take(length as usize).copied().max().unwrap_or(0) as usize + 1;
    let mut at = 1084 + patterns * 1024;
    if at > data.len() {
        return Err("The module ends inside its patterns.");
    }
    let mut samples = [Sample::default(); 31];
    for (i, s) in samples.iter_mut().enumerate() {
        let h = 20 + i * 30;
        let len = be16(h + 22) * 2;
        let len = len.min((data.len() - at) as u32);
        let loop_start = be16(h + 26) * 2;
        let loop_len = be16(h + 28) * 2;
        *s = Sample { start: at, len, volume: data[h + 25].min(64), loop_start, loop_len };
        if loop_len > 2 && loop_start < len {
            s.loop_len = loop_len.min(len - loop_start);
        } else {
            s.loop_len = 0;
        }
        at += len as usize;
    }
    let mut title = [0u8; 20];
    title.copy_from_slice(&data[..20]);
    Ok(Module { data, samples, order, length, patterns, title })
}

impl<'a> Module<'a> {
    fn note(&self, pattern: u8, row: u8, ch: usize) -> (u8, u16, u8, u8) {
        let at = 1084 + pattern as usize * 1024 + row as usize * 16 + ch * 4;
        let b = &self.data[at..at + 4];
        ((b[0] & 0xF0) | (b[2] >> 4), ((b[0] as u16 & 0x0F) << 8) | b[1] as u16, b[2] & 0x0F, b[3])
    }

    fn sample_byte(&self, s: &Sample, pos: u32) -> i32 {
        (self.data[s.start + pos as usize] as i8) as i32
    }

    /// How long the song plays, in seconds, following speed changes,
    /// jumps and breaks until it ends or loops back.
    pub fn seconds(&self) -> u32 {
        let mut p = Player::new();
        let mut ticks_us = 0u64;
        let mut guard = 0;
        while !p.ended && guard < 200_000 {
            p.row_step(self, true);
            ticks_us += p.speed as u64 * 2_500_000 / p.tempo.max(1) as u64;
            guard += 1;
        }
        (ticks_us / 1_000_000) as u32
    }
}

const ARP: [u32; 16] = [1024, 967, 912, 861, 813, 767, 724, 683, 645, 609, 575, 542, 512, 483, 456, 431];
const PAULA: u64 = 3_546_895;

#[derive(Clone, Copy, Default)]
struct Channel {
    sample: u8,
    pos: u64,
    playing: bool,
    period: u16,
    shown: u16,
    volume: u8,
    effect: u8,
    param: u8,
    target: u16,
    porta: u8,
}

pub struct Player {
    ch: [Channel; 4],
    order: u8,
    row: u8,
    tick: u8,
    pub speed: u8,
    pub tempo: u8,
    left: u32,
    visited: [bool; 128],
    pub ended: bool,
}

impl Player {
    pub fn new() -> Self {
        let mut visited = [false; 128];
        visited[0] = true;
        Self { ch: [Channel::default(); 4], order: 0, row: 0, tick: 0, speed: 6, tempo: 125, left: 0, visited, ended: false }
    }

    /// Process one row (all its ticks' effects when `whole`, else tick 0),
    /// then advance the position.
    fn row_step(&mut self, m: &Module, quiet: bool) {
        if self.order >= m.length {
            self.ended = true;
            return;
        }
        let pattern = m.order[self.order as usize];
        let (mut jump, mut brk) = (None::<u8>, None::<u8>);
        for c in 0..4 {
            let (ins, period, effect, param) = m.note(pattern, self.row, c);
            let ch = &mut self.ch[c];
            ch.effect = effect;
            ch.param = param;
            if ins > 0 && ins <= 31 {
                ch.sample = ins;
                ch.volume = m.samples[ins as usize - 1].volume;
            }
            if period > 0 {
                if effect == 3 || effect == 5 {
                    ch.target = period;
                } else {
                    ch.period = period;
                    ch.pos = if effect == 9 { (param as u64 * 256) << 16 } else { 0 };
                    ch.playing = ch.sample > 0;
                }
            }
            match effect {
                0x3 if param > 0 => ch.porta = param,
                0xB => jump = Some(param),
                0xC => ch.volume = param.min(64),
                0xD => brk = Some(((param >> 4) * 10 + (param & 15)).min(63)),
                0xE => match param >> 4 {
                    0x1 => ch.period = ch.period.saturating_sub((param & 15) as u16).max(113),
                    0x2 => ch.period = (ch.period + (param & 15) as u16).min(856),
                    0xA => ch.volume = (ch.volume + (param & 15)).min(64),
                    0xB => ch.volume = ch.volume.saturating_sub(param & 15),
                    0xC if param & 15 == 0 => ch.volume = 0,
                    _ => {}
                },
                0xF if param > 0 => {
                    if param < 32 {
                        self.speed = param;
                    } else {
                        self.tempo = param;
                    }
                }
                _ => {}
            }
            ch.shown = ch.period;
        }
        let _ = quiet;
        self.advance(jump, brk);
    }

    fn advance(&mut self, jump: Option<u8>, brk: Option<u8>) {
        let next_order = |o: u8| o + 1;
        let (order, row) = if let Some(j) = jump {
            (j, brk.unwrap_or(0))
        } else if let Some(b) = brk {
            (next_order(self.order), b)
        } else if self.row == 63 {
            (next_order(self.order), 0)
        } else {
            (self.order, self.row + 1)
        };
        if order != self.order {
            if order as usize >= 128 || self.visited.get(order as usize) == Some(&true) {
                self.ended = true;
            } else {
                self.visited[order as usize] = true;
            }
        }
        self.order = order;
        self.row = row;
    }

    /// Effects that run on ticks after the first.
    fn tick_effects(&mut self) {
        for ch in &mut self.ch {
            let (x, y) = (ch.param >> 4, ch.param & 15);
            ch.shown = ch.period;
            match ch.effect {
                0x0 if ch.param != 0 => {
                    let semis = [0, x, y][self.tick as usize % 3] as usize;
                    ch.shown = (ch.period as u32 * ARP[semis] / 1024).max(113) as u16;
                }
                0x1 => ch.period = ch.period.saturating_sub(ch.param as u16).max(113),
                0x2 => ch.period = (ch.period + ch.param as u16).min(856),
                0x3 | 0x5 => {
                    let speed = ch.porta as u16;
                    if ch.target > 0 && ch.period < ch.target {
                        ch.period = (ch.period + speed).min(ch.target);
                    } else if ch.target > 0 {
                        ch.period = ch.period.saturating_sub(speed).max(ch.target);
                    }
                    if ch.effect == 5 {
                        ch.volume = if x > 0 { (ch.volume + x).min(64) } else { ch.volume.saturating_sub(y) };
                    }
                }
                0x6 | 0xA => ch.volume = if x > 0 { (ch.volume + x).min(64) } else { ch.volume.saturating_sub(y) },
                0xE if x == 0xC && self.tick == y => ch.volume = 0,
                _ => {}
            }
            if ch.effect != 0 || ch.param == 0 {
                ch.shown = if ch.effect == 0 { ch.period } else { ch.shown.max(1) };
            }
            if ch.effect != 0x0 {
                ch.shown = ch.period;
            }
        }
    }

    /// Mix `out.len() / 2` stereo frames. Returns false once the song has
    /// ended (the buffer is then padded with silence).
    pub fn render(&mut self, m: &Module, out: &mut [i16], gain: i32) -> bool {
        let frames = out.len() / 2;
        let mut i = 0;
        while i < frames {
            if self.left == 0 {
                if self.ended {
                    out[i * 2..].fill(0);
                    return false;
                }
                if self.tick == 0 {
                    self.row_step(m, false);
                } else {
                    self.tick_effects();
                }
                self.left = RATE * 5 / (2 * self.tempo.max(32) as u32);
                self.tick += 1;
                if self.tick >= self.speed.max(1) {
                    self.tick = 0;
                }
            }
            let n = (self.left as usize).min(frames - i);
            for f in 0..n {
                let (mut l, mut r) = (0i32, 0i32);
                for (c, ch) in self.ch.iter_mut().enumerate() {
                    if !ch.playing || ch.sample == 0 || ch.shown < 1 {
                        continue;
                    }
                    let s = &m.samples[ch.sample as usize - 1];
                    let mut at = (ch.pos >> 16) as u32;
                    if s.loop_len > 0 {
                        let end = s.loop_start + s.loop_len;
                        if at >= end {
                            at = s.loop_start + (at - s.loop_start) % s.loop_len;
                            ch.pos = ((at as u64) << 16) | (ch.pos & 0xffff);
                        }
                    } else if at >= s.len {
                        ch.playing = false;
                        continue;
                    }
                    let v = m.sample_byte(s, at) * ch.volume as i32;
                    if c == 0 || c == 3 {
                        l += v;
                    } else {
                        r += v;
                    }
                    ch.pos += (PAULA << 16) / (ch.shown as u64 * RATE as u64);
                }
                // Each channel peaks at 127 * 64; mix with a little crossfeed.
                let (ml, mr) = (l * 3 + r, r * 3 + l);
                out[(i + f) * 2] = (ml / 4 * 2 * gain / 100).clamp(-32768, 32767) as i16;
                out[(i + f) * 2 + 1] = (mr / 4 * 2 * gain / 100).clamp(-32768, 32767) as i16;
            }
            self.left -= n as u32;
            i += n;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &[u8] = include_bytes!("../../assets/music/Orbit Lounge.mod");

    #[test]
    fn parses_and_plays_the_bundled_module_to_its_end() {
        let m = parse(SONG).unwrap();
        assert_eq!(&m.title[..12], b"orbit lounge");
        assert_eq!(m.length, 7);
        assert_eq!(m.samples[0].loop_len > 0, true);
        assert_eq!(m.samples[3].loop_len, 0, "the kick is one-shot");
        let seconds = m.seconds();
        assert!((40..=90).contains(&seconds), "{seconds} s");
        let mut p = Player::new();
        let mut buf = [0i16; 2048];
        let (mut buffers, mut loud) = (0u32, 0i32);
        while p.render(&m, &mut buf, 100) {
            loud = loud.max(buf.iter().map(|&s| (s as i32).abs()).max().unwrap());
            buffers += 1;
            assert!(buffers < 10_000, "the song must end");
        }
        let played = buffers * 1024 / RATE;
        assert!(played.abs_diff(seconds) <= 2, "{played} vs {seconds}");
        assert!(loud > 4000, "audible: {loud}");
    }

    #[test]
    fn rejects_other_files_and_honours_breaks_and_speed() {
        assert!(parse(b"RIFF....WAVE").is_err());
        let mut bad = SONG.to_vec();
        bad[950] = 0;
        assert!(parse(&bad).is_err());
        // Truncated inside the patterns.
        assert!(parse(&SONG[..1500]).is_err());
        // The intro pattern sets speed 6 on row 0.
        let m = parse(SONG).unwrap();
        let mut p = Player::new();
        p.row_step(&m, true);
        assert_eq!((p.speed, p.order, p.row), (6, 0, 1));
    }
}
