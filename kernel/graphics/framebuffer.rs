use core::arch::asm;
use core::cell::UnsafeCell;
use core::ptr::write_volatile;

use crate::bootinfo::{BootInfo, Channel, Video};
use crate::mmio::{self, Caching, HUGE_PAGE, MAX_MMIO, MIN_MMIO};

use super::{mix, render, Atlas, Color, Font, Ink, Rect, BODY, MAX_GLYPH_BYTES, MAX_SCALE};

/// The largest framebuffer aperture `attach` will map.
const MAX_MAPPING: u64 = 64 * 1024 * 1024;

pub struct Framebuffer {
    base: *mut u8,
    video: Video,
    writes: u64,
    caching: Caching,
    volatile: bool,
    glyphs: Option<&'static mut Atlas>,
}

/// Where the fatal crash path may draw. Written once by `attach`.
struct CrashTarget(UnsafeCell<Option<(usize, Video)>>);

// SAFETY: written once on the boot CPU before any crash can be reported.
unsafe impl Sync for CrashTarget {}

static CRASH_TARGET: CrashTarget = CrashTarget(UnsafeCell::new(None));

impl Framebuffer {
    /// Call once, on the boot CPU with interrupts masked and the entry
    /// stub's page tables active. The GRUB framebuffer must still be owned.
    pub unsafe fn attach(boot: &BootInfo<'_>) -> Option<Self> {
        let video = boot.video()?;
        let (start, end) = aperture(video)?;
        if !boot.clear_of_ram(start, end) {
            return None;
        }
        let (cache, caching) = mmio::write_combining_flags();
        // `aperture` and `clear_of_ram` establish what `map_aperture` needs:
        // 2 MiB bounds inside the device range, no RAM, at most 32 leaves.
        let window = mmio::map_aperture(start, end, cache);
        let base = window.add((video.phys - start) as usize);
        *CRASH_TARGET.0.get() = Some((base as usize, video));
        Some(Self {
            base,
            video,
            writes: 0,
            caching,
            volatile: true,
            glyphs: Atlas::take(),
        })
    }

    pub fn video(&self) -> Video {
        self.video
    }

    pub fn caching(&self) -> Caching {
        self.caching
    }

