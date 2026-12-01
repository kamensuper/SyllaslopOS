//! Sound output: an Intel AC'97 codec (QEMU's `-device AC97`) playing
//! 48 kHz 16-bit stereo from a ring of 32 DMA buffers. The desktop calls
//! `feed` often; it refills whatever buffers the card has finished with.
//! On the host there is no card: `feed` accepts a couple of buffers per
//! call and throws them away, which is enough to drive the player in tests.

/// Stereo frames in one buffer (about 21 ms at 48 kHz).
pub const FRAMES: usize = 1024;
pub const RATE: u32 = 48_000;
pub type Buffer = [i16; FRAMES * 2];

pub mod tracker;
#[cfg(target_os = "none")]
mod ac97;

/// Ask `fill` for as many buffers as the card can take now. `fill` returns
/// false when it has nothing more (the buffer it was given is then
/// silence). Returns how many buffers were queued.
#[cfg(target_os = "none")]
pub fn feed(fill: &mut dyn FnMut(&mut Buffer) -> bool) -> Result<usize, &'static str> {
    ac97::with_card(|card| card.feed(fill)).ok_or("No sound card was found (Syllaslop needs an AC'97).")
}

/// Stop playback and forget the queued buffers.
#[cfg(target_os = "none")]
pub fn stop() {
    ac97::with_card(|card| card.stop());
}

#[cfg(not(target_os = "none"))]
pub fn feed(fill: &mut dyn FnMut(&mut Buffer) -> bool) -> Result<usize, &'static str> {
    let mut buffer = [0i16; FRAMES * 2];
    let mut n = 0;
    while n < 2 && fill(&mut buffer) {
        n += 1;
    }
    Ok(n)
}

#[cfg(not(target_os = "none"))]
pub fn stop() {}
