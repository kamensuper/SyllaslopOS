//! monitor: the System Monitor as a ring-3 program. Four tabs (System,
//! Processor, Memory, Devices) show the console's sysinfo, cpu, memory
//! and devices reports, fetched with the SYSINFO call and refreshed every
//! 2 s. Left / Right / Tab or a click switch tabs; Escape or q closes.
//! Several can run at once, each its own process.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

// Content size: the old Monitor's 488 x 360 frame less the decoration.
const W: u32 = 482;
const H: u32 = 332;
const TABS: [&[u8]; 4] = [b"System", b"Processor", b"Memory", b"Devices"];
const FACE: u32 = 0xedecea;
const FACE_DARK: u32 = 0xd6d4ce;
const PAPER: u32 = 0xffffff;
const INK: u32 = 0x2e3436;
const MUTED: u32 = 0x888a85;
const ACCENT: u32 = 0x3465a4;
const EDGE: u32 = 0xb8b6b0;
const LINE: u32 = 18;

fn tab(i: usize) -> (i32, i32, u32, u32) {
    (8 + i as i32 * 100, 6, 96, 24)
}

fn draw(cv: &mut syl::Canvas, cw: u32, ch: u32, current: usize, report: &[u8]) {
    cv.clear(FACE);
    for (i, label) in TABS.iter().enumerate() {
        let (x, y, w, h) = tab(i);
        let on = i == current;
        let (y, h) = if on { (y - 3, h + 5) } else { (y, h - 1) };
        cv.fill_rect(x, y, w, h, if on { FACE } else { FACE_DARK });
        cv.fill_rect(x, y, w, 1, 0xffffff);
        cv.fill_rect(x, y, 1, h, 0xffffff);
        cv.fill_rect(x + w as i32 - 1, y, 1, h, EDGE);
        let tw = syl::Canvas::text_width(label, 1) as i32;
        cv.text(x + (w as i32 - tw) / 2, 10, label, if on { INK } else { MUTED }, 1);
    }
    let (px, py, pw, ph) = (6i32, 31i32, cw.saturating_sub(12).max(40), ch.saturating_sub(37).max(40));
    cv.fill_rect(px, py, pw, ph, EDGE);
    cv.fill_rect(px + 1, py + 1, pw - 2, ph - 2, PAPER);
    let cols = ((pw - 20) / syl::FONT_W) as usize;
    let rows = ((ph - 12) / LINE) as usize;
    let mut row = 0;
    for line in report.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let (tone, text) = (line[0], &line[1..]);
        let color = match tone {
            b'A' => ACCENT,
            b'M' => MUTED,
            _ => INK,
        };
        // Long lines wrap at the panel's width.
        let mut rest = text;
        loop {
            if row >= rows {
                return;
            }
            let n = rest.len().min(cols.max(1));
            cv.text(px + 10, py + 6 + (row as u32 * LINE) as i32, &rest[..n], color, 1);
            row += 1;
            rest = &rest[n..];
            if rest.is_empty() {
                break;
            }
        }
    }
}

fn fetch(which: usize, buf: &mut [u8]) -> usize {
    let n = syl::syscall(1017, which as u64, buf.as_mut_ptr() as u64, buf.len() as u64);
    (n.max(0) as usize).min(buf.len())
}

fn main(_: syl::Args) -> i32 {
    let base = (syl::brk(0) + 15) & !15;
    let mut w = W;
    let mut h = H;
    let mut cap = (w * h) as u64;
    let end = base + cap * 4;
    if syl::brk(end) < end {
        eprintln!("monitor: out of memory");
        return 1;
    }
    let win = syl::win_create(w, h, b"System Monitor");
    if win < 0 {
        eprintln!("monitor: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    let mut current = 0;
    let mut report = [0u8; 2048];
    let mut ev = syl::Event::default();
    loop {
        let n = fetch(current, &mut report);
        let len = (w * h) as usize;
        // SAFETY: `base` has at least `cap * 4 >= len * 4` bytes from `brk`.
        let px = unsafe { core::slice::from_raw_parts_mut(base as *mut u32, len) };
        {
            let mut cv = syl::Canvas::new(px, w, h);
            draw(&mut cv, w, h, current, &report[..n]);
        }
        syl::win_blit_size(win, px, w, h);
        match syl::win_event_timeout(win, &mut ev, 2000) {
            2 => continue,
            r if r <= 0 => return 0,
            _ => {}
        }
        match ev.kind {
            syl::EV_RESIZE => {
                let nw = (ev.a.max(120) as u32).min(1024);
                let nh = (ev.b.max(100) as u32).min(768);
                let need = u64::from(nw) * u64::from(nh);
                if need <= cap || syl::brk(base + need * 4) >= base + need * 4 {
                    cap = cap.max(need);
                    w = nw;
                    h = nh;
                }
            }
            syl::EV_KEY => match ev.a {
                27 | 0x71 => return 0,
                0x13 => current = (current + TABS.len() - 1) % TABS.len(),
                0x14 | 9 => current = (current + 1) % TABS.len(),
                _ => {}
            },
            syl::EV_DOWN if ev.c == 1 => {
                if let Some(i) = (0..TABS.len()).find(|&i| {
                    let (x, y, tw, th) = tab(i);
                    ev.a >= x && ev.a < x + tw as i32 && ev.b >= y - 3 && ev.b < y + th as i32
                }) {
                    current = i;
                }
            }
            _ => {}
        }
    }
}
