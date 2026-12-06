//! Bounded views over the GRUB Multiboot2 handoff.
/// Physical memory the boot stub identity-maps (and maps at the kernel
/// base): 0-256 MiB in 2 MiB pages.
pub const MAPPED_RAM: u64 = 256 * 1024 * 1024;
const BOOT_WINDOW: u64 = MAPPED_RAM;
const MAX_INFO_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Channel {
    pub shift: u8,
    pub bits: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Video {
    pub phys: u64,
    pub pitch: u32,
    pub width: u32,
    pub height: u32,
    pub bpp: u8,
    pub channels: [Channel; 3],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Memory {
    pub regions: usize,
    pub usable_regions: usize,
    pub usable_bytes: u64,
}

#[derive(Clone, Copy)]
pub struct Region {
    pub start: u64,
    pub end: u64,
    pub kind: u32,
}

/// A file GRUB loaded beside the kernel with `module2`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Module<'a> {
    pub start: u64,
    pub end: u64,
    pub name: &'a str,
}

#[derive(Clone, Copy)]
pub struct BootInfo<'a> {
    phys: u64,
    data: &'a [u8],
}

impl BootInfo<'static> {
    /// The caller must have validated the GRUB handoff magic and entered
    /// with the bootstrap identity map active. GRUB owns the backing bytes,
    /// which this kernel keeps immutable and never reclaims.
    pub unsafe fn read(phys: u64) -> Option<Self> {
        if phys < 0x1000 || phys & 7 != 0 || phys > BOOT_WINDOW - 8 {
            return None;
        }
        let size = (phys as *const u32).read() as usize;
        if !(16..=MAX_INFO_BYTES).contains(&size) || phys + size as u64 > BOOT_WINDOW {
            return None;
        }
        Self::parse(phys, core::slice::from_raw_parts(phys as *const u8, size))
    }
}

impl<'a> BootInfo<'a> {
    pub fn parse(phys: u64, data: &'a [u8]) -> Option<Self> {
        if data.len() < 16 || data.len() % 8 != 0 || word(data, 0)? as usize != data.len() {
            return None;
        }
        let mut remaining = &data[8..];
        loop {
            let kind = word(remaining, 0)?;
            let size = word(remaining, 4)? as usize;
            let aligned = size.checked_add(7)? & !7;
            if size < 8 || aligned > remaining.len() {
                return None;
            }
            if kind == 0 {
                return (size == 8 && remaining.len() == 8).then_some(Self { phys, data });
            }
            remaining = &remaining[aligned..];
        }
    }

