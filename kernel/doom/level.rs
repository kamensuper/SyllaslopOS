//! A map: vertices, lines, sides, sectors and the BSP tree, decoded from
//! the WAD into fixed tables, plus the geometric queries the renderer and
//! the game share.

use super::fixed::{Angle, Fixed, FRAC};
use super::gfx::{Gfx, NONE};
use super::wad::{i16le, name8, u16le, Wad};
use crate::arena::{Arena, Zeroable};

pub const MAX_VERTICES: usize = 16384;
pub const MAX_LINES: usize = 16384;
pub const MAX_SIDES: usize = 32768;
pub const MAX_SECTORS: usize = 4096;
pub const MAX_SEGS: usize = 32768;
pub const MAX_SUBSECTORS: usize = 16384;
pub const MAX_NODES: usize = 16384;

pub const BLOCKING: u16 = 0x0001;
pub const BLOCK_MONSTERS: u16 = 0x0002;
pub const UPPER_UNPEGGED: u16 = 0x0008;
pub const LOWER_UNPEGGED: u16 = 0x0010;
pub const SECRET: u16 = 0x0020;
pub const NEVER_MAP: u16 = 0x0080;

pub const TOP: usize = 0;
pub const BOTTOM: usize = 1;
pub const LEFT: usize = 2;
pub const RIGHT: usize = 3;

