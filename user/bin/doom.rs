//! doom: ring-3 DOOM (/bin/doom). Loads Freedoom WAD from /Games/doom.wad or
//! the GRUB multiboot2 "doom" module via nr::BOOT_MOD, runs the full software
//! renderer in ring 3, and blits 2x (or dynamically resized) to its window.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

#[path = "../arena.rs"]
mod arena;

#[path = "../doom/mod.rs"]
mod doom;

const W: u32 = 640;
const H: u32 = 400;
const DOOM_W: usize = 320;
const DOOM_H: usize = 200;
const ARENA_BYTES: usize = 12 << 20; // 12 MiB bump arena for level/sprites/textures

fn alloc_region(bytes: usize) -> Option<&'static mut [u8]> {
    let base = syl::brk(0);
    let aligned = (base + 15) & !15;
    let end = aligned.checked_add(bytes as u64)?;
    if syl::brk(end) < end {
        return None;
    }
    // SAFETY: kernel mapped [base, end) writable for this process.
    Some(unsafe { core::slice::from_raw_parts_mut(aligned as *mut u8, bytes) })
}

fn load_wad() -> Option<&'static [u8]> {
    // 1. Try multiboot2 module "doom" (/boot/doom.wad)
    let sz = syl::boot_mod_size(b"doom");
    if sz > 1024 {
        let total = sz as usize;
        let buf = alloc_region(total)?;
        let mut off = 0usize;
        while off < total {
            let chunk = (total - off).min(512 * 1024);
            let n = syl::boot_mod_read(b"doom", off as u64, &mut buf[off..off + chunk]);
            if n <= 0 {
                return None;
            }
            off += n as usize;
        }
        return Some(buf);
    }
    // 2. Fallback: /Games/doom.wad on disk
    let fd = syl::open(b"/Games/doom.wad");
    if fd >= 0 {
        let cap = 32 << 20;
        let buf = alloc_region(cap)?;
        let mut off = 0usize;
        while off < cap {
            let n = syl::read(fd as u64, &mut buf[off..(off + 65536).min(cap)]);
            if n <= 0 { break; }
            off += n as usize;
        }
        let _ = syl::close(fd as u64);
        if off > 1024 {
            return Some(&buf[..off]);
        }
    }
    None
}

fn blit_doom(win: &mut syl::Window, src: &[u8], pal: &[u8]) {
    let mut lut = [0u32; 256];
    for i in 0..256 {
        let o = i * 3;
        if o + 2 < pal.len() {
            lut[i] = ((pal[o] as u32) << 16) | ((pal[o + 1] as u32) << 8) | (pal[o + 2] as u32);
        }
    }
    let (dw, dh) = (win.w as usize, win.h as usize);
    let dst = win.pixels();
    if dw == DOOM_W * 2 && dh == DOOM_H * 2 {
        // Fast exact 2x upscale path (640x400)
        for y in 0..DOOM_H {
            let srow = &src[y * DOOM_W..(y + 1) * DOOM_W];
            let d0 = (y * 2) * dw;
            let d1 = d0 + dw;
            for x in 0..DOOM_W {
                let c = lut[srow[x] as usize];
                dst[d0 + x * 2] = c;
                dst[d0 + x * 2 + 1] = c;
                dst[d1 + x * 2] = c;
                dst[d1 + x * 2 + 1] = c;
            }
        }
    } else {
        // Arbitrary nearest-neighbor scale for dynamic EV_RESIZE
        for y in 0..dh {
            let sy = (y * DOOM_H) / dh.max(1);
            let srow = &src[sy * DOOM_W..(sy + 1) * DOOM_W];
            let drow = &mut dst[y * dw..(y + 1) * dw];
            for x in 0..dw {
                let sx = (x * DOOM_W) / dw.max(1);
                drow[x] = lut[srow[sx] as usize];
            }
        }
    }
}