    pub fn bytes_written(&self) -> u64 {
        self.writes * u64::from(self.video.bpp / 8)
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.video.width, self.video.height)
    }

    /// Bytes an off-screen copy of this display needs (see `shadow`).
    pub fn shadow_bytes(&self) -> usize {
        self.video.pitch as usize * self.video.height as usize
    }

    /// An off-screen framebuffer laid out exactly like this one, drawn in
    /// `memory` (at least `shadow_bytes` long, 8-byte aligned). It takes
    /// over the glyph atlas, since text is then drawn off screen; copy
    /// finished areas to the display with `present`.
    pub fn shadow(&mut self, memory: &'static mut [u8]) -> Option<Self> {
        if memory.len() < self.shadow_bytes() || memory.as_ptr() as usize % 8 != 0 {
            return None;
        }
        Some(Self {
            base: memory.as_mut_ptr(),
            video: self.video,
            writes: 0,
            caching: self.caching,
            volatile: false,
            glyphs: self.glyphs.take(),
        })
    }

    /// Copy `rect` from `from`, a `shadow` of this display, onto it.
    pub fn present(&mut self, from: &Self, rect: Rect) {
        let rect = rect.intersect(self.bounds());
        if rect.is_empty() || from.video.pitch != self.video.pitch || from.video.bpp != self.video.bpp {
            return;
        }
        let bytes = usize::from(self.video.bpp / 8);
        let pitch = self.video.pitch as usize;
        for y in rect.y..rect.bottom() {
            let offset = y as usize * pitch + rect.x as usize * bytes;
            // SAFETY: both buffers share this display's validated layout and
            // the rows were clipped to its bounds above.
            unsafe {
                let source = from.base.add(offset);
                let target = self.base.add(offset);
                if bytes == 4 {
                    let mut source = source.cast::<u32>();
                    let mut target = target.cast::<u32>();
                    let mut count = rect.w as usize;
                    if count > 0 && (target as usize) & 7 != 0 && (source as usize) & 7 != 0 {
                        write_volatile(target, source.read());
                        source = source.add(1);
                        target = target.add(1);
                        count -= 1;
                    }
                    if (target as usize) & 7 == 0 && (source as usize) & 7 == 0 {
                        let pairs = count / 2;
                        let (src64, dst64) = (source.cast::<u64>(), target.cast::<u64>());
                        for i in 0..pairs {
                            write_volatile(dst64.add(i), src64.add(i).read());
                        }
                        source = source.add(pairs * 2);
                        target = target.add(pairs * 2);
                        count &= 1;
                    }
                    for i in 0..count {
                        write_volatile(target.add(i), source.add(i).read());
                    }
                } else {
                    for i in 0..rect.w as usize * bytes {
                        write_volatile(target.add(i), source.add(i).read());
                    }
                }
            }
        }
        self.writes += u64::from(rect.w) * u64::from(rect.h);
    }

    /// Drain write-combining buffers so a finished frame reaches the device.
    pub fn flush(&self) {
        // SAFETY: SFENCE only orders and drains stores. Every x86-64 CPU has it.
        unsafe { asm!("sfence", options(nostack, preserves_flags)) };
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        let rect = rect.intersect(self.bounds());
        if rect.is_empty() {
            return;
        }
        let value = packed(color, self.video.channels);
        if !self.volatile && self.video.bpp == 32 {
            let pitch = self.video.pitch as usize;
            for y in rect.y..rect.y + rect.h {
                let offset = y as usize * pitch + rect.x as usize * 4;
                // SAFETY: rect is clipped to validated bounds and 32bpp rows are u32-aligned.
                let row = unsafe {
                    core::slice::from_raw_parts_mut(self.base.add(offset).cast::<u32>(), rect.w as usize)
                };
                row.fill(value);
            }
            self.writes += u64::from(rect.w) * u64::from(rect.h);
            return;
        }
        for y in rect.y..rect.y + rect.h {
            for x in rect.x..rect.x + rect.w {
                self.store(x, y, value);
            }
        }
    }

    /// Write one pixel. Points outside the display are ignored.
    pub fn pixel(&mut self, x: u32, y: u32, color: Color) {
        if self.bounds().contains(x, y) {
            let value = packed(color, self.video.channels);
            self.store(x, y, value);
        }
    }

    /// Write a run of pixels along row `y` from column `x`; whatever falls
    /// off the display is dropped.
    pub fn row(&mut self, x: u32, y: u32, colors: &[Color]) {
        if y >= self.video.height || x >= self.video.width {
            return;
        }
        let count = colors.len().min((self.video.width - x) as usize);
        if count == 0 {
            return;
        }
        if !self.volatile && self.video.bpp == 32 {
            let offset = y as usize * self.video.pitch as usize + x as usize * 4;
            // SAFETY: x..x+count and y are clipped to validated bounds; 32bpp rows are u32-aligned.
            let dst = unsafe {
                core::slice::from_raw_parts_mut(self.base.add(offset).cast::<u32>(), count)
            };
            let [r, g, b] = self.video.channels;
            if r.bits == 8 && g.bits == 8 && b.bits == 8 && r.shift == 16 && g.shift == 8 && b.shift == 0 {
                for (out, &c) in dst.iter_mut().zip(&colors[..count]) {
                    *out = (u32::from(c.0) << 16) | (u32::from(c.1) << 8) | u32::from(c.2);
                }
            } else {
                let channels = self.video.channels;
                for (out, &c) in dst.iter_mut().zip(&colors[..count]) {
                    *out = packed(c, channels);
                }
            }
            self.writes += count as u64;
            return;
        }
        for (i, &color) in colors[..count].iter().enumerate() {
            let value = packed(color, self.video.channels);
            self.store(x + i as u32, y, value);
        }
    }

    /// Draw monospaced text. Each glyph is rasterized from its outline at
    /// the requested scale, so enlarged text keeps smooth edges. A zero
    /// scale draws nothing.
    pub fn text(&mut self, rect: Rect, text: &[u8], font: &Font, scale: u32, ink: Ink) {
        self.text_clipped(rect, rect, text, font, scale, ink);
    }

    /// Lay text out from the top-left of `rect`, clipped to `rect`, and
    /// write only pixels that are also inside `clip`. A partial repaint uses
    /// this so it cannot overdraw what lies outside its damage.
    pub fn text_clipped(
        &mut self,
        rect: Rect,
        clip: Rect,
        text: &[u8],
        font: &Font,
        scale: u32,
        ink: Ink,
    ) {
        if scale == 0 {
            return;
        }
        let clip = rect.intersect(clip);
        if clip.is_empty() {
            return;
        }
        let scale = scale.min(MAX_SCALE);
        let (w, h) = (font.w * scale, font.h * scale);
        let bytes = (w * h) as usize;
        let mut glyph = [0u8; MAX_GLYPH_BYTES];
        for (index, &byte) in text.iter().take((rect.w / w) as usize).enumerate() {
            if byte == b' ' {
                continue;
            }
            let at = (rect.x + index as u32 * w, rect.y);
            if !Rect::new(at.0, at.1, w, h).intersects(clip) {
                continue;
            }
            let code = if (32..=126).contains(&byte) {
                byte
            } else {
                b'?'
            };
            match self.glyphs.as_deref_mut() {
                Some(atlas) => glyph[..bytes].copy_from_slice(atlas.glyph(font, scale, code)),
                None => render(font, scale, code, &mut glyph[..bytes]),
            }
            self.mask(at, (w, h), &glyph[..bytes], ink, clip);
        }
    }

    fn mask(&mut self, at: (u32, u32), size: (u32, u32), mask: &[u8], ink: Ink, clip: Rect) {
        let rect = Rect::new(at.0, at.1, size.0, size.1)
            .intersect(clip)
            .intersect(self.bounds());
        let solid = packed(ink.fore, self.video.channels);
        for y in rect.y..rect.y + rect.h {
            let row = ((y - at.1) * size.0) as usize;
            for x in rect.x..rect.x + rect.w {
                let alpha = mask[row + (x - at.0) as usize];
                if alpha == 255 {
                    self.store(x, y, solid);
                } else if alpha != 0 {
                    self.store(
                        x,
                        y,
                        packed(mix(ink.back, ink.fore, alpha), self.video.channels),
                    );
                }
            }
        }
    }

    fn store(&mut self, x: u32, y: u32, value: u32) {
        let bytes = usize::from(self.video.bpp / 8);
        let offset = y as usize * self.video.pitch as usize + x as usize * bytes;
        // SAFETY: all callers clip to validated dimensions. attach checked the
        // full padded extent and, for a u32 store, pixel and row alignment.
        unsafe {
            let pixel = self.base.add(offset);
            if bytes == 4 {
                if self.volatile {
                    write_volatile(pixel.cast::<u32>(), value);
                } else {
                    pixel.cast::<u32>().write(value);
                }
            } else {
                let raw = value.to_le_bytes();
                for (index, byte) in raw[..3].iter().enumerate() {
                    if self.volatile {
                        write_volatile(pixel.add(index), *byte);
                    } else {
                        pixel.add(index).write(*byte);
                    }
                }
            }
        }
        self.writes += 1;
    }
}