#[derive(Clone, Copy, Debug, Default)]
pub struct Vertex {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub v1: u16,
    pub v2: u16,
    pub flags: u16,
    pub special: u16,
    pub tag: u16,
    pub side: [u16; 2],
    pub sector: [u16; 2],
    pub dx: i32,
    pub dy: i32,
    /// Map units: top, bottom, left, right.
    pub bbox: [i32; 4],
    /// Drawn at least once, for the automap.
    pub seen: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Side {
    pub xoff: i32,
    pub yoff: i32,
    pub top: u16,
    pub bottom: u16,
    pub mid: u16,
    pub sector: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Sector {
    pub floor: Fixed,
    pub ceil: Fixed,
    pub floorpic: u16,
    pub ceilpic: u16,
    pub light: i32,
    pub base_light: i32,
    pub special: u16,
    pub tag: u16,
    /// The mover working on this sector, plus one.
    pub mover: u16,
    pub lines: u32,
    pub line_count: u16,
    pub timer: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub v1: u16,
    pub v2: u16,
    pub angle: Angle,
    pub line: u16,
    pub side: u8,
    pub offset: i32,
    /// Length in fixed point.
    pub length: i32,
    pub front: u16,
    pub back: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Subsector {
    pub count: u16,
    pub first: u16,
    pub sector: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub x: i32,
    pub y: i32,
    pub dx: i32,
    pub dy: i32,
    pub bbox: [[i32; 4]; 2],
    pub child: [u16; 2],
}

unsafe impl Zeroable for Vertex {}
unsafe impl Zeroable for Line {}
unsafe impl Zeroable for Side {}
unsafe impl Zeroable for Sector {}
unsafe impl Zeroable for Seg {}
unsafe impl Zeroable for Subsector {}
unsafe impl Zeroable for Node {}

pub struct Level {
    pub name: [u8; 8],
    vertices: &'static mut [Vertex],
    lines: &'static mut [Line],
    sides: &'static mut [Side],
    sectors: &'static mut [Sector],
    segs: &'static mut [Seg],
    subsectors: &'static mut [Subsector],
    nodes: &'static mut [Node],
    sector_lines: &'static mut [u16],
    counts: [usize; 7],
    pub things: &'static [u8],
    reject: &'static [u8],
    blockmap: &'static [u8],
    block_origin: (i32, i32),
    block_size: (i32, i32),
}

const VERTICES: usize = 0;
const LINES: usize = 1;
const SIDES: usize = 2;
const SECTORS: usize = 3;
const SEGS: usize = 4;
const SUBSECTORS: usize = 5;
const NODES: usize = 6;

fn index(raw: u16, count: usize) -> u16 {
    if usize::from(raw) < count {
        raw
    } else {
        NONE
    }
}

impl Level {
    pub fn new(arena: &mut Arena) -> Result<Self, &'static str> {
        let memory = "not enough memory for the level";
        Ok(Self {
            name: [0; 8],
            vertices: arena.slice(MAX_VERTICES).ok_or(memory)?,
            lines: arena.slice(MAX_LINES).ok_or(memory)?,
            sides: arena.slice(MAX_SIDES).ok_or(memory)?,
            sectors: arena.slice(MAX_SECTORS).ok_or(memory)?,
            segs: arena.slice(MAX_SEGS).ok_or(memory)?,
            subsectors: arena.slice(MAX_SUBSECTORS).ok_or(memory)?,
            nodes: arena.slice(MAX_NODES).ok_or(memory)?,
            sector_lines: arena.slice(MAX_LINES * 2).ok_or(memory)?,
            counts: [0; 7],
            things: &[],
            reject: &[],
            blockmap: &[],
            block_origin: (0, 0),
            block_size: (0, 0),
        })
    }

    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices[..self.counts[VERTICES]]
    }
    pub fn lines(&self) -> &[Line] {
        &self.lines[..self.counts[LINES]]
    }
    pub fn lines_mut(&mut self) -> &mut [Line] {
        &mut self.lines[..self.counts[LINES]]
    }
    pub fn sides(&self) -> &[Side] {
        &self.sides[..self.counts[SIDES]]
    }
    pub fn sides_mut(&mut self) -> &mut [Side] {
        &mut self.sides[..self.counts[SIDES]]
    }
    pub fn sectors(&self) -> &[Sector] {
        &self.sectors[..self.counts[SECTORS]]
    }
    pub fn sectors_mut(&mut self) -> &mut [Sector] {
        &mut self.sectors[..self.counts[SECTORS]]
    }
    pub fn segs(&self) -> &[Seg] {
        &self.segs[..self.counts[SEGS]]
    }
    pub fn subsectors(&self) -> &[Subsector] {
        &self.subsectors[..self.counts[SUBSECTORS]]
    }
    pub fn nodes(&self) -> &[Node] {
        &self.nodes[..self.counts[NODES]]
    }

    /// The lines bordering sector `sector`.
    pub fn sector_lines(&self, sector: usize) -> &[u16] {
        match self.sectors().get(sector) {
            Some(s) => {
                let start = s.lines as usize;
                &self.sector_lines[start..start + usize::from(s.line_count)]
            }
            None => &[],
        }
    }

    pub fn vertex(&self, index: u16) -> Vertex {
        self.vertices().get(usize::from(index)).copied().unwrap_or_default()
    }

    pub fn load(&mut self, wad: &Wad, gfx: &Gfx, map: &[u8]) -> Result<(), &'static str> {
        let marker = wad.find(map).ok_or("the WAD has no such map")?;
        let part = |offset: usize, name: &[u8]| {
            if wad.name(marker + offset) == name8(name) {
                Ok(wad.lump(marker + offset))
            } else {
                Err("the map's lumps are missing or out of order")
            }
        };
        let things = part(1, b"THINGS")?;
        let linedefs = part(2, b"LINEDEFS")?;
        let sidedefs = part(3, b"SIDEDEFS")?;
        let vertexes = part(4, b"VERTEXES")?;
        let segs = part(5, b"SEGS")?;
        let ssectors = part(6, b"SSECTORS")?;
        let nodes = part(7, b"NODES")?;
        let sectors = part(8, b"SECTORS")?;
        let reject = part(9, b"REJECT")?;
        let blockmap = part(10, b"BLOCKMAP")?;

        let counts = [
            vertexes.len() / 4,
            linedefs.len() / 14,
            sidedefs.len() / 30,
            sectors.len() / 26,
            segs.len() / 12,
            ssectors.len() / 4,
            nodes.len() / 28,
        ];
        let limits = [MAX_VERTICES, MAX_LINES, MAX_SIDES, MAX_SECTORS, MAX_SEGS, MAX_SUBSECTORS, MAX_NODES];
        if counts.iter().zip(limits).any(|(&count, limit)| count > limit) {
            return Err("the map is larger than this engine's tables");
        }
        if counts[SECTORS] == 0 || counts[SUBSECTORS] == 0 || counts[SEGS] == 0 {
            return Err("the map has no geometry");
        }
        self.counts = counts;
        self.name = name8(map);

        for (i, v) in self.vertices[..counts[VERTICES]].iter_mut().enumerate() {
            *v = Vertex {
                x: i32::from(i16le(vertexes, i * 4)),
                y: i32::from(i16le(vertexes, i * 4 + 2)),
            };
        }
        for (i, s) in self.sectors[..counts[SECTORS]].iter_mut().enumerate() {
            let at = i * 26;
            let light = i32::from(i16le(sectors, at + 20)).clamp(0, 255);
            *s = Sector {
                floor: i32::from(i16le(sectors, at)) << FRAC,
                ceil: i32::from(i16le(sectors, at + 2)) << FRAC,
                floorpic: gfx.flat(&sectors[at + 4..at + 12]),
                ceilpic: gfx.flat(&sectors[at + 12..at + 20]),
                light,
                base_light: light,
                special: u16le(sectors, at + 22),
                tag: u16le(sectors, at + 24),
                mover: 0,
                lines: 0,
                line_count: 0,
                timer: 0,
            };
        }
        for (i, s) in self.sides[..counts[SIDES]].iter_mut().enumerate() {
            let at = i * 30;
            let sector = index(u16le(sidedefs, at + 28), counts[SECTORS]);
            *s = Side {
                xoff: i32::from(i16le(sidedefs, at)),
                yoff: i32::from(i16le(sidedefs, at + 2)),
                top: gfx.texture(&sidedefs[at + 4..at + 12]),
                bottom: gfx.texture(&sidedefs[at + 12..at + 20]),
                mid: gfx.texture(&sidedefs[at + 20..at + 28]),
                sector: if sector == NONE { 0 } else { sector },
            };
        }
        for i in 0..counts[LINES] {
            let at = i * 14;
            let v1 = index(u16le(linedefs, at), counts[VERTICES]);
            let v2 = index(u16le(linedefs, at + 2), counts[VERTICES]);
            let (v1, v2) = if v1 == NONE || v2 == NONE { (0, 0) } else { (v1, v2) };
            let side = [
                index(u16le(linedefs, at + 10), counts[SIDES]),
                index(u16le(linedefs, at + 12), counts[SIDES]),
            ];
            let sector = side.map(|s| if s == NONE { NONE } else { self.sides[usize::from(s)].sector });
            let (a, b) = (self.vertices[usize::from(v1)], self.vertices[usize::from(v2)]);
            self.lines[i] = Line {
                v1,
                v2,
                flags: u16le(linedefs, at + 4),
                special: u16le(linedefs, at + 6),
                tag: u16le(linedefs, at + 8),
                side,
                sector,
                dx: b.x - a.x,
                dy: b.y - a.y,
                bbox: [a.y.max(b.y), a.y.min(b.y), a.x.min(b.x), a.x.max(b.x)],
                seen: false,
            };
        }
        for i in 0..counts[SEGS] {
            let at = i * 12;
            let line_index = index(u16le(segs, at + 6), counts[LINES]);
            let line = if line_index == NONE { 0 } else { line_index };
            let l = self.lines[usize::from(line)];
            let side = (u16le(segs, at + 8) & 1) as u8;
            let front = l.sector[usize::from(side)];
            let back = l.sector[usize::from(side ^ 1)];
            let v1 = index(u16le(segs, at), counts[VERTICES]);
            let v2 = index(u16le(segs, at + 2), counts[VERTICES]);
            let (v1, v2) = if v1 == NONE || v2 == NONE { (l.v1, l.v2) } else { (v1, v2) };
            let (a, b) = (self.vertices[usize::from(v1)], self.vertices[usize::from(v2)]);
            let (dx, dy) = (i64::from(b.x - a.x), i64::from(b.y - a.y));
            self.segs[i] = Seg {
                v1,
                v2,
                angle: u32::from(u16le(segs, at + 4)) << 16,
                line,
                side,
                offset: i32::from(i16le(segs, at + 10)),
                length: (super::fixed::isqrt(((dx * dx + dy * dy) as u64) << 16) << 8) as i32,
                front: if front == NONE { 0 } else { front },
                back: if l.side[usize::from(side ^ 1)] == NONE { NONE } else { back },
            };
        }
        for i in 0..counts[SUBSECTORS] {
            let count = u16le(ssectors, i * 4);
            let first = u16le(ssectors, i * 4 + 2);
            let valid = usize::from(first) + usize::from(count) <= counts[SEGS] && count > 0;
            let (count, first) = if valid { (count, first) } else { (0, 0) };
            self.subsectors[i] = Subsector {
                count,
                first,
                sector: self.segs[usize::from(first)].front,
            };
        }
        for i in 0..counts[NODES] {
            let at = i * 28;
            let read = |o: usize| i32::from(i16le(nodes, at + o));
            let child = |o: usize| {
                let raw = u16le(nodes, at + o);
                let valid = if raw & 0x8000 != 0 {
                    usize::from(raw & 0x7fff) < counts[SUBSECTORS]
                } else {
                    usize::from(raw) < i
                };
                if valid {
                    raw
                } else {
                    0x8000
                }
            };
            self.nodes[i] = Node {
                x: read(0),
                y: read(2),
                dx: read(4),
                dy: read(6),
                bbox: [
                    [read(8), read(10), read(12), read(14)],
                    [read(16), read(18), read(20), read(22)],
                ],
                child: [child(24), child(26)],
            };
        }
        self.index_sector_lines();
        self.things = things;
        self.reject = reject;
        self.blockmap = blockmap;
        let (columns, rows) = (i32::from(u16le(blockmap, 4)), i32::from(u16le(blockmap, 6)));
        if blockmap.len() >= 8 + (columns as usize) * (rows as usize) * 2 {
            self.block_origin = (i32::from(i16le(blockmap, 0)), i32::from(i16le(blockmap, 2)));
            self.block_size = (columns, rows);
        } else {
            self.block_size = (0, 0);
        }
        Ok(())
    }

