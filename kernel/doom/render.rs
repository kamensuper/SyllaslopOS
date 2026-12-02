//! The 3D view. A front-to-back walk of the BSP tree draws each visible
//! wall column with perspective-correct texturing, and the floor and
//! ceiling above and below it pixel by pixel; columns close as walls fill
//! them. Masked middle textures and sprites are then tested against a
//! depth buffer, so they hide behind nearer walls and floors.

use super::fixed::{point_to_angle, Angle, Fixed, ANG45, UNIT};
use super::gfx::{Gfx, NONE, SKY};
use super::level::{Level, BOTTOM, LEFT, LOWER_UNPEGGED, RIGHT, TOP, UPPER_UNPEGGED};
use crate::arena::{Arena, Zeroable};

pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 200;
const CENTER_X: i64 = 160;
const PROJECTION: i64 = 160;
const NEAR: i64 = 4 << 16;
const FAR: u16 = u16::MAX;
const SKY_DEPTH: u16 = u16::MAX - 1;

#[derive(Clone, Copy)]
pub struct View {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub angle: Angle,
    /// Rows of the 3D view: 168 above the status bar, or 200.
    pub height: usize,
    /// Added to every light level, for muzzle flashes.
    pub extralight: i32,
    /// A light map to use everywhere (invulnerability), if any.
    pub fixed_map: Option<usize>,
}

#[derive(Clone, Copy)]
pub struct Sprite {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
    pub angle: Angle,
    pub sprite: u16,
    pub frame: u8,
    pub bright: bool,
    pub fuzzy: bool,
    pub light: i32,
}

unsafe impl Zeroable for Sprite {}

struct Columns {
    ceiling: [i16; WIDTH],
    floor: [i16; WIDTH],
    solid: [bool; WIDTH],
    ray_x: [i32; WIDTH],
    ray_y: [i32; WIDTH],
    sky_angle: [u32; WIDTH],
}

unsafe impl Zeroable for Columns {}

pub struct Renderer {
    pub pixels: &'static mut [u8],
    depth: &'static mut [u16],
    columns: &'static mut Columns,
    remaining: usize,
    vx: i64,
    vy: i64,
    vz: i64,
    cos: i64,
    sin: i64,
    cyf: i64,
    height: usize,
    angle: Angle,
    extralight: i32,
    fixed_map: Option<usize>,
}

/// The first row whose centre lies at or below the fixed-point height y.
fn edge(y: i64) -> i64 {
    (y + 32767) >> 16
}

fn wall_light(lightnum: i32, scale: i64) -> usize {
    let start = (15 - lightnum.clamp(0, 15)) * 4;
    let j = (scale >> 12).clamp(0, 47) as i32;
    (start - j / 2).clamp(0, 31) as usize
}

fn plane_light(lightnum: i32, z: i64) -> usize {
    let start = (15 - lightnum.clamp(0, 15)) * 4;
    let j = (z >> 20).clamp(0, 127) as i32;
    (start - 80 / (j + 1)).clamp(0, 31) as usize
}

impl Renderer {
    pub fn new(arena: &mut Arena) -> Option<Self> {
        let columns = arena.take::<Columns>()?;
        for (x, angle) in columns.sky_angle.iter_mut().enumerate() {
            let off = ((2 * x as i64 + 1 - WIDTH as i64) << 16) / (2 * PROJECTION);
            *angle = point_to_angle(i64::from(UNIT), -off);
        }
        Some(Self {
            pixels: arena.slice(WIDTH * HEIGHT)?,
            depth: arena.slice(WIDTH * HEIGHT)?,
            columns,
            remaining: 0,
            vx: 0,
            vy: 0,
            vz: 0,
            cos: 0,
            sin: 0,
            cyf: 0,
            height: HEIGHT,
            angle: 0,
            extralight: 0,
            fixed_map: None,
        })
    }