    pub fn address(&self) -> u64 {
        self.phys
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// Every tag's kind and payload, in order.
    fn tags(&self) -> impl Iterator<Item = (u32, &'a [u8])> + 'a {
        let mut remaining: &'a [u8] = &self.data[8..];
        core::iter::from_fn(move || {
            let code = word(remaining, 0)?;
            let size = word(remaining, 4)? as usize;
            if code == 0 || size < 8 || size > remaining.len() {
                return None;
            }
            let payload = &remaining[8..size];
            remaining = remaining.get((size + 7) & !7..).unwrap_or(&[]);
            Some((code, payload))
        })
    }

    /// The module whose command line starts with `name`, if GRUB loaded
    /// one inside the mapped window.
    pub fn module(&self, name: &str) -> Option<Module<'a>> {
        self.tags().filter(|&(kind, _)| kind == 3).find_map(|(_, raw)| {
            let start = u64::from(word(raw, 0)?);
            let end = u64::from(word(raw, 4)?);
            let text = raw.get(8..)?;
            let len = text.iter().position(|&b| b == 0).unwrap_or(text.len());
            let line = core::str::from_utf8(&text[..len]).ok()?;
            let ok = line.split_ascii_whitespace().next() == Some(name);
            (ok && start < end && end <= MAPPED_RAM).then_some(Module { start, end, name: line })
        })
    }

    /// The end of the boot information blob itself.
    pub fn end(&self) -> u64 {
        self.phys + self.data.len() as u64
    }

    /// The largest stretch of usable RAM between `floor` and `ceiling`.
    pub fn free_span(&self, floor: u64, ceiling: u64) -> Option<(u64, u64)> {
        let mut best: Option<(u64, u64)> = None;
        for region in self.regions()? {
            let region = region?;
            if region.kind != 1 {
                continue;
            }
            let start = region.start.max(floor);
            let end = region.end.min(ceiling);
            if start < end && best.is_none_or(|(s, e)| end - start > e - s) {
                best = Some((start, end));
            }
        }
        best
    }

    /// Where the last boot module that reaches into the mapped window
    /// ends, whatever its name (0 without one). A module wholly above the
    /// window cannot overlap anything the kernel maps.
    pub fn modules_end(&self) -> u64 {
        self.tags()
            .filter(|&(kind, _)| kind == 3)
            .filter_map(|(_, raw)| Some((u64::from(word(raw, 0)?), u64::from(word(raw, 4)?))))
            .filter(|&(start, end)| start < end && start < MAPPED_RAM)
            .map(|(_, end)| end)
            .max()
            .unwrap_or(0)
    }

    /// The RAM the kernel's arena may own: the largest usable stretch of
    /// the identity map above the kernel image (which ends at physical
    /// `kernel_end`), every boot module and this boot information,
    /// starting on a 2 MiB boundary.
    pub fn arena_span(&self, kernel_end: u64) -> Option<(u64, u64)> {
        const ALIGN: u64 = 2 << 20;
        let floor = kernel_end.max(self.modules_end()).max(self.end()).max(ALIGN);
        self.free_span(floor.div_ceil(ALIGN) * ALIGN, MAPPED_RAM)
    }

    fn tag(&self, kind: u32) -> Option<&'a [u8]> {
        let mut remaining = &self.data[8..];
        while !remaining.is_empty() {
            let code = word(remaining, 0)?;
            let size = word(remaining, 4)? as usize;
            if code == kind {
                return Some(&remaining[8..size]);
            }
            remaining = &remaining[(size + 7) & !7..];
        }
        None
    }

    /// GRUB's copy of the ACPI RSDP (tag 15, else 14), if it gave one.
    pub fn rsdp(&self) -> Option<&'a [u8]> {
        self.tag(15).or_else(|| self.tag(14))
    }

    pub fn loader(&self) -> Option<&'a str> {
        self.text(2)
    }

    fn text(&self, kind: u32) -> Option<&'a str> {
        let raw = self.tag(kind)?;
        let end = raw.iter().position(|&ch| ch == 0)?;
        let text = core::str::from_utf8(&raw[..end]).ok()?;
        text.bytes()
            .all(|b| (b' '..=b'~').contains(&b))
            .then_some(text)
    }

    /// Whether the kernel command line carries the word `name`.
    fn flag(&self, name: &str) -> bool {
        self.text(1)
            .is_some_and(|cmdline| cmdline.split_ascii_whitespace().any(|s| s == name))
    }

    pub fn serial_only(&self) -> bool {
        self.flag("serial")
    }

    /// The `desktop` argument starts the windowed desktop instead of SLC.
    pub fn desktop(&self) -> bool {
        self.flag("desktop")
    }

    pub fn video(&self) -> Option<Video> {
        let raw = self.tag(8)?;
        if raw.get(21) != Some(&1) {
            return None;
        }
        Some(Video {
            phys: quad(raw, 0)?,
            pitch: word(raw, 8)?,
            width: word(raw, 12)?,
            height: word(raw, 16)?,
            bpp: *raw.get(20)?,
            channels: [
                Channel {
                    shift: *raw.get(24)?,
                    bits: *raw.get(25)?,
                },
                Channel {
                    shift: *raw.get(26)?,
                    bits: *raw.get(27)?,
                },
                Channel {
                    shift: *raw.get(28)?,
                    bits: *raw.get(29)?,
                },
            ],
        })
    }

    fn memory_rows(&self) -> Option<impl Iterator<Item = &'a [u8]> + 'a> {
        let raw = self.tag(6)?;
        let stride = word(raw, 0)? as usize;
        let version = word(raw, 4)?;
        let entries = raw.get(8..)?;
        if version != 0 || stride < 24 || stride % 8 != 0 || entries.len() % stride != 0 {
            return None;
        }
        Some(entries.chunks_exact(stride))
    }

    pub fn regions(&self) -> Option<impl Iterator<Item = Option<Region>> + 'a> {
        Some(self.memory_rows()?.map(|row| {
            let start = quad(row, 0)?;
            Some(Region {
                start,
                end: start.checked_add(quad(row, 8)?)?,
                kind: word(row, 16)?,
            })
        }))
    }

    pub fn memory(&self) -> Option<Memory> {
        let mut memory = Memory::default();
        for region in self.regions()? {
            let region = region?;
            memory.regions += 1;
            if region.kind == 1 {
                memory.usable_bytes = memory.usable_bytes.checked_add(region.end - region.start)?;
                memory.usable_regions += 1;
            }
        }
        Some(memory)
    }

    pub fn clear_of_ram(&self, start: u64, end: u64) -> bool {
        self.regions().is_some_and(|mut regions| {
            regions.all(|region| {
                region.is_some_and(|r| r.kind == 2 || start >= r.end || end <= r.start)
            })
        })
    }
}

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn quad(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}