/// Paint a crash report over the whole display.
///
/// The caller must be the fatal crash path: it never returns control to
/// the code that owns the console framebuffer, so drawing through a second
/// handle cannot be observed by that owner.
pub unsafe fn crash_screen<'a>(lines: impl Iterator<Item = &'a [u8]>) {
    let Some((base, video)) = *CRASH_TARGET.0.get() else {
        return;
    };
    let mut frame = Framebuffer {
        base: base as *mut u8,
        video,
        writes: 0,
        caching: Caching::Uncached,
        volatile: true,
        glyphs: None,
    };
    let back = Color(38, 12, 16);
    frame.fill(frame.bounds(), back);
    let width = video.width.saturating_sub(64);
    for (row, line) in lines.enumerate() {
        let y = 32 + row as u32 * 22;
        if y + BODY.h > video.height {
            break;
        }
        let fore = if row == 0 {
            Color(255, 186, 186)
        } else {
            Color(236, 228, 230)
        };
        frame.text(Rect::new(32, y, width, BODY.h), line, &BODY, 1, Ink { fore, back });
    }
    frame.flush();
}

fn packed(color: Color, channels: [Channel; 3]) -> u32 {
    let [r, g, b] = channels;
    let sample =
        |value: u8, channel: Channel| (u32::from(value) >> (8 - channel.bits)) << channel.shift;
    sample(color.0, r) | sample(color.1, g) | sample(color.2, b)
}

