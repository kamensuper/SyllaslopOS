//! paint: draw with the mouse in a window. Drag to draw, drag with the
//! right button to erase; click a swatch (or 1-5) for a colour; c clears;
//! Escape quits. The bar shows the pointer's position while it hovers.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

const W: u32 = 320;
const H: u32 = 240;
const BAR: u32 = 22;
const PAPER: u32 = 0xffffff;
const COLORS: [u32; 5] = [0x2e3436, 0xcc0000, 0x4e9a06, 0x3465a4, 0xedd400];
static mut PIX: [u32; (W * H) as usize] = [0; (W * H) as usize];

/// "x,y" for the bar.
fn position(buf: &mut [u8; 16], x: i32, y: i32) -> usize {
    let mut n = 0;
    for (k, v) in [x, y].into_iter().enumerate() {
        if k == 1 {
            buf[n] = b',';
            n += 1;
        }
        let mut digits = [0u8; 6];
        let mut m = v.clamp(0, 99_999) as u32;
        let mut d = 0;
        loop {
            digits[d] = b'0' + (m % 10) as u8;
            d += 1;
            m /= 10;
            if m == 0 {
                break;
            }
        }
        while d > 0 {
            d -= 1;
            buf[n] = digits[d];
            n += 1;
        }
    }
    n
}

fn bar(cv: &mut syl::Canvas, pick: usize, at: Option<(i32, i32)>) {
    cv.fill_rect(0, 0, W, BAR, 0xd3d7cf);
    cv.fill_rect(0, BAR as i32 - 1, W, 1, 0x888a85);
    for (i, &c) in COLORS.iter().enumerate() {
        let x = 4 + i as i32 * 20;
        if i == pick {
            cv.fill_rect(x - 2, 1, 20, 19, 0x2e3436);
        }
        cv.fill_rect(x, 3, 16, 15, c);
    }
    cv.text(108, 4, b"c clear, right erase", 0x2e3436, 1);
    if let Some((x, y)) = at {
        let mut buf = [0u8; 16];
        let n = position(&mut buf, x, y - BAR as i32);
        let w = syl::Canvas::text_width(&buf[..n], 1) as i32;
        cv.text(W as i32 - 6 - w, 4, &buf[..n], 0x555753, 1);
    }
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
    let mut ink = COLORS[0];
    let mut at: Option<(i32, i32)> = None;
    let mut ev = syl::Event::default();
    loop {
        bar(&mut cv, pick, at);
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
            syl::EV_DOWN if y < BAR as i32 && ev.c == 1 => {
                if let Some(i) = (0..COLORS.len()).find(|&i| x >= 4 + i as i32 * 20 && x < 20 + i as i32 * 20) {
                    pick = i;
                }
            }
            syl::EV_DOWN if y >= BAR as i32 => {
                // Left draws, right erases (a wider brush).
                ink = if ev.c == 2 { PAPER } else { COLORS[pick] };
                let size = if ev.c == 2 { 12 } else { 3 };
                cv.line(x, y, x, y, size, ink);
                last = Some((x, y));
            }
            syl::EV_MOVE if ev.c == 0 => at = (y >= BAR as i32).then_some((x, y)),
            syl::EV_MOVE => {
                if let Some((lx, ly)) = last {
                    let size = if ink == PAPER { 12 } else { 3 };
                    // Keep strokes off the bar.
                    cv.line(lx, ly.max(BAR as i32 + 6), x, y.max(BAR as i32 + 6), size, ink);
                    last = Some((x, y));
                }
                at = None;
            }
            syl::EV_UP => last = None,
            _ => {}
        }
        // Keep strokes off the bar.
    }
}
