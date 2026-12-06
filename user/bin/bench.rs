//! bench: what system calls cost, in time-stamp counter cycles.
//!
//! `bench` times getpid (served where the program runs), a bad seek (on
//! another CPU, served by CPU 0) and 1,000 TIME calls. `bench frame` also
//! times one whole frame sent to the display a row at a time with FB_BLIT:
//! the two figures the display plan asks for before a compositor leaves
//! the kernel. The frame draws over whatever the screen shows; the desktop
//! repaints an area only when it next changes.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

const TIME_CALLS: u64 = 1_000;
/// The most pixels the kernel copies for one FB_BLIT.
const SPAN: usize = 2048;
/// The frame's colour, 0x00RRGGBB; the desktop theme does not use it, so
/// a screenshot shows where the frame landed.
const INK: u32 = 0x0033_6699;

fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: rdtsc is allowed in ring 3 here.
    unsafe { core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    (u64::from(hi) << 32) | u64::from(lo)
}

/// What `work` took: cycles, and milliseconds by the kernel's clock (0
/// where the kernel has no millisecond clock).
fn lap(work: impl FnOnce()) -> (u64, u64) {
    let ms = syl::now_ms();
    let t = cycles();
    work();
    let spent = cycles() - t;
    (spent, syl::now_ms().saturating_sub(ms))
}

fn calls() {
    const N: u64 = 10_000;
    let t = cycles();
    for _ in 0..N {
        syl::getpid();
    }
    let local = (cycles() - t) / N;
    let t = cycles();
    for _ in 0..N / 10 {
        syl::seek(99, 0, 0);
    }
    let other = (cycles() - t) / (N / 10);
    println!("getpid {local} cycles/call, seek {other} cycles/call");
}

fn time() {
    let (spent, ms) = lap(|| {
        for _ in 0..TIME_CALLS {
            syl::time();
        }
    });
    println!("bench time: {TIME_CALLS} calls, {spent} cycles, {} cycles/call, {ms} ms", spent / TIME_CALLS);
}

/// Every row of the display, each the display's width, one FB_BLIT a row.
fn frame() -> i32 {
    let Some((width, height, _, _)) = syl::fb_info() else {
        eprintln!("bench frame: no framebuffer");
        return 1;
    };
    let row = [INK; SPAN];
    let span = &row[..(width as usize).min(SPAN)];
    let mut refused = None;
    let (spent, ms) = lap(|| {
        for y in 0..height {
            let sent = syl::fb_blit_row(0, y, span);
            if sent != span.len() as i64 {
                refused = Some((y, sent));
                break;
            }
        }
    });
    if let Some((y, sent)) = refused {
        eprintln!("bench frame: row {y} of {height} returned {sent}");
        return 1;
    }
    let per_row = spent / u64::from(height.max(1));
    println!("bench frame: {height} rows of {} px, {spent} cycles, {per_row} cycles/row, {ms} ms", span.len());
    0
}

fn main(args: syl::Args) -> i32 {
    let with_frame = match args.get(1) {
        None => false,
        Some(b"frame") => true,
        Some(_) => {
            eprintln!("usage: bench [frame]");
            return 2;
        }
    };
    calls();
    time();
    if with_frame { frame() } else { 0 }
}
