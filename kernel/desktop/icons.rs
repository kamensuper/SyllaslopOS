//! Icons and the desktop icons that open programs. Program icons are
//! Tango artwork (public domain) baked at 16 and 32 pixels by
//! tools/bake-icons.py; the Syllaslop emblem is drawn from shapes.
use super::apps::Program;
use super::canvas::{self, Painter, Style, Wallpaper, WHITE};
use super::dock;
use crate::graphics::{mix, Color, Rect, SMALL};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Icon {
    Computer,
    Terminal,
    Calculator,
    Clock,
    Appearance,
    About,
    Doom,
    Restart,
    Shutdown,
    Browser,
    Folder,
    TextFile,
    AudioFile,
    HtmlFile,
    Files,
    Editor,
    Media,
    ImageFile,
    Viewer,
    Logo,
}

impl Icon {
    pub fn of(program: Program) -> Self {
        match program {
            Program::Terminal => Self::Terminal,
            Program::Monitor => Self::Computer,
            Program::Calculator => Self::Calculator,
            Program::Clock => Self::Clock,
            Program::Appearance => Self::Appearance,
            Program::About => Self::About,
            Program::Doom => Self::Doom,
            Program::Browser => Self::Browser,
            Program::Files => Self::Files,
            Program::Editor => Self::Editor,
            Program::Media => Self::Media,
            Program::Viewer => Self::Viewer,
            Program::User => Self::Terminal,
        }
    }
}

/// The baked icon table (see tools/bake-icons.py): for each icon in
/// `BAKED`, 16x16 then 32x32 pixels of straight RGBA.
static BAKED_PIXELS: &[u8] = include_bytes!("assets/icons.bin");

const BAKED: [Icon; 17] = [
    Icon::Computer,
    Icon::Terminal,
    Icon::Calculator,
    Icon::Clock,
    Icon::Appearance,
    Icon::About,
    Icon::Doom,
    Icon::Restart,
    Icon::Shutdown,
    Icon::Browser,
    Icon::Folder,
    Icon::TextFile,
    Icon::AudioFile,
    Icon::HtmlFile,
    Icon::Files,
    Icon::Editor,
    Icon::Media,
];

const SMALL_BYTES: usize = 16 * 16 * 4;
const LARGE_BYTES: usize = 32 * 32 * 4;

/// The baked pixels of `icon` at `size`, if it has them at that size.
fn bitmap(icon: Icon, size: u32) -> Option<&'static [u8]> {
    let index = BAKED.iter().position(|&baked| baked == icon)?;
    let base = index * (SMALL_BYTES + LARGE_BYTES);
    let (start, len) = match size {
        16 => (base, SMALL_BYTES),
        32 => (base + SMALL_BYTES, LARGE_BYTES),
        _ => return None,
    };
    BAKED_PIXELS.get(start..start + len)
}

/// Blend straight-alpha pixels over the background `back` gives, writing
/// only the runs that are not fully transparent.
fn blit(painter: &mut Painter<'_>, pixels: &[u8], x: u32, y: u32, size: u32, back: &dyn Fn(u32) -> Color) {
    let mut row = [Color(0, 0, 0); 32];
    for r in 0..size {
        let yy = y + r;
        let behind = back(yy);
        let mut run: Option<u32> = None;
        for c in 0..=size {
            let alpha = if c < size {
                pixels[((r * size + c) * 4 + 3) as usize]
            } else {
                0
            };
            if alpha == 0 {
                if let Some(start) = run.take() {
                    painter.pixels(x + start, yy, &row[start as usize..c as usize]);
                }
                continue;
            }
            let at = ((r * size + c) * 4) as usize;
            let ink = Color(pixels[at], pixels[at + 1], pixels[at + 2]);
            row[c as usize] = mix(behind, ink, alpha);
            run.get_or_insert(c);
        }
    }
}

/// Draw `icon` at (x, y), `size` pixels square, over a background whose
/// row colours `back` gives. Program icons come from the baked Tango
/// artwork; the Syllaslop emblem is drawn, since it scales to any size.
pub fn draw(
    painter: &mut Painter<'_>,
    icon: Icon,
    x: u32,
    y: u32,
    size: u32,
    back: &dyn Fn(u32) -> Color,
) {
    if !painter.visible(Rect::new(x, y, size, size)) {
        return;
    }
    if let Some(pixels) = bitmap(icon, size) {
        blit(painter, pixels, x, y, size, back);
        return;
    }
    let (cx, cy) = (x as i32 + size as i32 / 2, y as i32 + size as i32 / 2);
    canvas::emblem(painter, cx, cy, (size as i32 * 9 / 32).max(1), back);
}

