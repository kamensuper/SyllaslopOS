//! paint: draw with the mouse in a window. Drag to draw; click a swatch
//! (or 1-5) for a colour; c clears; Escape quits.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

const W: u32 = 320;
const H: u32 = 240;
const BAR: u32 = 22;
const PAPER: u32 = 0xffffff;
const COLORS: [u32; 5] = [0x2e3436, 0xcc0000, 0x4e9a06, 0x3465a4, 0xedd400];
static mut PIX: [u32; (W * H) as usize] = [0; (W * H) as usize];

fn bar(cv: &mut syl::Canvas, pick: usize) {
    cv.fill_rect(0, 0, W, BAR, 0xd3d7cf);
    cv.fill_rect(0, BAR as i32 - 1, W, 1, 0x888a85);
    for (i, &c) in COLORS.iter().enumerate() {
        let x = 4 + i as i32 * 20;
        if i == pick {
            cv.fill_rect(x - 2, 1, 20, 19, 0x2e3436);
        }
        cv.fill_rect(x, 3, 16, 15, c);
    }
    cv.text(110, 4, b"c: clear  esc: quit", 0x2e3436, 1);
}

fn main(_: syl::Args) -> i32 {
    // SAFETY: the only reference to the pixel buffer.
    let px = unsafe { &mut *core::ptr::addr_of_mut!(PIX) };
    let win = syl::win_create(W, H, b"Paint");
    if win < 0 {
        eprintln!("paint: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut cv = syl::Canvas::new(px, W, H);
    cv.clear(PAPER);
    let mut pick = 0usize;
    let mut last: Option<(i32, i32)> = None;
    let mut ev = syl::Event::default();
    loop {
        bar(&mut cv, pick);
        syl::win_blit(win, cv.px);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        let (x, y) = (ev.a, ev.b);
        match ev.kind {
            syl::EV_KEY => match ev.a as u8 {
                b'c' => cv.fill_rect(0, BAR as i32, W, H - BAR, PAPER),
                k @ b'1'..=b'5' => pick = usize::from(k - b'1'),
                27 => return 0,
                _ => {}
            },
            syl::EV_DOWN if y < BAR as i32 => {
                if let Some(i) = (0..COLORS.len()).find(|&i| x >= 4 + i as i32 * 20 && x < 20 + i as i32 * 20) {
                    pick = i;
                }
            }
            syl::EV_DOWN => {
                cv.line(x, y, x, y, 3, COLORS[pick]);
                last = Some((x, y));
            }
            syl::EV_MOVE => {
                if let Some((lx, ly)) = last {
                    cv.line(lx, ly, x, y, 3, COLORS[pick]);
                    last = Some((x, y));
                }
            }
            syl::EV_UP => last = None,
            _ => {}
        }
        // Keep strokes off the bar.
    }
}
