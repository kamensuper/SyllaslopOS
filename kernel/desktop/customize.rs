//! Appearance's Customize page: accent colour, a custom background made
//! from two colours and a pattern, and desktop switches (Dock at the
//! bottom, desktop icons, clock seconds). Every change is saved at once.

use super::canvas::{Painter, Style, FACE};
use super::prefs::{self, Prefs, PALETTE};
use super::theme::{self, INK, LINE, SHEEN, SOFT_LINE};
use crate::graphics::{mix, Color, Rect, SMALL};

pub fn swatch(body: Rect, row: u32, i: usize) -> Rect {
    Rect::new(body.x + 120 + i as u32 * 22, body.y + 10 + row * 30, 18, 18)
}
pub fn pattern_button(body: Rect, i: usize) -> Rect {
    Rect::new(body.x + 120 + i as u32 * 70, body.y + 130, 64, 22)
}
pub fn check(body: Rect, i: usize) -> Rect {
    Rect::new(body.x + 14, body.y + 172 + i as u32 * 26, body.w.saturating_sub(28), 22)
}

const CHECKS: [&[u8]; 4] = [b"Use the custom background", b"Dock at the bottom of the screen", b"Show desktop icons", b"Show seconds on the clock"];

fn flag(p: &Prefs, i: usize) -> bool {
    [p.custom_wall, p.dock_bottom, p.icons, p.seconds][i]
}

/// Apply a click; returns true when something changed.
pub fn click(body: Rect, x: u32, y: u32) -> bool {
    let mut p = prefs::get();
    let before = p;
    for i in 0..13 {
        if swatch(body, 0, i).contains(x, y) {
            p.accent = i as u8;
        }
    }
    for i in 0..12 {
        if swatch(body, 1, i).contains(x, y) {
            p.wall_top = i as u8;
            p.custom_wall = true;
        }
        if swatch(body, 2, i).contains(x, y) {
            p.wall_bottom = i as u8;
            p.custom_wall = true;
        }
    }
    for i in 0..3 {
        if pattern_button(body, i).contains(x, y) {
            p.pattern = i as u8;
            p.custom_wall = true;
        }
    }
    for i in 0..4 {
        if check(body, i).contains(x, y) {
            match i {
                0 => p.custom_wall = !p.custom_wall,
                1 => p.dock_bottom = !p.dock_bottom,
                2 => p.icons = !p.icons,
                _ => p.seconds = !p.seconds,
            }
        }
    }
    if p != before {
        prefs::save(p);
        return true;
    }
    false
}

pub fn draw(painter: &mut Painter<'_>, body: Rect, style: &Style, scheme_accent: Color) {
    let p = prefs::get();
    painter.fill(body, FACE);
    let plain = |_: u32| FACE;
    let rows: [&[u8]; 3] = [b"Accent", b"Background top", b"Background bottom"];
    for (row, label) in rows.iter().enumerate() {
        painter.label(Rect::new(body.x + 14, body.y + 11 + row as u32 * 30, 104, SMALL.h), label, &SMALL, INK, None, false, &plain);
        let count = if row == 0 { 13 } else { 12 };
        for i in 0..count {
            let r = swatch(body, row as u32, i);
            let color = if row == 0 { if i == 0 { scheme_accent } else { PALETTE[i - 1] } } else { PALETTE[i] };
            let chosen = match row {
                0 => p.accent as usize == i,
                1 => p.wall_top as usize == i,
                _ => p.wall_bottom as usize == i,
            };
            if chosen {
                painter.outline(Rect::new(r.x - 2, r.y - 2, r.w + 4, r.h + 4), LINE);
            }
            theme::rounded(painter, r, mix(color, LINE, 120), mix(color, SHEEN, 50), color);
            if row == 0 && i == 0 {
                // "Follow the scheme" is marked with a small dot.
                painter.fill(Rect::new(r.x + 7, r.y + 7, 4, 4), SHEEN);
            }
        }
    }
    painter.label(Rect::new(body.x + 14, body.y + 133, 104, SMALL.h), b"Pattern", &SMALL, INK, None, false, &plain);
    for (i, label) in [&b"Smooth"[..], b"Bands", b"Steps"].iter().enumerate() {
        let r = pattern_button(body, i);
        painter.button(r, label, if p.pattern as usize == i { style.select } else { FACE }, if p.pattern as usize == i { style.select_ink } else { INK }, p.pattern as usize == i);
    }
    // A live preview of the custom background.
    let preview = Rect::new(body.right().saturating_sub(84), body.y + 130, 70, 24);
    for line in 0..preview.h {
        painter.fill(Rect::new(preview.x, preview.y + line, preview.w, 1), p.wall((line * 255 / (preview.h - 1)) as u8));
    }
    painter.outline(preview, SOFT_LINE);
    for (i, label) in CHECKS.iter().enumerate() {
        let r = check(body, i);
        let on = flag(&p, i);
        let b = Rect::new(r.x, r.y + 3, 16, 16);
        theme::rounded(painter, b, SOFT_LINE, Color(255, 255, 255), Color(240, 238, 232));
        if on {
            painter.line((b.x as i32 + 3, b.y as i32 + 8), (b.x as i32 + 6, b.y as i32 + 12), 2, style.select);
            painter.line((b.x as i32 + 6, b.y as i32 + 12), (b.x as i32 + 12, b.y as i32 + 4), 2, style.select);
        }
        painter.label(Rect::new(r.x + 24, r.y + 3, r.w.saturating_sub(24), SMALL.h), label, &SMALL, INK, None, false, &plain);
    }
}