/// The programs on the desktop, top to bottom.
pub const DESKTOP: [Program; 12] = [
    Program::Monitor,
    Program::Terminal,
    Program::Calculator,
    Program::Clock,
    Program::Appearance,
    Program::About,
    Program::Doom,
    Program::Browser,
    Program::Files,
    Program::Editor,
    Program::Media,
    Program::Viewer,
];

const SLOT_W: u32 = 88;
const SLOT_H: u32 = 76;

pub fn caption(program: Program) -> &'static str {
    match program {
        Program::Monitor => "Computer",
        Program::Terminal => "Terminal",
        Program::Calculator => "Calculator",
        Program::Clock => "Clock",
        Program::Appearance => "Appearance",
        Program::About => "About",
        Program::Doom => "DOOM",
        Program::Browser => "Wander",
        Program::Files => "Files",
        Program::Editor => "Editor",
        Program::Media => "Media",
        Program::Viewer => "Pictures",
        Program::User => "Program",
    }
}

/// The area of desktop icon `index`: a column down the left edge, wrapping
/// into a second column on short displays.
pub fn slot(screen: Rect, index: usize) -> Rect {
    let top = dock::work(screen).y + 12;
    let rows = (screen.h.saturating_sub(top + 8) / SLOT_H).max(1) as usize;
    let (col, row) = ((index / rows) as u32, (index % rows) as u32);
    Rect::new(8 + col * SLOT_W, top + row * SLOT_H, SLOT_W, SLOT_H)
}

pub fn glyph(slot: Rect) -> Rect {
    Rect::new(slot.x + (SLOT_W - 32) / 2, slot.y + 6, 32, 32)
}

fn caption_rect(slot: Rect, text: &[u8]) -> Rect {
    let w = (super::canvas::text_width(text, &SMALL) + 8).min(SLOT_W);
    Rect::new(slot.x + (SLOT_W - w) / 2, slot.y + 44, w, SMALL.h + 2)
}

pub fn hit(screen: Rect, x: u32, y: u32) -> Option<usize> {
    (0..DESKTOP.len()).find(|&index| {
        let slot = slot(screen, index);
        glyph(slot).contains(x, y)
            || caption_rect(slot, caption(DESKTOP[index]).as_bytes()).contains(x, y)
    })
}

pub fn desktop(
    painter: &mut Painter<'_>,
    screen: Rect,
    wallpaper: Wallpaper,
    selected: Option<usize>,
    style: &Style,
) {
    let back = |y: u32| wallpaper.at(screen, y);
    for (index, &program) in DESKTOP.iter().enumerate() {
        let slot = slot(screen, index);
        if !painter.visible(slot) {
            continue;
        }
        let icon = glyph(slot);
        draw(painter, Icon::of(program), icon.x, icon.y, 32, &back);
        let text = caption(program).as_bytes();
        let label = caption_rect(slot, text);
        let inner = Rect::new(label.x + 3, label.y + 1, label.w.saturating_sub(6), SMALL.h);
        if selected == Some(index) {
            painter.fill(label, style.select);
            painter.text(inner, text, &SMALL, 1, style.select_ink, style.select);
        } else {
            painter.label(inner, text, &SMALL, WHITE, Some(Color(0, 0, 0)), false, &back);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_icons_stay_on_screen_and_hit_their_slots() {
        for screen in [
            Rect::new(0, 0, 640, 480),
            Rect::new(0, 0, 800, 600),
            Rect::new(0, 0, 1024, 768),
        ] {
            for index in 0..DESKTOP.len() {
                let slot = slot(screen, index);
                assert!(slot.bottom() <= screen.h && slot.right() <= screen.w);
                assert!(slot.y >= dock::HEIGHT);
                let icon = glyph(slot);
                assert_eq!(hit(screen, icon.x + 1, icon.y + 1), Some(index));
            }
        }
        assert_eq!(hit(Rect::new(0, 0, 1024, 768), 1000, 700), None);
    }
}