fn main(_args: syl::Args) -> i32 {
    let mut win = match syl::Window::open(W, H, b"DOOM") {
        Ok(w) => w,
        Err(_) => return 1,
    };

    {
        let mut cv = win.canvas();
        cv.clear(0x0d0d13);
        cv.text(20, 20, b"Loading DOOM WAD in ring 3...", 0xb4a0ff, 1);
    }
    win.present();

    let Some(wad) = load_wad() else {
        {
            let mut cv = win.canvas();
            cv.clear(0x0d0d13);
            cv.text(20, 20, b"No WAD found (boot module 'doom' or /Games/doom.wad).", 0xfda4af, 1);
            cv.text(20, 44, b"Press Esc or q to close.", 0x8b88a2, 1);
        }
        win.present();
        let mut ev = syl::Event::default();
        while syl::win_event(win.id, &mut ev) == 1 {
            if ev.kind == syl::EV_KEY && (ev.a == 0x1b || ev.a == 0x71) {
                break;
            }
        }
        return 1;
    };

    let Some(mem) = alloc_region(ARENA_BYTES) else {
        return 1;
    };
    let base = mem.as_mut_ptr() as usize;
    let mut ar = unsafe { arena::Arena::new(base, base + mem.len()) };
    let mut game = match doom::Game::new(wad, &mut ar) {
        Ok(g) => g,
        Err(msg) => {
            {
                let mut cv = win.canvas();
                cv.clear(0x0d0d13);
                cv.text(20, 20, msg.as_bytes(), 0xfda4af, 1);
            }
            win.present();
            let mut ev = syl::Event::default();
            while syl::win_event(win.id, &mut ev) == 1 {
                if ev.kind == syl::EV_KEY && (ev.a == 0x1b || ev.a == 0x71) {
                    break;
                }
            }
            return 1;
        }
    };

    let mut ev = syl::Event::default();
    let mut fwd_until = 0u64;
    let mut back_until = 0u64;
    let mut left_until = 0u64;
    let mut right_until = 0u64;
    let mut sl_until = 0u64;
    let mut sr_until = 0u64;
    let mut fire_until = 0u64;
    let mut use_until = 0u64;

    loop {
        let now = syl::now_ms();
        let ctrl = doom::Controls {
            forward: i32::from(now < fwd_until) - i32::from(now < back_until),
            strafe: i32::from(now < sr_until) - i32::from(now < sl_until),
            turn: i32::from(now < left_until) - i32::from(now < right_until),
            run: true,
            fire: now < fire_until,
            use_: now < use_until,
        };
        if game.advance(now, ctrl, true) {
            blit_doom(&mut win, game.pixels(), game.palette());
            win.present();
        }

        let r = syl::win_event_timeout(win.id, &mut ev, 24);
        if r == 0 {
            break;
        }
        if r == 1 {
            let t = syl::now_ms() + 180;
            match ev.kind {
                syl::EV_RESIZE => {
                    win.resize(ev.a as u32, ev.b as u32, 320, 200);
                    blit_doom(&mut win, game.pixels(), game.palette());
                    win.present();
                }
                syl::EV_DOWN => {
                    fire_until = t;
                }
                syl::EV_KEY => match ev.a {
                    0x0d | 0x0a => game.key(doom::Key::Enter),
                    0x1b => game.key(doom::Key::Escape),
                    0x09 => game.key(doom::Key::Tab),
                    0x101 => { fwd_until = t; game.key(doom::Key::Up); }
                    0x102 => { back_until = t; game.key(doom::Key::Down); }
                    0x103 => { left_until = t; game.key(doom::Key::Left); }
                    0x104 => { right_until = t; game.key(doom::Key::Right); }
                    0x77 | 0x57 => { fwd_until = t; game.key(doom::Key::Up); }     // w/W
                    0x73 | 0x53 => { back_until = t; game.key(doom::Key::Down); }  // s/S
                    0x61 | 0x41 => sl_until = t,                                    // a/A
                    0x64 | 0x44 => sr_until = t,                                    // d/D
                    0x20 | 0x65 | 0x45 => use_until = t,                            // Space / e
                    0x66 | 0x46 => fire_until = t,                                  // f/F fire
                    c if (0x20..=0x7e).contains(&c) => game.key(doom::Key::Char(c as u8)),
                    _ => {}
                },
                _ => {}
            }
        }
    }
    0
}
