//! about: the About box as a ring-3 program. The emblem, the name, the
//! version (SYSINFO 4) and a few lines about the system; OK, Enter or
//! Escape closes it.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

// Content size: the old About's 420 x 290 frame less the decoration.
const W: u32 = 414;
const H: u32 = 262;
const FACE: u32 = 0xedecea;
const FACE_LOW: u32 = 0xdcdad5;
const INK: u32 = 0x2e3436;
const MUTED: u32 = 0x6f716c;
const ACCENT: u32 = 0x3465a4;
const EDGE: u32 = 0xb8b6b0;
const LINES: [&[u8]; 4] = [
    b"A windowed desktop for SyllaslopOS, after",
    b"Syllable, AtheOS and BeOS. Written in Rust;",
    b"its apps are ring-3 programs, one process each.",
    b"Glyphs from DejaVu Sans Mono.",
];

fn ok() -> (i32, i32, u32, u32) {
    (W as i32 - 96, H as i32 - 38, 84, 28)
}

fn draw(cv: &mut syl::Canvas, version: &[u8]) {
    cv.clear(FACE);
    // The emblem: two smooth discs.
    cv.disk(56.0, 50.0, 26.0, 0x729fcf, 0x204a87);
    cv.disk(56.0, 50.0, 13.0, 0xfce94f, 0xedd400);
    cv.text(112, 14, b"Syllaslop", INK, 2);
    cv.text(114, 54, b"Desktop Edition", ACCENT, 1);
    cv.fill_rect(12, 86, W - 24, 1, EDGE);
    cv.fill_rect(12, 87, W - 24, 1, 0xffffff);
    cv.text(20, 98, version, INK, 1);
    for (i, line) in LINES.iter().enumerate() {
        cv.text(20, 118 + i as i32 * 20, line, MUTED, 1);
    }
    let (x, y, w, h) = ok();
    cv.fill_rect(x, y, w, h, EDGE);
    cv.fill_rect(x + 1, y + 1, w - 2, h - 2, FACE_LOW);
    let tw = syl::Canvas::text_width(b"OK", 1) as i32;
    cv.text(x + (w as i32 - tw) / 2, y + 7, b"OK", INK, 1);
}

fn main(_: syl::Args) -> i32 {
    let base = (syl::brk(0) + 15) & !15;
    let end = base + (W * H * 4) as u64;
    if syl::brk(end) < end {
        eprintln!("about: out of memory");
        return 1;
    }
    // SAFETY: fresh heap used only through this slice.
    let px = unsafe { core::slice::from_raw_parts_mut(base as *mut u32, (W * H) as usize) };
    let mut raw = [0u8; 128];
    let n = (syl::syscall(1017, 4, raw.as_mut_ptr() as u64, raw.len() as u64).max(0) as usize).min(raw.len());
    let line = raw[..n].split(|&b| b == b'\n').next().unwrap_or(b"");
    let version = if line.len() > 1 { &line[1..] } else { &b"Syllaslop Desktop"[..] };
    let win = syl::win_create(W, H, b"About Syllaslop");
    if win < 0 {
        eprintln!("about: {}", syl::error(win));
        return 1;
    }
    let win = win as u64;
    {
        let mut cv = syl::Canvas::new(&mut px[..], W, H);
        draw(&mut cv, version);
    }
    let mut ev = syl::Event::default();
    loop {
        syl::win_blit(win, &px[..]);
        if syl::win_event(win, &mut ev) <= 0 {
            return 0;
        }
        match ev.kind {
            syl::EV_KEY if matches!(ev.a, 13 | 27) => return 0,
            syl::EV_DOWN if ev.c == 1 => {
                let (x, y, w, h) = ok();
                if ev.a >= x && ev.a < x + w as i32 && ev.b >= y && ev.b < y + h as i32 {
                    return 0;
                }
            }
            _ => {}
        }
    }
}