    fn index_sector_lines(&mut self) {
        let (lines, sectors) = (self.counts[LINES], self.counts[SECTORS]);
        for sector in self.sectors[..sectors].iter_mut() {
            sector.line_count = 0;
        }
        for line in self.lines[..lines].iter() {
            for (n, &s) in line.sector.iter().enumerate() {
                if s != NONE && (n == 0 || s != line.sector[0]) {
                    self.sectors[usize::from(s)].line_count += 1;
                }
            }
        }
        let mut next = 0u32;
        for sector in self.sectors[..sectors].iter_mut() {
            sector.lines = next;
            next += u32::from(sector.line_count);
            sector.line_count = 0;
        }
        for (i, line) in self.lines[..lines].iter().enumerate() {
            for (n, &s) in line.sector.iter().enumerate() {
                if s != NONE && (n == 0 || s != line.sector[0]) {
                    let sector = &mut self.sectors[usize::from(s)];
                    self.sector_lines[sector.lines as usize + usize::from(sector.line_count)] = i as u16;
                    sector.line_count += 1;
                }
            }
        }
    }

    /// Which side of a partition (x, y, dx, dy in map units) a point lies
    /// on: 0 in front (to the right), 1 behind.
    pub fn side_of(px: i32, py: i32, pdx: i32, pdy: i32, x: Fixed, y: Fixed) -> usize {
        let dx = i64::from(x) - (i64::from(px) << FRAC);
        let dy = i64::from(y) - (i64::from(py) << FRAC);
        let left = i64::from(pdy) * dx;
        let right = dy * i64::from(pdx);
        usize::from(right >= left)
    }

