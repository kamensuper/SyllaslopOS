//! The small programs: Appearance and About (Calculator and Clock are
//! ring-3 programs, /bin/calc and /bin/clock).
use super::apps::Reply;
use super::canvas::{
    self, Painter, Style, Wallpaper, DARK, FACE, HIGHLIGHT, INK, LCD, LCD_INK, MUTED_LIGHT,
    SCHEMES, SHADOW,
};
use crate::console::{self, Line, Theme, Tone, VERSION};
use crate::graphics::{mix, Color, Font, Rect, BODY, SMALL};
use crate::input::Key;
use crate::time::DateTime;

fn scheme_group(content: Rect) -> Rect {
    Rect::new(content.x + 10, content.y + 8, content.w.saturating_sub(20), 112)
}

fn wallpaper_group(content: Rect) -> Rect {
    Rect::new(content.x + 10, content.y + 128, content.w.saturating_sub(20), 252)
}

/// A wallpaper thumbnail: three to a row, 4:3, with its name beneath.
pub fn wallpaper_row(content: Rect, index: usize) -> Rect {
    let group = wallpaper_group(content);
    let (w, h) = (96, 72);
    let gap = group.w.saturating_sub(20 + 3 * w) / 2;
    let (col, line) = ((index % 3) as u32, (index / 3) as u32);
    Rect::new(group.x + 10 + col * (w + gap), group.y + 22 + line * (h + 26), w, h)
}

/// The scaling buttons under the thumbnails.
pub fn scale_button(content: Rect, index: usize) -> Rect {
    let group = wallpaper_group(content);
    let w = (group.w.saturating_sub(20 + 4 * 6)) / 5;
    Rect::new(group.x + 10 + index as u32 * (w + 6), group.bottom() - 32, w, 24)
}

fn row(group: Rect, index: usize) -> Rect {
    Rect::new(group.x + 10, group.y + 20 + index as u32 * 28, group.w.saturating_sub(20), 26)
}

pub fn scheme_row(content: Rect, index: usize) -> Rect {
    row(scheme_group(content), index)
}


/// One radio row: the button, a sunken swatch (returned for the caller to
/// fill) and the name.
fn option(painter: &mut Painter<'_>, rect: Rect, chosen: bool, name: &[u8], style: &Style) -> Rect {
    let back = if chosen { mix(FACE, style.select, 44) } else { FACE };
    if chosen {
        painter.fill(rect, back);
    }
    painter.radio(rect.x as i32 + 10, (rect.y + rect.h / 2) as i32, chosen, back);
    let swatch = Rect::new(rect.x + 26, rect.y + 4, 84, rect.h - 8);
    painter.edges(
        Rect::new(swatch.x - 1, swatch.y - 1, swatch.w + 2, swatch.h + 2),
        SHADOW,
        HIGHLIGHT,
    );
    painter.text(
        Rect::new(rect.x + 122, rect.y + (rect.h - SMALL.h) / 2, rect.w.saturating_sub(126), SMALL.h),
        name,
        &SMALL,
        1,
        INK,
        back,
    );
    swatch
}

/// Appearance's page tabs: Theme, Customize and Date & Time.
pub fn appearance_tab(content: Rect, page: u8) -> Rect {
    Rect::new(content.x + 10 + page as u32 * 100, content.y + 6, 96, 24)
}

pub fn appearance_body(content: Rect) -> Rect {
    Rect::new(content.x, content.y + 34, content.w, content.h.saturating_sub(34))
}

pub fn appearance_tabs(painter: &mut Painter<'_>, content: Rect, page: u8, style: &Style) {
    painter.fill(Rect::new(content.x, content.y, content.w, 34), FACE);
    painter.fill(Rect::new(content.x, content.y + 33, content.w, 1), SHADOW);
    for (i, label) in [&b"Theme"[..], b"Customize", b"Date & Time"].iter().enumerate() {
        let on = page as usize == i;
        let face = if on { style.select } else { FACE };
        let ink = if on { style.select_ink } else { INK };
        painter.button(appearance_tab(content, i as u8), label, face, ink, on);
    }
}

