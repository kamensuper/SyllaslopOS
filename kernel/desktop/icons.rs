//! Icons, drawn from shapes rather than stored bitmaps, so one design
//! serves the 16-pixel menu and Dock size and the 32-pixel desktop size,
//! and the desktop icons that open programs.
use super::apps::Program;
use super::canvas::{self, Painter, Style, Wallpaper, DARK, SHADOW, WHITE};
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
        }
    }
}

/// Maps the 32-unit design grid onto an icon `size` pixels square.
#[derive(Clone, Copy)]
struct Grid {
    x: u32,
    y: u32,
    size: u32,
}

impl Grid {
    fn at(&self, unit: u32) -> u32 {
        unit * self.size / 32
    }

    fn rect(&self, gx: u32, gy: u32, gw: u32, gh: u32) -> Rect {
        let (x0, x1) = (self.at(gx), self.at(gx + gw));
        let (y0, y1) = (self.at(gy), self.at(gy + gh));
        Rect::new(
            self.x + x0,
            self.y + y0,
            (x1 - x0).max(1),
            (y1 - y0).max(1),
        )
    }

    fn point(&self, gx: u32, gy: u32) -> (i32, i32) {
        ((self.x + self.at(gx)) as i32, (self.y + self.at(gy)) as i32)
    }

    fn len(&self, units: u32) -> i32 {
        self.at(units).max(1) as i32
    }
}

/// Draw `icon` at (x, y), `size` pixels square, over a background whose
/// row colours `back` gives.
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
    let g = Grid { x, y, size };
    match icon {
        Icon::Computer => monitor(painter, &g, Color(208, 205, 198), false),
        Icon::Terminal => monitor(painter, &g, Color(92, 94, 106), true),
        Icon::Calculator => calculator(painter, &g),
        Icon::Clock => clock(painter, &g, back),
        Icon::Appearance => palette(painter, &g, back),
        Icon::About => {
            badge(painter, &g, Color(124, 184, 255), Color(20, 70, 176), back);
            painter.fill(g.rect(15, 7, 3, 3), WHITE);
            painter.fill(g.rect(13, 12, 5, 2), WHITE);
            painter.fill(g.rect(15, 12, 3, 11), WHITE);
            painter.fill(g.rect(13, 22, 7, 2), WHITE);
        }
        Icon::Doom => demon(painter, &g, back),
        Icon::Restart => power(painter, &g, Color(132, 218, 116), Color(26, 122, 40), true, back),
        Icon::Shutdown => power(painter, &g, Color(255, 136, 120), Color(168, 24, 20), false, back),
        Icon::Logo => {
            let (cx, cy) = g.point(16, 16);
            canvas::emblem(painter, cx, cy, g.len(9), back);
        }
    }
}

fn monitor(p: &mut Painter<'_>, g: &Grid, case: Color, terminal: bool) {
    p.fill(g.rect(2, 2, 28, 21), DARK);
    let body = g.rect(3, 3, 26, 19);
    p.fill(body, case);
    p.edges(body, mix(case, WHITE, 150), mix(case, DARK, 120));
    let screen = g.rect(6, 6, 20, 13);
    if terminal {
        let glass = Color(6, 10, 8);
        let green = Color(96, 236, 128);
        p.fill(screen, glass);
        p.fill(g.rect(8, 8, 6, 2), green);
        p.fill(g.rect(8, 12, 12, 2), mix(glass, green, 150));
        p.fill(g.rect(8, 16, 3, 2), green);
        p.fill(g.rect(12, 16, 3, 2), WHITE);
    } else {
        let sky = Color(112, 172, 242);
        p.gradient(screen, sky, Color(20, 52, 140));
        p.fill(g.rect(8, 8, 9, 1), mix(sky, WHITE, 140));
    }
    p.fill(g.rect(13, 23, 6, 3), SHADOW);
    p.fill(g.rect(7, 26, 18, 4), DARK);
    p.fill(g.rect(8, 26, 16, 3), case);
    p.fill(g.rect(24, 20, 2, 1), Color(70, 210, 90));
}

fn calculator(p: &mut Painter<'_>, g: &Grid) {
    p.fill(g.rect(6, 1, 20, 30), DARK);
    let body = g.rect(7, 2, 18, 28);
    p.fill(body, Color(84, 88, 102));
    p.edges(body, Color(140, 146, 160), Color(40, 42, 50));
    p.fill(g.rect(9, 4, 14, 7), Color(30, 40, 30));
    p.fill(g.rect(10, 5, 12, 5), Color(178, 208, 150));
    p.fill(g.rect(16, 6, 5, 3), Color(40, 60, 36));
    for row in 0..4 {
        for col in 0..3 {
            let face = if col == 2 && row >= 2 {
                Color(240, 150, 60)
            } else {
                Color(226, 226, 230)
            };
            p.fill(g.rect(9 + col * 5, 13 + row * 4, 4, 3), face);
        }
    }
}

fn clock(p: &mut Painter<'_>, g: &Grid, back: &dyn Fn(u32) -> Color) {
    let (cx, cy) = g.point(16, 16);
    let rim = Color(70, 72, 82);
    let (top, size) = (g.y, g.size);
    let face = move |y: u32| {
        mix(WHITE, Color(214, 210, 198), (y.saturating_sub(top) * 255 / size.max(1)).min(255) as u8)
    };
    p.disk(cx, cy, g.len(14), &|_| rim, back);
    p.disk(cx, cy, g.len(12), &face, &|_| rim);
    let ink = Color(40, 40, 48);
    for (gx, gy, gw, gh) in [(15, 5, 2, 3), (15, 24, 2, 3), (5, 15, 3, 2), (24, 15, 3, 2)] {
        p.fill(g.rect(gx, gy, gw, gh), ink);
    }
    let thick = (g.size / 16) as i32;
    p.line((cx, cy), g.point(16, 8), thick, ink);
    p.line((cx, cy), g.point(21, 19), thick, ink);
    p.fill(g.rect(15, 15, 2, 2), Color(200, 30, 30));
}