    pub fn line_side(&self, line: &Line, x: Fixed, y: Fixed) -> usize {
        let v = self.vertex(line.v1);
        Self::side_of(v.x, v.y, line.dx, line.dy, x, y)
    }

    pub fn subsector_at(&self, x: Fixed, y: Fixed) -> usize {
        let nodes = self.nodes();
        if nodes.is_empty() {
            return 0;
        }
        let mut n = (nodes.len() - 1) as u16;
        for _ in 0..nodes.len() + 1 {
            if n & 0x8000 != 0 {
                return usize::from(n & 0x7fff);
            }
            let node = &nodes[usize::from(n)];
            n = node.child[Self::side_of(node.x, node.y, node.dx, node.dy, x, y)];
        }
        0
    }

    pub fn sector_at(&self, x: Fixed, y: Fixed) -> usize {
        usize::from(self.subsectors()[self.subsector_at(x, y)].sector)
    }

    /// 0 or 1 when the box (fixed: top, bottom, left, right) lies wholly on
    /// that side of the line, -1 when the line crosses it.
    pub fn box_side(&self, line: &Line, bbox: [Fixed; 4]) -> i32 {
        let v = self.vertex(line.v1);
        let (vx, vy) = (v.x << FRAC, v.y << FRAC);
        let side = |x: Fixed, y: Fixed| self.line_side(line, x, y) as i32;
        let (mut p1, mut p2);
        if line.dx == 0 {
            p1 = i32::from(bbox[RIGHT] < vx);
            p2 = i32::from(bbox[LEFT] < vx);
            if line.dy < 0 {
                p1 ^= 1;
                p2 ^= 1;
            }
        } else if line.dy == 0 {
            p1 = i32::from(bbox[TOP] > vy);
            p2 = i32::from(bbox[BOTTOM] > vy);
            if line.dx < 0 {
                p1 ^= 1;
                p2 ^= 1;
            }
        } else if (line.dx ^ line.dy) > 0 {
            p1 = side(bbox[LEFT], bbox[TOP]);
            p2 = side(bbox[RIGHT], bbox[BOTTOM]);
        } else {
            p1 = side(bbox[RIGHT], bbox[TOP]);
            p2 = side(bbox[LEFT], bbox[BOTTOM]);
        }
        if p1 == p2 {
            p1
        } else {
            -1
        }
    }