fn aperture(video: Video) -> Option<(u64, u64)> {
    if !(640..=4096).contains(&video.width)
        || !(480..=2304).contains(&video.height)
        || !matches!(video.bpp, 24 | 32)
        || video.pitch < video.width * u32::from(video.bpp / 8)
        || (video.bpp == 32 && (video.pitch % 4 != 0 || video.phys % 4 != 0))
        || !(MIN_MMIO..MAX_MMIO).contains(&video.phys)
    {
        return None;
    }
    let mut used = 0u32;
    for channel in video.channels {
        if !(1..=8).contains(&channel.bits)
            || u16::from(channel.bits) + u16::from(channel.shift) > u16::from(video.bpp)
        {
            return None;
        }
        let mask = ((1u32 << channel.bits) - 1) << channel.shift;
        if used & mask != 0 {
            return None;
        }
        used |= mask;
    }
    let upper = video
        .phys
        .checked_add(u64::from(video.pitch) * u64::from(video.height))?;
    let start = video.phys & !(HUGE_PAGE - 1);
    let end = upper.checked_add(HUGE_PAGE - 1)? & !(HUGE_PAGE - 1);
    (end <= MAX_MMIO && end - start <= MAX_MAPPING).then_some((start, end))
}


/// Return `(width, height, pitch, bpp)` of the active hardware framebuffer.
pub fn fb_info() -> Option<(u32, u32, u32, u32)> {
    // SAFETY: CRASH_TARGET is written once on the boot CPU during framebuffer attach.
    let target = unsafe { *CRASH_TARGET.0.get() }?;
    let v = target.1;
    Some((v.width, v.height, v.pitch, u32::from(v.bpp)))
}