    pub fn render(&mut self, level: &mut Level, gfx: &mut Gfx, view: &View, sprites: &[Sprite]) {
        self.vx = i64::from(view.x);
        self.vy = i64::from(view.y);
        self.vz = i64::from(view.z);
        self.cos = i64::from(super::fixed::cosine(view.angle));
        self.sin = i64::from(super::fixed::sine(view.angle));
        self.height = view.height.clamp(1, HEIGHT);
        self.cyf = (self.height as i64) << 15;
        self.angle = view.angle;
        self.extralight = view.extralight;
        self.fixed_map = view.fixed_map;
        let area = WIDTH * self.height;
        self.pixels[..area].fill(0);
        self.depth[..area].fill(FAR);
        for x in 0..WIDTH {
            let off = ((2 * x as i64 + 1 - WIDTH as i64) << 16) / (2 * PROJECTION);
            self.columns.ceiling[x] = -1;
            self.columns.floor[x] = self.height as i16;
            self.columns.solid[x] = false;
            self.columns.ray_x[x] = (self.cos + ((self.sin * off) >> 16)) as i32;
            self.columns.ray_y[x] = (self.sin - ((self.cos * off) >> 16)) as i32;
        }
        self.remaining = WIDTH;
        self.walk(level, gfx);
        for sprite in sprites {
            self.sprite(gfx, sprite);
        }
    }

    fn walk(&mut self, level: &mut Level, gfx: &mut Gfx) {
        let count = level.nodes().len();
        if count == 0 {
            self.subsector(level, gfx, 0);
            return;
        }
        let mut stack = [(0u16, NONE, 0u8); 128];
        stack[0] = ((count - 1) as u16, NONE, 0);
        let mut top = 1;
        while top > 0 && self.remaining > 0 {
            top -= 1;
            let (n, parent, side) = stack[top];
            if parent != NONE {
                let bbox = level.nodes()[usize::from(parent)].bbox[usize::from(side)];
                if !self.box_visible(&bbox) {
                    continue;
                }
            }
            if n & 0x8000 != 0 {
                self.subsector(level, gfx, usize::from(n & 0x7fff));
                continue;
            }
            let node = level.nodes()[usize::from(n)];
            let near = Level::side_of(node.x, node.y, node.dx, node.dy, self.vx as Fixed, self.vy as Fixed);
            if top + 2 > stack.len() {
                continue;
            }
            stack[top] = (node.child[near ^ 1], n, (near ^ 1) as u8);
            stack[top + 1] = (node.child[near], NONE, 0);
            top += 2;
        }
    }

    fn box_visible(&self, bbox: &[i32; 4]) -> bool {
        let (l, r) = (i64::from(bbox[LEFT]) << 16, i64::from(bbox[RIGHT]) << 16);
        let (b, t) = (i64::from(bbox[BOTTOM]) << 16, i64::from(bbox[TOP]) << 16);
        if (l..=r).contains(&self.vx) && (b..=t).contains(&self.vy) {
            return true;
        }
        let mut corners = [(0i64, 0i64); 4];
        for (slot, (cx, cy)) in corners.iter_mut().zip([(l, t), (r, t), (l, b), (r, b)]) {
            let (dx, dy) = (cx - self.vx, cy - self.vy);
            *slot = ((dx * self.cos + dy * self.sin) >> 16, (dx * self.sin - dy * self.cos) >> 16);
        }
        // Entirely beyond the left or right edge of the 90 degree view.
        if corners.iter().all(|&(z, x)| x > z) || corners.iter().all(|&(z, x)| -x > z) {
            return false;
        }
        if corners.iter().all(|&(z, _)| z < NEAR) {
            return false;
        }
        if corners.iter().any(|&(z, _)| z < NEAR) {
            return self.columns.solid.iter().any(|&s| !s);
        }
        let mut low = i64::MAX;
        let mut high = i64::MIN;
        for &(z, x) in &corners {
            let sx = (CENTER_X << 16) + ((x * PROJECTION) << 16) / z;
            low = low.min(sx);
            high = high.max(sx);
        }
        let first = (low >> 16).clamp(0, WIDTH as i64 - 1) as usize;
        let last = (high >> 16).clamp(0, WIDTH as i64 - 1) as usize;
        self.columns.solid[first..=last].iter().any(|&s| !s)
    }

    fn subsector(&mut self, level: &mut Level, gfx: &mut Gfx, index: usize) {
        let Some(&subsector) = level.subsectors().get(index) else {
            return;
        };
        let first = usize::from(subsector.first);
        for seg in first..first + usize::from(subsector.count) {
            self.seg(level, gfx, seg);
            if self.remaining == 0 {
                return;
            }
        }
    }

    fn close(&mut self, x: usize) {
        if !self.columns.solid[x] {
            self.columns.solid[x] = true;
            self.remaining -= 1;
        }
    }