#[cfg(target_os = "none")]
static mut SAVED_BOOT: Option<BootInfo<'static>> = None;

/// Record the multiboot2 info blob so ring-3 programs can read boot modules
/// (such as /boot/doom.wad) via `nr::BOOT_MOD`.
#[cfg(target_os = "none")]
pub fn register(info: BootInfo<'static>) {
    unsafe { SAVED_BOOT = Some(info); }
}

/// Look up a multiboot2 module by name, returning `(phys_start, byte_len)`.
#[cfg(target_os = "none")]
pub fn module_range(name: &str) -> Option<(u64, u64)> {
    let info = unsafe { (*core::ptr::addr_of!(SAVED_BOOT)).as_ref()? };
    let m = info.module(name)?;
    if m.end <= m.start || m.start < (2 << 20) {
        return None;
    }
    Some((m.start, m.end - m.start))
}

#[cfg(not(target_os = "none"))]
pub fn register(_info: BootInfo<'static>) {}

#[cfg(not(target_os = "none"))]
pub fn module_range(_name: &str) -> Option<(u64, u64)> { None }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_the_tag_walk_and_end_record() {
        let mut bytes = [0u8; 32];
        bytes[0..4].copy_from_slice(&32u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&15u32.to_le_bytes());
        bytes[16..23].copy_from_slice(b"serial\0");
        bytes[28..32].copy_from_slice(&8u32.to_le_bytes());
        let boot = BootInfo::parse(0x1000, &bytes).unwrap();
        assert!(boot.serial_only());
        assert!(!boot.desktop());
        assert_eq!(boot.address(), 0x1000);
        bytes[12] = 7;
        assert!(BootInfo::parse(0x1000, &bytes).is_none());
        bytes[12] = 15;
        bytes[28] = 16;
        assert!(BootInfo::parse(0x1000, &bytes).is_none());
    }

    #[test]
    fn the_desktop_argument_is_a_whole_word() {
        let boot_with = |cmdline: &[u8; 8]| {
            let mut bytes = [0u8; 32];
            bytes[0..4].copy_from_slice(&32u32.to_le_bytes());
            bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
            bytes[12..16].copy_from_slice(&16u32.to_le_bytes());
            bytes[16..24].copy_from_slice(cmdline);
            bytes[28..32].copy_from_slice(&8u32.to_le_bytes());
            BootInfo::parse(0x1000, &bytes).map(|boot| (boot.desktop(), boot.serial_only()))
        };
        assert_eq!(boot_with(b"desktop\0"), Some((true, false)));
        // A command line without its NUL terminator carries no flags.
        assert_eq!(boot_with(b"desktopx"), Some((false, false)));
        assert_eq!(boot_with(b"xdesktp\0"), Some((false, false)));
        assert_eq!(boot_with(b"serial \0"), Some((false, true)));
        assert_eq!(boot_with(b"desk top"), Some((false, false)));
    }

    #[test]
    fn reports_the_real_usable_region_and_detects_overlap() {
        let mut bytes = [0u8; 56];
        for (offset, value) in [(0, 56u32), (8, 6), (12, 40), (16, 24), (40, 1), (52, 8)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[24..32].copy_from_slice(&0x100000u64.to_le_bytes());
        bytes[32..40].copy_from_slice(&0x800000u64.to_le_bytes());
        let boot = BootInfo::parse(0x1000, &bytes).unwrap();
        assert_eq!(boot.memory().unwrap().usable_bytes, 0x800000);
        assert!(!boot.clear_of_ram(0x200000, 0x400000));
        assert!(boot.clear_of_ram(0xfd000000, 0xfd200000));
        assert_eq!(boot.free_span(0x200000, 0x10000000), Some((0x200000, 0x900000)));
        assert_eq!(boot.free_span(0x900000, 0x10000000), None);
    }

    #[test]
    fn finds_a_module_by_its_command_line() {
        let mut bytes = [0u8; 40];
        bytes[0..4].copy_from_slice(&40u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&21u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&0x300000u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&0x400000u32.to_le_bytes());
        bytes[24..29].copy_from_slice(b"doom\0");
        bytes[36..40].copy_from_slice(&8u32.to_le_bytes());
        let boot = BootInfo::parse(0x1000, &bytes).unwrap();
        let module = boot.module("doom").unwrap();
        assert_eq!((module.start, module.end, module.name), (0x300000, 0x400000, "doom"));
        assert_eq!(boot.module("other"), None);
        assert_eq!(boot.end(), 0x1000 + 40);
    }

    #[test]
    fn the_arena_starts_above_the_kernel_and_any_module() {
        // One usable region, 1 MiB to 256 MiB, and a module not named doom.
        let mut bytes = [0u8; 80];
        for (offset, value) in [(0, 80u32), (8, 6), (12, 40), (16, 24), (40, 1), (48, 3), (52, 20), (76, 8)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[24..32].copy_from_slice(&0x10_0000u64.to_le_bytes());
        bytes[32..40].copy_from_slice(&0x0ff0_0000u64.to_le_bytes());
        bytes[56..60].copy_from_slice(&0x0080_0000u32.to_le_bytes());
        bytes[60..64].copy_from_slice(&0x00a0_0001u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"wad\0");
        let boot = BootInfo::parse(0x1000, &bytes).unwrap();
        assert_eq!(boot.modules_end(), 0x00a0_0001);
        // The module ends above the kernel: round its end up to 2 MiB.
        assert_eq!(boot.arena_span(0x0040_0000), Some((0x00c0_0000, MAPPED_RAM)));
        // The kernel ends above the module.
        assert_eq!(boot.arena_span(0x00e0_0000), Some((0x00e0_0000, MAPPED_RAM)));

        // No module at all: the kernel image and the 2 MiB floor decide.
        let mut bare = [0u8; 56];
        for (offset, value) in [(0, 56u32), (8, 6), (12, 40), (16, 24), (40, 1), (52, 8)] {
            bare[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bare[24..32].copy_from_slice(&0x10_0000u64.to_le_bytes());
        bare[32..40].copy_from_slice(&0x0ff0_0000u64.to_le_bytes());
        let boot = BootInfo::parse(0x1000, &bare).unwrap();
        assert_eq!(boot.modules_end(), 0);
        assert_eq!(boot.arena_span(0x0030_0001), Some((0x0040_0000, MAPPED_RAM)));
        assert_eq!(boot.arena_span(0), Some((0x0020_0000, MAPPED_RAM)));
        assert_eq!(boot.arena_span(MAPPED_RAM), None);
    }
}
