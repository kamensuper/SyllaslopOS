//! Graphics resources from the WAD: palettes, light maps, wall textures
//! (composited from patches on first use and cached), flats, sprite frames
//! and the status bar font.

use super::info::{FRAMES, SPRITE_NAMES};
use super::wad::{i16le, i32le, name8, u16le, u32le, Wad};
use crate::arena::{Arena, Zeroable};

pub const NONE: u16 = u16::MAX;
/// The flat index of the sky.
pub const SKY: u16 = u16::MAX - 1;

const MAX_TEXTURES: usize = 4096;
const MAX_PATCH_NAMES: usize = 4096;
const HASH: usize = 8192;
/// Texels of composited wall textures kept at once (u16 each).
const CACHE_TEXELS: usize = 12 * 1024 * 1024;

/// A picture in the WAD's column format.
#[derive(Clone, Copy)]
pub struct Patch {
    data: &'static [u8],
}

impl Patch {
    pub fn new(data: &'static [u8]) -> Option<Self> {
        if data.len() < 8 {
            return None;
        }
        let width = u16le(data, 0) as usize;
        let height = u16le(data, 2);
        if width == 0 || width > 2048 || height == 0 || height > 2048 || data.len() < 8 + width * 4 {
            return None;
        }
        Some(Self { data })
    }

    pub fn width(&self) -> i32 {
        i32::from(u16le(self.data, 0))
    }

    pub fn height(&self) -> i32 {
        i32::from(u16le(self.data, 2))
    }

    pub fn left(&self) -> i32 {
        i32::from(i16le(self.data, 4))
    }

    pub fn top(&self) -> i32 {
        i32::from(i16le(self.data, 6))
    }

    /// The posts of column `x`: (first row, pixels).
    pub fn column(&self, x: i32) -> Posts {
        let at = if (0..self.width()).contains(&x) {
            u32le(self.data, 8 + x as usize * 4) as usize
        } else {
            usize::MAX
        };
        Posts {
            data: self.data,
            at,
        }
    }
}

pub struct Posts {
    data: &'static [u8],
    at: usize,
}

impl Iterator for Posts {
    type Item = (i32, &'static [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let top = *self.data.get(self.at)?;
        if top == 0xff {
            return None;
        }
        let len = usize::from(*self.data.get(self.at + 1)?);
        let pixels = self.data.get(self.at + 3..self.at + 3 + len)?;
        self.at += len + 4;
        Some((i32::from(top), pixels))
    }
}

#[derive(Clone, Copy)]
pub struct Texture {
    pub name: [u8; 8],
    pub width: u16,
    pub height: u16,
    lump: u16,
    offset: u32,
    patches: u16,
    /// Start of the composited texels in the cache, plus one; zero when
    /// not composited.
    cache: u32,
}

unsafe impl Zeroable for Texture {}

pub struct Gfx {
    wad: Wad,
    playpal: &'static [u8],
    colormap: &'static [u8],
    textures: &'static mut [Texture],
    texture_count: usize,
    texture_hash: &'static mut [u16],
    pnames: &'static mut [u16],
    cache: &'static mut [u16],
    cache_used: usize,
    flats: (usize, usize),
    flat_hash: &'static mut [u16],
    sprites: (usize, usize),
    frames: &'static mut [u16],
    font: [u16; 64],
    pub sky: u16,
}

fn hash(name: &[u8; 8]) -> usize {
    let mut h: u32 = 2_166_136_261;
    for &byte in name.iter().take_while(|&&b| b != 0) {
        h = (h ^ u32::from(byte)).wrapping_mul(16_777_619);
    }
    h as usize % HASH
}