    /// The vertical opening through a two-sided line: top, bottom and the
    /// lower of the two floors. A one-sided line has no opening.
    pub fn opening(&self, line: &Line) -> Option<(Fixed, Fixed, Fixed)> {
        if line.sector[1] == NONE {
            return None;
        }
        let front = self.sectors()[usize::from(line.sector[0])];
        let back = self.sectors()[usize::from(line.sector[1])];
        Some((
            front.ceil.min(back.ceil),
            front.floor.max(back.floor),
            front.floor.min(back.floor),
        ))
    }

    pub fn block_of(&self, x: Fixed, y: Fixed) -> (i32, i32) {
        (((x >> FRAC) - self.block_origin.0) >> 7, ((y >> FRAC) - self.block_origin.1) >> 7)
    }

    /// Call `visit` with each line in blockmap cell (bx, by) until it
    /// returns false. Returns false if a visit did.
    pub fn block_lines(&self, bx: i32, by: i32, mut visit: impl FnMut(usize) -> bool) -> bool {
        let (columns, rows) = self.block_size;
        if columns == 0 {
            // No usable blockmap: every line is in every cell.
            return (0..self.counts[LINES]).all(&mut visit);
        }
        if bx < 0 || by < 0 || bx >= columns || by >= rows {
            return true;
        }
        let mut at = usize::from(u16le(self.blockmap, 8 + 2 * (by * columns + bx) as usize)) * 2;
        while at + 2 <= self.blockmap.len() {
            let value = u16le(self.blockmap, at);
            if value == 0xffff {
                break;
            }
            if usize::from(value) < self.counts[LINES] && !visit(usize::from(value)) {
                return false;
            }
            at += 2;
        }
        true
    }

    /// Whether sector `a` can possibly see sector `b`, from REJECT.
    pub fn may_see(&self, a: usize, b: usize) -> bool {
        let bit = a * self.counts[SECTORS] + b;
        match self.reject.get(bit / 8) {
            Some(byte) => byte & (1 << (bit % 8)) == 0,
            None => true,
        }
    }
}