fn palette(p: &mut Painter<'_>, g: &Grid, back: &dyn Fn(u32) -> Color) {
    let (cx, cy) = g.point(15, 16);
    let edge = Color(150, 112, 64);
    let wood = Color(234, 208, 160);
    p.disk(cx, cy, g.len(14), &|_| edge, back);
    p.disk(cx, cy, g.len(13), &|_| wood, &|_| edge);
    for (gx, gy, color) in [
        (9, 12, Color(222, 46, 46)),
        (16, 8, Color(52, 176, 72)),
        (23, 12, Color(48, 96, 226)),
        (10, 20, Color(250, 206, 40)),
    ] {
        let (dx, dy) = g.point(gx, gy);
        p.disk(dx, dy, g.len(3), &|_| color, &|_| wood);
    }
    p.line(g.point(18, 29), g.point(28, 19), g.len(2), Color(120, 70, 30));
    p.fill(g.rect(27, 16, 3, 3), Color(30, 30, 30));
}

fn badge(p: &mut Painter<'_>, g: &Grid, light: Color, dark: Color, back: &dyn Fn(u32) -> Color) {
    let (cx, cy) = g.point(16, 16);
    let (top, size) = (g.y, g.size);
    let fill = move |y: u32| mix(light, dark, (y.saturating_sub(top) * 255 / size.max(1)).min(255) as u8);
    let rim = mix(dark, Color(0, 0, 0), 90);
    p.disk(cx, cy, g.len(14), &|_| rim, back);
    p.disk(cx, cy, g.len(13), &fill, &|_| rim);
    let glow = |y: u32| mix(fill(y), WHITE, 100);
    p.disk(cx - g.len(3), cy - g.len(5), g.len(5), &glow, &fill);
}

fn power(
    p: &mut Painter<'_>,
    g: &Grid,
    light: Color,
    dark: Color,
    restart: bool,
    back: &dyn Fn(u32) -> Color,
) {
    badge(p, g, light, dark, back);
    let (cx, cy) = g.point(16, 17);
    let r = g.len(8);
    p.ring(cx, cy, r, r, g.len(2), -r / 3, r, WHITE);
    if restart {
        // An arrowhead on the left end of the ring, pointing up.
        let (ax, ay) = g.point(8, 14);
        let n = g.len(3);
        for step in 0..n {
            let half = n - step;
            let x = (ax - half).max(0) as u32;
            let y = (ay - step).max(0) as u32;
            p.fill(Rect::new(x, y, (2 * half) as u32, 1), WHITE);
        }
    } else {
        p.fill(g.rect(15, 5, 2, 11), WHITE);
    }
}

/// A horned, grinning demon on a fiery badge.
fn demon(p: &mut Painter<'_>, g: &Grid, back: &dyn Fn(u32) -> Color) {
    let bone = Color(236, 224, 196);
    p.line(g.point(9, 10), g.point(4, 1), g.len(3), mix(bone, DARK, 60));
    p.line(g.point(23, 10), g.point(28, 1), g.len(3), mix(bone, DARK, 60));
    p.line(g.point(9, 10), g.point(5, 2), g.len(2), bone);
    p.line(g.point(23, 10), g.point(27, 2), g.len(2), bone);
    badge(p, g, Color(255, 150, 60), Color(120, 12, 4), back);
    let socket = Color(30, 0, 0);
    p.fill(g.rect(9, 12, 6, 5), socket);
    p.fill(g.rect(18, 12, 6, 5), socket);
    p.fill(g.rect(11, 13, 2, 2), Color(255, 236, 80));
    p.fill(g.rect(20, 13, 2, 2), Color(255, 236, 80));
    p.fill(g.rect(9, 20, 15, 5), socket);
    for tooth in 0..4 {
        p.fill(g.rect(10 + tooth * 4, 20, 2, 3), bone);
    }
}

/// The programs on the desktop, top to bottom.
pub const DESKTOP: [Program; 7] = [
    Program::Monitor,
    Program::Terminal,
    Program::Calculator,
    Program::Clock,
    Program::Appearance,
    Program::About,
    Program::Doom,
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
    }
}

/// The area of desktop icon `index`: a column down the left edge, wrapping
/// into a second column on short displays.
pub fn slot(screen: Rect, index: usize) -> Rect {
    let top = dock::HEIGHT + 12;
    let rows = (screen.h.saturating_sub(top + 8) / SLOT_H).max(1) as usize;
    let (col, row) = ((index / rows) as u32, (index % rows) as u32);
    Rect::new(8 + col * SLOT_W, top + row * SLOT_H, SLOT_W, SLOT_H)
}

pub fn glyph(slot: Rect) -> Rect {
    Rect::new(slot.x + (SLOT_W - 32) / 2, slot.y + 6, 32, 32)
}

fn caption_rect(slot: Rect, text: &[u8]) -> Rect {
    let w = (text.len() as u32 * SMALL.w + 6).min(SLOT_W);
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