/// Copy `pixels` (0x00RRGGBB) into row `y` starting at `x` of the hardware framebuffer.
pub fn fb_blit_row(x: u32, y: u32, pixels: &[u32]) -> bool {
    let Some((base, v)) = (unsafe { *CRASH_TARGET.0.get() }) else { return false; };
    if y >= v.height || x >= v.width || v.bpp != 32 {
        return false;
    }
    let count = pixels.len().min((v.width - x) as usize);
    let row_ptr = (base + y as usize * v.pitch as usize) as *mut u32;
    unsafe {
        for i in 0..count {
            core::ptr::write_volatile(row_ptr.add(x as usize + i), pixels[i]);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video() -> Video {
        Video {
            phys: 0xfd00_0000,
            pitch: 640 * 4 + 16,
            width: 640,
            height: 480,
            bpp: 32,
            channels: [
                Channel { shift: 16, bits: 8 },
                Channel { shift: 8, bits: 8 },
                Channel { shift: 0, bits: 8 },
            ],
        }
    }

    fn canvas(storage: &mut [u32], width: u32, height: u32) -> Framebuffer {
        Framebuffer {
            base: storage.as_mut_ptr().cast(),
            video: Video {
                width,
                height,
                pitch: width * 4,
                ..video()
            },
            writes: 0,
            caching: Caching::Uncached,
            volatile: false,
            glyphs: None,
        }
    }

    #[test]
    fn validates_pitch_and_channel_overlaps() {
        let mut fb = video();
        assert_eq!(aperture(fb), Some((0xfd00_0000, 0xfd20_0000)));
        fb.channels[0].shift = 8;
        assert!(aperture(fb).is_none());
        fb = video();
        fb.pitch = 100;
        assert!(aperture(fb).is_none());
        fb = video();
        fb.phys = 0xffff_fffc;
        assert!(aperture(fb).is_none());
    }

    #[test]
    fn clipped_spans_leave_padding_alone() {
        let mut storage = [0x5a5a_5a5au32; 8];
        let mut fb = Framebuffer {
            base: storage.as_mut_ptr().cast(),
            video: Video {
                width: 3,
                height: 2,
                pitch: 16,
                ..video()
            },
            writes: 0,
            caching: Caching::Uncached,
            volatile: false,
            glyphs: None,
        };
        fb.fill(Rect::new(2, 0, u32::MAX, 4), Color(1, 2, 3));
        assert_eq!(
            storage,
            [
                0x5a5a_5a5a,
                0x5a5a_5a5a,
                0x010203,
                0x5a5a_5a5a,
                0x5a5a_5a5a,
                0x5a5a_5a5a,
                0x010203,
                0x5a5a_5a5a
            ]
        );
        assert_eq!(fb.bytes_written(), 8);
    }

    #[test]
    fn text_is_clipped_to_its_rectangle() {
        let mut storage = [0u32; 64 * 40];
        let mut fb = canvas(&mut storage, 64, 40);
        let ink = Ink {
            fore: Color(255, 255, 255),
            back: Color(0, 0, 0),
        };
        fb.text(Rect::new(0, 0, 18, 18), b"MMMM", &BODY, 1, ink);
        let inked = |x: usize, y: usize| storage[y * 64 + x] != 0;
        assert!((0..18).any(|y| (0..18).any(|x| inked(x, y))));
        assert!((0..40).all(|y| (18..64).all(|x| !inked(x, y))));
    }

    #[test]
    fn clipped_text_keeps_its_layout_and_respects_the_damage() {
        let ink = Ink {
            fore: Color(255, 255, 255),
            back: Color(0, 0, 0),
        };
        let mut full = [0u32; 64 * 40];
        canvas(&mut full, 64, 40).text(Rect::new(0, 0, 64, 18), b"MMMMMMM", &BODY, 1, ink);
        let mut part = [0u32; 64 * 40];
        let damage = Rect::new(20, 4, 20, 8);
        canvas(&mut part, 64, 40).text_clipped(
            Rect::new(0, 0, 64, 18),
            damage,
            b"MMMMMMM",
            &BODY,
            1,
            ink,
        );
        for y in 0..40u32 {
            for x in 0..64u32 {
                let index = (y * 64 + x) as usize;
                let expected = if damage.contains(x, y) { full[index] } else { 0 };
                assert_eq!(part[index], expected, "pixel {x},{y}");
            }
        }
        assert!(part.iter().any(|&pixel| pixel != 0));
    }

    #[test]
    fn zero_scale_draws_nothing() {
        let mut storage = [0x5a5a_5a5au32; 64 * 40];
        let mut fb = canvas(&mut storage, 64, 40);
        let ink = Ink {
            fore: Color(255, 255, 255),
            back: Color(0, 0, 0),
        };
        fb.text(Rect::new(0, 0, 64, 40), b"MMMM", &BODY, 0, ink);
        assert_eq!(fb.bytes_written(), 0);
        assert!(storage.iter().all(|&pixel| pixel == 0x5a5a_5a5a));
    }

    #[test]
    fn pixels_outside_the_display_are_ignored() {
        let mut storage = [0u32; 4 * 4];
        let mut fb = canvas(&mut storage, 4, 4);
        fb.pixel(3, 3, Color(1, 2, 3));
        fb.pixel(4, 0, Color(1, 2, 3));
        fb.pixel(0, 4, Color(1, 2, 3));
        assert_eq!(fb.bytes_written(), 4);
        assert_eq!(storage[15], 0x010203);
    }

    #[test]
    fn present_copies_every_alignment_and_clips() {
        let mut src_words = [0u64; 16 * 8 / 2];
        let mut dst_words = [0u64; 16 * 8 / 2];
        let src_pixels = unsafe {
            core::slice::from_raw_parts_mut(src_words.as_mut_ptr().cast::<u32>(), 16 * 8)
        };
        for (i, p) in src_pixels.iter_mut().enumerate() {
            *p = 0x1000_0000 + i as u32;
        }
        let src_fb = canvas(src_pixels, 16, 8);
        let rects = [
            Rect::new(0, 0, 6, 2),   // even x, even w (pure u64)
            Rect::new(1, 1, 6, 2),   // odd x, even w (u32 + u64 + u32)
            Rect::new(1, 2, 5, 2),   // odd x, odd w (u32 + u64)
            Rect::new(2, 3, 5, 2),   // even x, odd w (u64 + u32)
            Rect::new(3, 4, 1, 3),   // 1px wide at odd x
            Rect::new(13, 6, 10, 5), // clipped at right & bottom edges
        ];
        for rect in rects {
            dst_words.fill(0xdead_beef_dead_beef);
            let dst_pixels = unsafe {
                core::slice::from_raw_parts_mut(dst_words.as_mut_ptr().cast::<u32>(), 16 * 8)
            };
            let mut dst_fb = canvas(dst_pixels, 16, 8);
            dst_fb.present(&src_fb, rect);
            let clipped = rect.intersect(dst_fb.bounds());
            assert_eq!(dst_fb.bytes_written(), u64::from(clipped.w) * u64::from(clipped.h) * 4);
            for y in 0..8u32 {
                for x in 0..16u32 {
                    let idx = (y * 16 + x) as usize;
                    let expected = if clipped.contains(x, y) {
                        0x1000_0000 + idx as u32
                    } else {
                        0xdead_beef
                    };
                    assert_eq!(dst_pixels[idx], expected, "rect {rect:?} pixel {x},{y}");
                }
            }
        }
    }
}