    fn clip_row(&self, value: i64) -> i16 {
        value.clamp(-1, self.height as i64) as i16
    }

    #[allow(clippy::too_many_lines)]
    fn seg(&mut self, level: &mut Level, gfx: &mut Gfx, index: usize) {
        let seg = level.segs()[index];
        let line = level.lines()[usize::from(seg.line)];
        let side_index = line.side[usize::from(seg.side)];
        let Some(&side) = level.sides().get(usize::from(side_index)) else {
            return;
        };
        let a = level.vertex(seg.v1);
        let b = level.vertex(seg.v2);
        let (ax, ay) = ((i64::from(a.x) << 16) - self.vx, (i64::from(a.y) << 16) - self.vy);
        let (bx, by) = ((i64::from(b.x) << 16) - self.vx, (i64::from(b.y) << 16) - self.vy);
        let mut z1 = (ax * self.cos + ay * self.sin) >> 16;
        let mut x1 = (ax * self.sin - ay * self.cos) >> 16;
        let mut z2 = (bx * self.cos + by * self.sin) >> 16;
        let mut x2 = (bx * self.sin - by * self.cos) >> 16;
        if z1 < NEAR && z2 < NEAR {
            return;
        }
        let mut u1 = i64::from(seg.offset + side.xoff) << 16;
        let mut u2 = u1 + i64::from(seg.length);
        if z1 < NEAR {
            let t = ((NEAR - z1) << 16) / (z2 - z1);
            x1 += ((x2 - x1) * t) >> 16;
            u1 += ((u2 - u1) * t) >> 16;
            z1 = NEAR;
        } else if z2 < NEAR {
            let t = ((NEAR - z2) << 16) / (z1 - z2);
            x2 += ((x1 - x2) * t) >> 16;
            u2 += ((u1 - u2) * t) >> 16;
            z2 = NEAR;
        }
        let sx1 = (CENTER_X << 16) + ((x1 * PROJECTION) << 16) / z1;
        let sx2 = (CENTER_X << 16) + ((x2 * PROJECTION) << 16) / z2;
        if sx2 <= sx1 {
            return;
        }
        let first = edge(sx1).max(0);
        let last = (edge(sx2) - 1).min(WIDTH as i64 - 1);
        if first > last {
            return;
        }
        let (first, last) = (first as usize, last as usize);
        if self.columns.solid[first..=last].iter().all(|&s| s) {
            return;
        }
        level.lines_mut()[usize::from(seg.line)].seen = true;

        let iz1 = (1i64 << 44) / z1;
        let iz2 = (1i64 << 44) / z2;
        let uz1 = (u1 * iz1) >> 20;
        let uz2 = (u2 * iz2) >> 20;
        let span = sx2 - sx1;

        let front = level.sectors()[usize::from(seg.front)];
        let back = if seg.back == NONE {
            None
        } else {
            level.sectors().get(usize::from(seg.back)).copied()
        };
        let vz = self.vz;
        let sky = front.ceilpic == SKY;
        let mut world_top = i64::from(front.ceil) - vz;
        let world_bottom = i64::from(front.floor) - vz;
        let mark_ceiling = world_top > 0 || sky;
        let mark_floor = world_bottom < 0;
        let mut lightnum = (front.light >> 4) + self.extralight;
        if a.y == b.y {
            lightnum -= 1;
        } else if a.x == b.x {
            lightnum += 1;
        }
        let unpeg_top = line.flags & UPPER_UNPEGGED != 0;
        let unpeg_bottom = line.flags & LOWER_UNPEGGED != 0;
        let yoff = i64::from(side.yoff) << 16;
        let texture_height = |gfx: &Gfx, texture: u16| i64::from(gfx.texture_height(texture)) << 16;

        // Per-texture vertical anchors (heights of texture row 0 relative to the eye).
        let mut world_high = 0;
        let mut world_low = 0;
        let mut upper = false;
        let mut lower = false;
        let mut mid_anchor = 0;
        let mut top_anchor = 0;
        let mut bottom_anchor = 0;
        match back {
            None => {
                mid_anchor = if unpeg_bottom {
                    world_bottom + texture_height(gfx, side.mid)
                } else {
                    world_top
                } + yoff;
            }
            Some(back) => {
                world_high = i64::from(back.ceil) - vz;
                world_low = i64::from(back.floor) - vz;
                if sky && back.ceilpic == SKY {
                    world_top = world_high;
                }
                upper = world_high < world_top;
                lower = world_low > world_bottom;
                top_anchor = if unpeg_top {
                    world_top
                } else {
                    world_high + texture_height(gfx, side.top)
                } + yoff;
                bottom_anchor = if unpeg_bottom { world_top } else { world_low } + yoff;
                if side.mid != NONE {
                    mid_anchor = if unpeg_bottom {
                        i64::from(front.floor.max(back.floor)) - vz + texture_height(gfx, side.mid)
                    } else {
                        i64::from(front.ceil.min(back.ceil)) - vz
                    } + yoff;
                }
            }
        }

        let cy = self.cyf;
        for x in first..=last {
            if self.columns.solid[x] {
                continue;
            }
            let center = ((x as i64) << 16) + 32768;
            let t = ((center - sx1) << 16) / span;
            let iz = iz1 + (((iz2 - iz1) * t) >> 16);
            if iz <= 0 {
                continue;
            }
            let uz = uz1 + (((uz2 - uz1) * t) >> 16);
            let u = ((uz << 20) / iz) >> 16;
            let z = (1i64 << 44) / iz;
            let scale = ((PROJECTION * iz) >> 12).max(1);
            let iscale = (1i64 << 32) / scale;
            let depth = (z >> 16).clamp(0, 65_533) as u16;
            let light = wall_light(lightnum, scale);
            let cc = i64::from(self.columns.ceiling[x]);
            let fc = i64::from(self.columns.floor[x]);
            let yl = edge(cy - ((world_top * scale) >> 16)).max(cc + 1);
            let yh = (edge(cy - ((world_bottom * scale) >> 16)) - 1).min(fc - 1);
            if mark_ceiling {
                let bottom = (yl - 1).min(fc - 1);
                if cc < bottom {
                    self.plane(gfx, x, cc + 1, bottom, front.ceil, front.ceilpic, front.light);
                }
            }
            if mark_floor {
                let top = (yh + 1).max(cc + 1);
                if top < fc {
                    self.plane(gfx, x, top, fc - 1, front.floor, front.floorpic, front.light);
                }
            }
            match back {
                None => {
                    self.wall(gfx, side.mid, u, x, yl, yh, mid_anchor, iscale, light, depth);
                    self.close(x);
                }
                Some(_) => {
                    if upper {
                        let mid = (edge(cy - ((world_high * scale) >> 16)) - 1).min(fc - 1);
                        if mid >= yl {
                            self.wall(gfx, side.top, u, x, yl, mid, top_anchor, iscale, light, depth);
                            self.columns.ceiling[x] = self.clip_row(mid);
                        } else {
                            self.columns.ceiling[x] = self.clip_row(yl - 1);
                        }
                    } else if mark_ceiling {
                        self.columns.ceiling[x] = self.clip_row(yl - 1);
                    }
                    if lower {
                        let mid = edge(cy - ((world_low * scale) >> 16)).max(cc + 1);
                        if mid <= yh {
                            self.wall(gfx, side.bottom, u, x, mid, yh, bottom_anchor, iscale, light, depth);
                            self.columns.floor[x] = self.clip_row(mid);
                        } else {
                            self.columns.floor[x] = self.clip_row(yh + 1);
                        }
                    } else if mark_floor {
                        self.columns.floor[x] = self.clip_row(yh + 1);
                    }
                    if side.mid != NONE {
                        self.masked(gfx, side.mid, u, x, mid_anchor, scale, iscale, light, depth);
                    }
                    if i64::from(self.columns.ceiling[x]) + 1 >= i64::from(self.columns.floor[x]) {
                        self.close(x);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn wall(
        &mut self,
        gfx: &mut Gfx,
        texture: u16,
        u: i64,
        x: usize,
        y0: i64,
        y1: i64,
        anchor: i64,
        iscale: i64,
        light: usize,
        depth: u16,
    ) {
        let (y0, y1) = (y0.max(0), y1.min(self.height as i64 - 1));
        if y0 > y1 || texture == NONE {
            return;
        }
        let map = gfx.colormap(self.fixed_map.unwrap_or(light));
        let column = gfx.column(texture, u as i32);
        let h = column.len() as i64;
        if h == 0 {
            return;
        }
        let mask = if h & (h - 1) == 0 { Some(h - 1) } else { None };
        let mut frac = anchor + ((((y0 << 16) + 32768 - self.cyf) * iscale) >> 16);
        for y in y0..=y1 {
            let i = y as usize * WIDTH + x;
            if self.depth[i] == FAR {
                let row = frac >> 16;
                let v = match mask {
                    Some(mask) => row & mask,
                    None => row.rem_euclid(h),
                };
                self.pixels[i] = map[usize::from(column[v as usize] as u8)];
                self.depth[i] = depth;
            }
            frac += iscale;
        }
    }

    /// A two-sided line's middle texture: drawn once, not tiled, with its
    /// transparent texels left open.
    #[allow(clippy::too_many_arguments)]
    fn masked(
        &mut self,
        gfx: &mut Gfx,
        texture: u16,
        u: i64,
        x: usize,
        anchor: i64,
        scale: i64,
        iscale: i64,
        light: usize,
        depth: u16,
    ) {
        let top = i64::from(self.columns.ceiling[x]) + 1;
        let bottom = i64::from(self.columns.floor[x]) - 1;
        let map = gfx.colormap(self.fixed_map.unwrap_or(light));
        let column = gfx.column(texture, u as i32);
        let h = column.len() as i64;
        if h == 0 {
            return;
        }
        let start = self.cyf - ((anchor * scale) >> 16);
        let y0 = edge(start).max(top).max(0);
        let y1 = (edge(start + h * scale) - 1).min(bottom).min(self.height as i64 - 1);
        for y in y0..=y1 {
            let i = y as usize * WIDTH + x;
            if self.depth[i] != FAR {
                continue;
            }
            let v = ((((y << 16) + 32768 - start) * iscale) >> 32).clamp(0, h - 1);
            let texel = column[v as usize];
            if texel != 0 {
                self.pixels[i] = map[usize::from(texel as u8)];
                self.depth[i] = depth;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plane(&mut self, gfx: &mut Gfx, x: usize, y0: i64, y1: i64, height: Fixed, flat: u16, light: i32) {
        let (y0, y1) = (y0.max(0), y1.min(self.height as i64 - 1));
        if y0 > y1 {
            return;
        }
        if flat == SKY {
            self.sky(gfx, x, y0, y1);
            return;
        }
        let Some(pixels) = gfx.flat_pixels(flat) else {
            return;
        };
        let h = (i64::from(height) - self.vz).abs();
        let lightnum = (light >> 4) + self.extralight;
        let (rx, ry) = (i64::from(self.columns.ray_x[x]), i64::from(self.columns.ray_y[x]));
        for y in y0..=y1 {
            let i = y as usize * WIDTH + x;
            if self.depth[i] != FAR {
                continue;
            }
            let dy = ((y << 16) + 32768 - self.cyf).abs().max(1);
            let z = ((h * PROJECTION) << 16) / dy;
            let wx = self.vx + ((rx * z) >> 16);
            let wy = self.vy + ((ry * z) >> 16);
            let texel = pixels[((((-wy) >> 16) & 63) * 64 + ((wx >> 16) & 63)) as usize];
            let map = gfx.colormap(self.fixed_map.unwrap_or_else(|| plane_light(lightnum, z)));
            self.pixels[i] = map[usize::from(texel)];
            self.depth[i] = (z >> 16).clamp(0, 65_533) as u16;
        }
    }

    fn sky(&mut self, gfx: &mut Gfx, x: usize, y0: i64, y1: i64) {
        let u = (self.angle.wrapping_add(self.columns.sky_angle[x]) >> 22) as i32;
        let texture = gfx.sky;
        let map = gfx.colormap(self.fixed_map.unwrap_or(0));
        let column = gfx.column(texture, u);
        let h = column.len() as i64;
        let offset = 100 - self.height as i64 / 2;
        for y in y0..=y1 {
            let i = y as usize * WIDTH + x;
            if self.depth[i] != FAR {
                continue;
            }
            if h > 0 {
                let v = (y + offset).rem_euclid(h);
                self.pixels[i] = map[usize::from(column[v as usize] as u8)];
            }
            self.depth[i] = SKY_DEPTH;
        }
    }

    fn sprite(&mut self, gfx: &Gfx, sprite: &Sprite) {
        let (dx, dy) = (i64::from(sprite.x) - self.vx, i64::from(sprite.y) - self.vy);
        let tz = (dx * self.cos + dy * self.sin) >> 16;
        if tz < NEAR {
            return;
        }
        let tx = (dx * self.sin - dy * self.cos) >> 16;
        if tx.abs() > 2 * tz + (128 << 16) {
            return;
        }
        let rotation = (point_to_angle(dx, dy)
            .wrapping_sub(sprite.angle)
            .wrapping_add(ANG180_HALF_ROTATION)
            >> 29) as usize;
        let Some((patch, flip)) = gfx.sprite(
            usize::from(sprite.sprite),
            usize::from(sprite.frame.wrapping_sub(b'A')),
            rotation,
        ) else {
            return;
        };
        let scale = ((PROJECTION << 32) / tz).max(1);
        let iscale = (1i64 << 32) / scale;
        let left = tx - (i64::from(patch.left()) << 16);
        let sx_left = (CENTER_X << 16) + ((left * scale) >> 16);
        let width = i64::from(patch.width());
        let sx_right = sx_left + width * scale;
        let first = edge(sx_left).max(0);
        let last = (edge(sx_right) - 1).min(WIDTH as i64 - 1);
        if first > last {
            return;
        }
        let anchor = i64::from(sprite.z) + (i64::from(patch.top()) << 16) - self.vz;
        let y_top = self.cyf - ((anchor * scale) >> 16);
        let depth = (tz >> 16).clamp(0, 65_533) as u16;
        let lightnum = (sprite.light >> 4) + self.extralight;
        let level = if sprite.bright { 0 } else { wall_light(lightnum, scale) };
        let map = gfx.colormap(self.fixed_map.unwrap_or(level));
        let shade = gfx.colormap(6);
        let rows = self.height as i64 - 1;
        for x in first..=last {
            let center = (x << 16) + 32768;
            let mut column = ((center - sx_left) * iscale) >> 32;
            if !(0..width).contains(&column) {
                continue;
            }
            if flip {
                column = width - 1 - column;
            }
            for (top, pixels) in patch.column(column as i32) {
                let start = y_top + i64::from(top) * scale;
                let end = start + pixels.len() as i64 * scale;
                let y0 = edge(start).max(0);
                let y1 = (edge(end) - 1).min(rows);
                for y in y0..=y1 {
                    let i = y as usize * WIDTH + x as usize;
                    if self.depth[i] <= depth {
                        continue;
                    }
                    let v = ((((y << 16) + 32768 - start) * iscale) >> 32).clamp(0, pixels.len() as i64 - 1);
                    self.pixels[i] = if sprite.fuzzy {
                        shade[usize::from(self.pixels[i])]
                    } else {
                        map[usize::from(pixels[v as usize])]
                    };
                    self.depth[i] = depth;
                }
            }
        }
    }

    /// The player's weapon, drawn over the view at screen offset (sx, sy)
    /// as the original positions it.
    #[allow(clippy::too_many_arguments)]
    pub fn weapon(&mut self, gfx: &Gfx, sprite: u16, frame: u8, sx: i32, sy: i32, light: i32, bright: bool) {
        let Some((patch, _)) = gfx.sprite(usize::from(sprite), usize::from(frame.wrapping_sub(b'A')), 0) else {
            return;
        };
        let lightnum = (light >> 4) + self.extralight;
        let level = if bright { 0 } else { wall_light(lightnum, 47 << 12) };
        let map = gfx.colormap(self.fixed_map.unwrap_or(level));
        let x0 = sx - patch.left();
        let y0 = self.height as i32 / 2 - 100 + sy - patch.top();
        for column in 0..patch.width() {
            let x = x0 + column;
            if !(0..WIDTH as i32).contains(&x) {
                continue;
            }
            for (top, pixels) in patch.column(column) {
                for (row, &pixel) in pixels.iter().enumerate() {
                    let y = y0 + top + row as i32;
                    if (0..self.height as i32).contains(&y) {
                        self.pixels[y as usize * WIDTH + x as usize] = map[usize::from(pixel)];
                    }
                }
            }
        }
    }
}

/// Added before taking the top three bits of a viewing angle, so each of
/// the eight sprite rotations covers the 45 degrees centred on it.
const ANG180_HALF_ROTATION: Angle = (ANG45 / 2).wrapping_mul(9);

