//! The interface typeface: DejaVu Sans at 12 px, regular and bold, baked
//! by `tools/bake-font.py` into anti-aliased coverage maps. Chrome, menus,
//! labels and buttons use it; the Terminal, the Editor's text and other
//! column-aligned views keep the monospace console font.
use super::canvas::Painter;
use crate::graphics::{mix, Color, Rect};

static DATA: &[u8] = include_bytes!("assets/sans.bin");

const GLYPH: usize = 9;

#[derive(Clone, Copy)]
pub struct Face {
    start: usize,
}

pub const REGULAR: Face = Face { start: 5 };
pub const BOLD: Face = Face { start: 5 + face_len(5) };

const fn face_len(start: usize) -> usize {
    let cover = start + 2 + 95 * GLYPH;
    let n = DATA[cover] as usize
        | (DATA[cover + 1] as usize) << 8
        | (DATA[cover + 2] as usize) << 16
        | (DATA[cover + 3] as usize) << 24;
    2 + 95 * GLYPH + 4 + n
}

struct Glyph {
    advance: u32,
    left: i32,
    top: u32,
    w: u32,
    h: u32,
    at: usize,
}

impl Face {
    pub fn line(self) -> u32 {
        DATA[self.start] as u32
    }

    pub fn ascent(self) -> u32 {
        DATA[self.start + 1] as u32
    }

    fn glyph(self, byte: u8) -> Glyph {
        let code = if (32..127).contains(&byte) { byte } else { b'?' };
        let p = self.start + 2 + (code - 32) as usize * GLYPH;
        let d = &DATA[p..p + GLYPH];
        let offset = u32::from_le_bytes([d[5], d[6], d[7], d[8]]) as usize;
        Glyph {
            advance: d[0] as u32,
            left: d[1] as i8 as i32,
            top: d[2] as u32,
            w: d[3] as u32,
            h: d[4] as u32,
            at: self.start + 2 + 95 * GLYPH + 4 + offset,
        }
    }

    pub fn width(self, text: &[u8]) -> u32 {
        text.iter().map(|&b| self.glyph(b).advance).sum()
    }

    /// How many bytes of `text` fit in `max` pixels, leaving room for an
    /// ellipsis when the whole text does not fit. Returns (bytes, ellipsis).
    pub fn fit(self, text: &[u8], max: u32) -> (usize, bool) {
        if self.width(text) <= max {
            return (text.len(), false);
        }
        let room = max.saturating_sub(self.width(b"..."));
        let mut used = 0;
        for (i, &b) in text.iter().enumerate() {
            used += self.glyph(b).advance;
            if used > room {
                return (i, true);
            }
        }
        (text.len(), true)
    }

    /// Draw `text` with its line top at `y`, from `x`, each pixel blended
    /// against `back(row)`. Returns the pen position after the text.
    pub fn draw(self, painter: &mut Painter<'_>, x: u32, y: u32, text: &[u8], ink: Color, back: &dyn Fn(u32) -> Color) -> u32 {
        let mut pen = x as i32;
        for &b in text {
            let g = self.glyph(b);
            let gx = pen + g.left;
            let area = Rect::new(gx.max(0) as u32, y + g.top, g.w, g.h);
            if g.w > 0 && painter.visible(area) {
                for row in 0..g.h {
                    let py = y + g.top + row;
                    let tone = back(py);
                    for col in 0..g.w {
                        let a = DATA[g.at + (row * g.w + col) as usize];
                        let px = gx + col as i32;
                        if a > 8 && px >= 0 {
                            painter.plot(px as u32, py, mix(tone, ink, a));
                        }
                    }
                }
            }
            pen += g.advance as i32;
        }
        pen.max(0) as u32
    }

    /// One line inside `rect`, cut with an ellipsis if it is too wide.
    pub fn draw_in(self, painter: &mut Painter<'_>, rect: Rect, text: &[u8], ink: Color, back: &dyn Fn(u32) -> Color) {
        let (n, cut) = self.fit(text, rect.w);
        let mut painter = painter.clipped(rect);
        let end = self.draw(&mut painter, rect.x, rect.y, &text[..n], ink, back);
        if cut {
            self.draw(&mut painter, end, rect.y, b"...", ink, back);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_baked_font_is_proportional_and_fits_with_an_ellipsis() {
        assert_eq!(&DATA[..4], b"SFN1");
        assert_eq!(REGULAR.ascent(), 12);
        assert!(REGULAR.width(b"i") < REGULAR.width(b"W"));
        assert!(BOLD.width(b"Appearance") > REGULAR.width(b"Appearance"));
        let (n, cut) = REGULAR.fit(b"Boundary Waters", 60);
        assert!(cut && n < 15 && REGULAR.width(&b"Boundary Waters"[..n]) + REGULAR.width(b"...") <= 60);
        assert_eq!(REGULAR.fit(b"Fill", 60), (4, false));
    }
}