impl Gfx {
    pub fn load(wad: Wad, arena: &mut Arena) -> Result<Self, &'static str> {
        let playpal = wad.lump(wad.find(b"PLAYPAL").ok_or("the WAD has no PLAYPAL")?);
        let colormap = wad.lump(wad.find(b"COLORMAP").ok_or("the WAD has no COLORMAP")?);
        if playpal.len() < 768 || colormap.len() < 34 * 256 {
            return Err("the palette or light maps are truncated");
        }
        let memory = "not enough memory for the game";
        let mut gfx = Self {
            wad,
            playpal,
            colormap,
            textures: arena.slice(MAX_TEXTURES).ok_or(memory)?,
            texture_count: 0,
            texture_hash: arena.slice(HASH).ok_or(memory)?,
            pnames: arena.slice(MAX_PATCH_NAMES).ok_or(memory)?,
            cache: arena.slice(CACHE_TEXELS).ok_or(memory)?,
            cache_used: 0,
            flats: wad.section(b"F_START", b"F_END").or_else(|| wad.section(b"FF_START", b"FF_END")).ok_or("the WAD has no flats")?,
            flat_hash: arena.slice(HASH).ok_or(memory)?,
            sprites: wad.section(b"S_START", b"S_END").or_else(|| wad.section(b"SS_START", b"SS_END")).ok_or("the WAD has no sprites")?,
            frames: arena.slice(SPRITE_NAMES.len() * FRAMES * 8).ok_or(memory)?,
            font: [NONE; 64],
            sky: NONE,
        };
        gfx.texture_hash.fill(NONE);
        gfx.flat_hash.fill(NONE);
        gfx.read_patch_names();
        for name in [b"TEXTURE1".as_slice(), b"TEXTURE2"] {
            if let Some(lump) = wad.find(name) {
                gfx.read_textures(lump);
            }
        }
        if gfx.texture_count == 0 {
            return Err("the WAD has no wall textures");
        }
        gfx.index_flats();
        gfx.index_sprites();
        for (slot, code) in gfx.font.iter_mut().zip(33u8..) {
            let name = [b'S', b'T', b'C', b'F', b'N', b'0' + code / 100, b'0' + code / 10 % 10, b'0' + code % 10];
            *slot = wad.find(&name).map_or(NONE, |i| i as u16);
        }
        gfx.sky = gfx.texture(b"SKY1");
        Ok(gfx)
    }

    fn read_patch_names(&mut self) {
        self.pnames.fill(NONE);
        let Some(index) = self.wad.find(b"PNAMES") else {
            return;
        };
        let lump = self.wad.lump(index);
        let count = (i32le(lump, 0).max(0) as usize).min(MAX_PATCH_NAMES);
        let patches = self.wad.section(b"P_START", b"P_END").unwrap_or((0, self.wad.len()));
        for slot in 0..count {
            let Some(raw) = lump.get(4 + slot * 8..12 + slot * 8) else {
                break;
            };
            let found = self
                .wad
                .find_in(raw, patches.0, patches.1)
                .or_else(|| self.wad.find(raw));
            self.pnames[slot] = found.map_or(NONE, |i| i as u16);
        }
    }

    fn read_textures(&mut self, index: usize) {
        let lump = self.wad.lump(index);
        let count = i32le(lump, 0).max(0) as usize;
        for entry in 0..count {
            if self.texture_count >= MAX_TEXTURES {
                break;
            }
            let offset = i32le(lump, 4 + entry * 4).max(0) as usize;
            let Some(header) = lump.get(offset..offset + 22) else {
                continue;
            };
            let patches = u16le(header, 20);
            if lump.len() < offset + 22 + usize::from(patches) * 10 {
                continue;
            }
            let texture = Texture {
                name: name8(&header[..8]),
                width: u16le(header, 12),
                height: u16le(header, 14),
                lump: index as u16,
                offset: offset as u32,
                patches,
                cache: 0,
            };
            if texture.width == 0 || texture.height == 0 {
                continue;
            }
            let number = self.texture_count as u16;
            self.textures[self.texture_count] = texture;
            self.texture_count += 1;
            let mut slot = hash(&texture.name);
            // Later definitions win, as they would in a later lump.
            while self.texture_hash[slot] != NONE
                && self.textures[usize::from(self.texture_hash[slot])].name != texture.name
            {
                slot = (slot + 1) % HASH;
            }
            self.texture_hash[slot] = number;
        }
    }

    fn index_flats(&mut self) {
        for index in self.flats.0..self.flats.1 {
            if self.wad.lump(index).len() < 4096 {
                continue;
            }
            let name = self.wad.name(index);
            let mut slot = hash(&name);
            while self.flat_hash[slot] != NONE && self.wad.name(usize::from(self.flat_hash[slot])) != name {
                slot = (slot + 1) % HASH;
            }
            self.flat_hash[slot] = index as u16;
        }
    }

    fn index_sprites(&mut self) {
        self.frames.fill(0);
        for index in self.sprites.0..self.sprites.1 {
            let name = self.wad.name(index);
            let Some(sprite) = SPRITE_NAMES.iter().position(|s| *s == name[..4]) else {
                continue;
            };
            for (at, flip) in [(4, false), (6, true)] {
                let frame = name[at].wrapping_sub(b'A') as usize;
                let rotation = name[at + 1].wrapping_sub(b'0') as usize;
                if frame >= FRAMES || rotation > 8 || (flip && name[at] == 0) {
                    continue;
                }
                let value = (index as u16 + 1) | if flip { 0x8000 } else { 0 };
                let base = (sprite * FRAMES + frame) * 8;
                if rotation == 0 {
                    self.frames[base..base + 8].fill(value);
                } else {
                    self.frames[base + rotation - 1] = value;
                }
            }
        }
    }

    pub fn wad(&self) -> &Wad {
        &self.wad
    }

    /// Palette `index` (0 normal, 1-8 pain, 9-12 pickup, 13 suit) as RGB.
    pub fn palette(&self, index: usize) -> &'static [u8] {
        let count = self.playpal.len() / 768;
        let index = if index < count { index } else { 0 };
        &self.playpal[index * 768..index * 768 + 768]
    }

    /// Light map `level`: 0 is full bright, 31 darkest, 32 invulnerable.
    pub fn colormap(&self, level: usize) -> &'static [u8] {
        let level = level.min(33);
        &self.colormap[level * 256..level * 256 + 256]
    }

    /// The texture called `name`, `NONE` for "-" or unknown names.
    pub fn texture(&self, name: &[u8]) -> u16 {
        let name = name8(name);
        if name[0] == 0 || name[0] == b'-' {
            return NONE;
        }
        let mut slot = hash(&name);
        loop {
            let number = self.texture_hash[slot];
            if number == NONE || self.textures[usize::from(number)].name == name {
                return number;
            }
            slot = (slot + 1) % HASH;
        }
    }

    pub fn texture_info(&self, number: u16) -> Option<&Texture> {
        self.textures[..self.texture_count].get(usize::from(number))
    }

    pub fn texture_name(&self, number: u16) -> [u8; 8] {
        self.texture_info(number).map_or([0; 8], |t| t.name)
    }

    pub fn texture_height(&self, number: u16) -> i32 {
        self.texture_info(number).map_or(0, |t| i32::from(t.height))
    }

    /// The flat called `name`: its lump, or `SKY`.
    pub fn flat(&self, name: &[u8]) -> u16 {
        let name = name8(name);
        if name == name8(b"F_SKY1") {
            return SKY;
        }
        let mut slot = hash(&name);
        loop {
            let index = self.flat_hash[slot];
            if index == NONE || self.wad.name(usize::from(index)) == name {
                return index;
            }
            slot = (slot + 1) % HASH;
        }
    }

    /// The 64 x 64 pixels of a flat, row by row.
    pub fn flat_pixels(&self, flat: u16) -> Option<&'static [u8]> {
        if flat == NONE || flat == SKY {
            return None;
        }
        self.wad.lump(usize::from(flat)).get(..4096)
    }

    /// Column `u` (wrapped) of texture `number`, top to bottom; each texel
    /// is 0x100 | palette index, or 0 where no patch covers it.
    pub fn column(&mut self, number: u16, u: i32) -> &[u16] {
        let Some(&texture) = self.textures[..self.texture_count].get(usize::from(number)) else {
            return &[];
        };
        let start = match texture.cache {
            0 => match self.composite(usize::from(number)) {
                Some(start) => start,
                None => return &[],
            },
            cached => cached as usize - 1,
        };
        let (w, h) = (i32::from(texture.width), usize::from(texture.height));
        let x = u.rem_euclid(w) as usize;
        &self.cache[start + x * h..start + (x + 1) * h]
    }

    fn composite(&mut self, number: usize) -> Option<usize> {
        let texture = self.textures[number];
        let (w, h) = (i32::from(texture.width), i32::from(texture.height));
        let size = (i64::from(w) * i64::from(h)) as usize;
        if size > self.cache.len() {
            return None;
        }
        if self.cache_used + size > self.cache.len() {
            for texture in self.textures[..self.texture_count].iter_mut() {
                texture.cache = 0;
            }
            self.cache_used = 0;
        }
        let start = self.cache_used;
        self.cache_used += size;
        let texels = &mut self.cache[start..start + size];
        texels.fill(0);
        let lump = self.wad.lump(usize::from(texture.lump));
        for patch_index in 0..usize::from(texture.patches) {
            let at = texture.offset as usize + 22 + patch_index * 10;
            let (ox, oy) = (i32::from(i16le(lump, at)), i32::from(i16le(lump, at + 2)));
            let Some(&patch_lump) = self.pnames.get(usize::from(u16le(lump, at + 4))) else {
                continue;
            };
            if patch_lump == NONE {
                continue;
            }
            let Some(patch) = Patch::new(self.wad.lump(usize::from(patch_lump))) else {
                continue;
            };
            for column in 0..patch.width() {
                let x = ox + column;
                if !(0..w).contains(&x) {
                    continue;
                }
                for (top, pixels) in patch.column(column) {
                    for (row, &pixel) in pixels.iter().enumerate() {
                        let y = oy + top + row as i32;
                        if (0..h).contains(&y) {
                            texels[(x * h + y) as usize] = 0x100 | u16::from(pixel);
                        }
                    }
                }
            }
        }
        self.textures[number].cache = start as u32 + 1;
        Some(start)
    }

    /// The picture for `sprite` at `frame` seen from `rotation` (0-7), and
    /// whether to draw it mirrored.
    pub fn sprite(&self, sprite: usize, frame: usize, rotation: usize) -> Option<(Patch, bool)> {
        if sprite >= SPRITE_NAMES.len() || frame >= FRAMES {
            return None;
        }
        let value = self.frames[(sprite * FRAMES + frame) * 8 + (rotation & 7)];
        if value == 0 {
            return None;
        }
        let patch = Patch::new(self.wad.lump(usize::from(value & 0x7fff) - 1))?;
        Some((patch, value & 0x8000 != 0))
    }

    /// A named picture lump such as STBAR or TITLEPIC.
    pub fn picture(&self, name: &[u8]) -> Option<Patch> {
        Patch::new(self.wad.lump(self.wad.find(name)?))
    }

    /// The status bar font glyph for an ASCII byte.
    pub fn glyph(&self, byte: u8) -> Option<Patch> {
        let code = byte.to_ascii_uppercase();
        let index = *self.font.get(usize::from(code.checked_sub(33)?))?;
        if index == NONE {
            return None;
        }
        Patch::new(self.wad.lump(usize::from(index)))
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::wad::build;
    use super::*;

    /// A 2 x 3 patch: column 0 is a post of rows 0-2, column 1 one pixel at row 1.
    pub fn patch() -> Vec<u8> {
        let mut data = vec![2, 0, 3, 0, 0, 0, 0, 0];
        data.extend_from_slice(&16u32.to_le_bytes());
        data.extend_from_slice(&24u32.to_le_bytes());
        data.extend_from_slice(&[0, 3, 0, 10, 11, 12, 0, 0xff]);
        data.extend_from_slice(&[1, 1, 0, 20, 0, 0xff]);
        data
    }

    pub fn wad() -> Wad {
        let patch = Vec::leak(patch());
        let mut pnames = 1u32.to_le_bytes().to_vec();
        pnames.extend_from_slice(b"WALL\0\0\0\0");
        let mut texture1 = 1u32.to_le_bytes().to_vec();
        texture1.extend_from_slice(&8u32.to_le_bytes());
        texture1.extend_from_slice(b"BRICK\0\0\0");
        texture1.extend_from_slice(&[0, 0, 0, 0, 4, 0, 3, 0, 0, 0, 0, 0, 2, 0]);
        texture1.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        texture1.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let flat = Vec::leak(vec![7u8; 4096]);
        Wad::parse(build(&[
            (b"PLAYPAL", Vec::leak(vec![0u8; 768 * 14])),
            (b"COLORMAP", Vec::leak((0..34 * 256).map(|i| (i % 256) as u8).collect())),
            (b"PNAMES", Vec::leak(pnames)),
            (b"TEXTURE1", Vec::leak(texture1)),
            (b"P_START", b""),
            (b"WALL", patch),
            (b"P_END", b""),
            (b"F_START", b""),
            (b"FLOOR0_1", flat),
            (b"F_END", b""),
            (b"S_START", b""),
            (b"POSSA0", patch),
            (b"POSSB2B8", patch),
            (b"S_END", b""),
            (b"STCFN065", patch),
        ]))
        .unwrap()
    }

    #[test]
    fn textures_composite_from_patches() {
        let mut arena = Arena::leak(64 * 1024 * 1024);
        let mut gfx = Gfx::load(wad(), &mut arena).unwrap();
        let brick = gfx.texture(b"brick");
        assert_eq!(brick, 0);
        assert_eq!(gfx.texture(b"-"), NONE);
        assert_eq!(gfx.texture(b"OTHER"), NONE);
        assert_eq!(gfx.column(brick, 0), &[0x10a, 0x10b, 0x10c]);
        assert_eq!(gfx.column(brick, 1), &[0, 0x114, 0]);
        // The second patch starts at x = 2; columns wrap.
        assert_eq!(gfx.column(brick, 2), &[0x10a, 0x10b, 0x10c]);
        assert_eq!(gfx.column(brick, -1), &[0, 0x114, 0]);
        assert_eq!(gfx.flat(b"F_SKY1"), SKY);
        let floor = gfx.flat(b"FLOOR0_1");
        assert_eq!(gfx.flat_pixels(floor).unwrap()[0], 7);
        let (_, flipped) = gfx.sprite(1, 0, 3).unwrap();
        assert!(!flipped);
        assert!(gfx.sprite(1, 1, 1).is_some_and(|(_, flip)| !flip));
        assert!(gfx.sprite(1, 1, 7).is_some_and(|(_, flip)| flip));
        assert!(gfx.sprite(1, 1, 0).is_none());
        assert!(gfx.glyph(b'a').is_some());
        assert!(gfx.glyph(b'B').is_none());
        let posts: Vec<_> = Patch::new(Vec::leak(patch())).unwrap().column(1).collect();
        assert_eq!(posts, vec![(1, &[20u8][..])]);
    }
}