pub fn appearance(painter: &mut Painter<'_>, area: Rect, theme: Theme, wallpaper: Wallpaper, style: &Style) {
    painter.fill(area, FACE);
    painter.group(scheme_group(area), b"Window scheme");
    for (index, &scheme) in SCHEMES.iter().enumerate() {
        let look = Style::new(scheme);
        let swatch = option(painter, scheme_row(area, index), scheme == theme, Style::name(scheme).as_bytes(), style);
        painter.gradient(swatch, look.title_top, look.title_bottom);
        let back = |y: u32| canvas::shade(swatch, look.title_top, look.title_bottom, y);
        painter.label(
            Rect::new(swatch.x + 6, swatch.y + 1, swatch.w - 8, SMALL.h),
            b"Title",
            &SMALL,
            look.title_ink,
            look.title_shadow,
            true,
            &back,
        );
    }
    painter.group(wallpaper_group(area), b"Desktop background");
    let prefs = super::prefs::get();
    for (index, &choice) in Wallpaper::ALL.iter().enumerate() {
        let thumb = wallpaper_row(area, index);
        let chosen = choice == wallpaper && !prefs.custom_wall;
        let ring = Rect::new(thumb.x - 3, thumb.y - 3, thumb.w + 6, thumb.h + 6);
        if chosen {
            painter.border(ring, 2, style.select);
        }
        painter.edges(Rect::new(thumb.x - 1, thumb.y - 1, thumb.w + 2, thumb.h + 2), SHADOW, HIGHLIGHT);
        let mut line = [Color(0, 0, 0); 160];
        let n = (thumb.w as usize).min(line.len());
        for dy in 0..thumb.h {
            if let Some(photo) = choice.photo() {
                let sy = dy * photo.height() / thumb.h;
                for (dx, px) in line[..n].iter_mut().enumerate() {
                    *px = photo.pixel(dx as u32 * photo.width() / thumb.w, sy);
                }
            } else {
                let c = choice.base((dy * 255 / thumb.h.saturating_sub(1).max(1)) as u8);
                line[..n].iter_mut().for_each(|px| *px = c);
            }
            painter.pixels(thumb.x, thumb.y + dy, &line[..n]);
        }
        let name = choice.name().as_bytes();
        let caption = Rect::new(thumb.x - 4, thumb.bottom() + 4, thumb.w + 8, SMALL.h);
        let ink = if chosen { INK } else { MUTED_LIGHT };
        painter.text(canvas::centred(caption, name, &SMALL), name, &SMALL, 1, ink, FACE);
    }
    for (index, scale) in super::photo::Scale::ALL.iter().enumerate() {
        let on = prefs.scale as usize == index;
        let face = if on { style.select } else { FACE };
        let ink = if on { style.select_ink } else { INK };
        painter.button(scale_button(area, index), scale.name().as_bytes(), face, ink, on);
    }
    let tip = b"Tip: Terminal's theme command works too.";
    painter.text(
        Rect::new(area.x + 12, area.y + 388, area.w.saturating_sub(24), SMALL.h),
        tip,
        &SMALL,
        1,
        MUTED_LIGHT,
        FACE,
    );
}

pub fn ok_button(content: Rect) -> Rect {
    Rect::new(
        content.right().saturating_sub(96),
        content.bottom().saturating_sub(38),
        84,
        28,
    )
}

pub fn about(painter: &mut Painter<'_>, area: Rect, style: &Style) {
    painter.fill(area, FACE);
    let behind = |_: u32| FACE;
    canvas::emblem(painter, (area.x + 56) as i32, (area.y + 50) as i32, 26, &behind);
    for dx in 0..2 {
        painter.text(
            Rect::new(area.x + 112 + dx, area.y + 14, 9 * BODY.w * 2, BODY.h * 2),
            b"Syllaslop",
            &BODY,
            2,
            INK,
            FACE,
        );
    }
    painter.text(
        Rect::new(area.x + 114, area.y + 54, 200, SMALL.h),
        b"Desktop Edition",
        &SMALL,
        1,
        style.deep,
        FACE,
    );
    painter.separator(area.x + 12, area.y + 86, area.w.saturating_sub(24));
    let version = Line::format(Tone::Text, format_args!("Syllaslop Desktop with slc {VERSION}"));
    let lines: [&[u8]; 5] = [
        version.bytes(),
        b"A windowed desktop for SyllaslopOS, after",
        b"Syllable, AtheOS and BeOS. Written in Rust,",
        b"with no heap: every buffer has a fixed size.",
        b"Glyphs derived from DejaVu Sans Mono.",
    ];
    for (number, text) in lines.iter().enumerate() {
        painter.text(
            Rect::new(area.x + 20, area.y + 98 + number as u32 * 20, area.w.saturating_sub(40), SMALL.h),
            text,
            &SMALL,
            1,
            if number == 0 { INK } else { MUTED_LIGHT },
            FACE,
        );
    }
    painter.button(ok_button(area), b"OK", FACE, INK, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_rows_fit_their_groups() {
        let content = Rect::new(0, 0, 372, 286);
        for index in 0..3 {
            let scheme = scheme_row(content, index);
            let wallpaper = wallpaper_row(content, index);
            assert_eq!(scheme.intersect(scheme_group(content)), scheme);
            assert_eq!(wallpaper.intersect(wallpaper_group(content)), wallpaper);
        }
        assert!(ok_button(content).right() <= content.right());
    }
}
