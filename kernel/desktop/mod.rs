//! Syllaslop Desktop: a small windowed environment in the spirit of
//! Syllable Desktop.
//!
//! As in Syllable, one display server (the appserver, `server.rs`) owns the
//! screen and every window. It keeps the window stack, focus and damage and
//! delivers typed messages to programs. Window frames come from a swappable
//! decorator, the Dock along the top edge launches programs and lists open
//! windows, and the text console runs as an ordinary program inside the
//! desktop. Everything here is bounded: no heap, one window per program.
mod accessories;
mod apps;
mod browser;
mod media;
mod customize;
mod datetime;
pub mod prefs;
mod canvas;
mod decorator;
mod dock;
mod icons;
mod server;
mod theme;
mod photo;
mod sans;
pub mod viewer;

use core::fmt::Write;

use apps::Program;
use server::{Effects, Server};

use crate::arena::Arena;
use crate::bootinfo::{BootInfo, MAPPED_RAM};
use crate::doom::{Controls, Game};
use crate::timer::Clock;
use crate::console::{self, Change, Services, Tone, View};
use crate::graphics::Framebuffer;
use crate::input::{Event, Keyboard, SerialKeys};
use crate::rtc;
use crate::serial::Com1;

/// Input events handled before each repaint, so pointer motion coalesces.
const BATCH: usize = 128;
/// Idle loop iterations between clock reads.
const CLOCK_PERIOD: u32 = 2048;

pub fn run(
    mut serial: Com1,
    mut keyboard: Keyboard,
    mut frame: Framebuffer,
    boot: Option<&BootInfo<'static>>,
) -> ! {
    let pointer = keyboard.enable_mouse();
    let video = frame.video();
    let mut services = Services::collect(boot, Some(video), true);
    let mut desk = Server::new(frame.bounds(), pointer);
    // SAFETY: CPL0, interrupts masked; nothing else uses the PIT or port 0x61.
    let clock = unsafe { Clock::calibrate() };
    init_ram(boot);
    let game = load_doom(boot);
    match &game {
        Ok(_) => serial.write(b"SYLLASLOPOS: doom ready\r\n"),
        Err(problem) => {
            let _ = write!(serial, "SYLLASLOPOS: doom unavailable: {problem}\r\n");
        }
    }
    let _ = write!(serial, "SYLLASLOPOS: ram arena {} KiB free\r\n", crate::arena::ram().remaining() / 1024);
    desk.attach_doom(game);
    // Draw each update off screen and copy only finished areas to the
    // display, so a dragged window never shows the wallpaper under it.
    let mut back = crate::arena::ram()
        .slice::<u64>(frame.shadow_bytes().div_ceil(8))
        .and_then(|words| {
            let len = words.len() * 8;
            // SAFETY: the arena hands out these words for good; viewing them
            // as bytes keeps their size and 8-byte alignment.
            let bytes = unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), len) };
            frame.shadow(bytes)
        });
    let _ = write!(serial, "SYLLASLOPOS: desktop {}\r\n", if back.is_some() { "double-buffered" } else { "draws directly" });
    desk.open(Program::Terminal, &services);
    let terminal = desk.terminal_mut();
    terminal.log(
        Tone::Text,
        format_args!("SyllaslopOS {} (slc). Type 'help' for a list of commands.", console::VERSION),
    );
    desk.tick(crate::time::now());
    desk.invalidate();
    draw(&mut desk, &mut frame, back.as_mut());
    services.initial_bytes = frame.bytes_written();
    services.frame_bytes = services.initial_bytes;
    services.last_draw_bytes = services.initial_bytes;
    let _ = write!(
        serial,
        "SLC DESKTOP READY {}x{}x{} pointer {}\r\n",
        video.width,
        video.height,
        video.bpp,
        if pointer { "ps2" } else { "none" }
    );
    console::serial_prompt(&mut serial, desk.terminal());

    // Programs started here run alongside the desktop.
    crate::user::set_async();
    let mut serial_keys = SerialKeys::default();
    let mut ticks = 0u32;
    loop {
        let mut busy = false;
        let mut pending: Option<crate::input::Motion> = None;
        for _ in 0..BATCH {
            let Some(event) = keyboard.poll_event() else {
                break;
            };
            busy = true;
            match event {
                Event::Pointer(motion) => {
                    if let Some(prev) = pending.as_mut() {
                        if prev.buttons == motion.buttons && prev.wheel == 0 && motion.wheel == 0 {
                            prev.dx = prev.dx.saturating_add(motion.dx);
                            prev.dy = prev.dy.saturating_add(motion.dy);
                            continue;
                        }
                        let flush = *prev;
                        *prev = motion;
                        let effects = desk.motion(flush, &services);
                        settle(&mut serial, &mut keyboard, &mut desk, effects, false);
                    } else {
                        pending = Some(motion);
                    }
                }
                Event::Key(key) => {
                    if let Some(motion) = pending.take() {
                        let effects = desk.motion(motion, &services);
                        settle(&mut serial, &mut keyboard, &mut desk, effects, false);
                    }
                    let effects = desk.key(key, &services);
                    settle(&mut serial, &mut keyboard, &mut desk, effects, false);
                }
            }
        }
        if let Some(motion) = pending.take() {
            let effects = desk.motion(motion, &services);
            settle(&mut serial, &mut keyboard, &mut desk, effects, false);
        }
        if let Some(key) = serial.read().and_then(|byte| serial_keys.feed(byte)) {
            busy = true;
            let effects = desk.serial_key(key, &services);
            settle(&mut serial, &mut keyboard, &mut desk, effects, true);
        }
        if desk.doom_visible() {
            if let Some(map) = desk.animate(clock.now_ms(), controls(&keyboard)) {
                let name = core::str::from_utf8(&map).unwrap_or("?");
                let _ = write!(serial, "\r\x1b[2KSLC DESKTOP doom {name}\r\n");
            }
        }
        let mut program_fx = Effects::default();
        let terminal_changed = desk.pump_programs(&services, &mut program_fx);
        if program_fx.notice.is_some() {
            settle(&mut serial, &mut keyboard, &mut desk, program_fx, false);
        }
        if terminal_changed {
            // Program output reaches COM1 like command output.
            let terminal = desk.terminal();
            console::report(&mut serial, terminal);
            if terminal.fg.is_none() {
                console::serial_prompt(&mut serial, terminal);
            }
        }
        desk.pump_media();
        desk.pump_browser();
        if let Some((result, waiters)) = crate::time::pump() {
            if desk.time_synced(result, waiters) {
                let terminal = desk.terminal();
                console::report(&mut serial, terminal);
                if terminal.fg.is_none() {
                    console::serial_prompt(&mut serial, terminal);
                }
            }
        }
        match crate::time::take_report() {
            Some(Ok(moved)) => {
                let _ = write!(serial, "\r\x1b[2KSLC DESKTOP time synced {moved:+} s\r\n");
            }
            Some(Err(problem)) => {
                let _ = write!(serial, "\r\x1b[2KSLC DESKTOP time not synced: {problem}\r\n");
            }
            None => {}
        }
        if let Some((line, n)) = desk.take_wander_report() {
            serial.write(b"\r\x1b[2KSLC DESKTOP wander ");
            serial.write(&line[..n]);
            serial.write(b"\r\n");
        }
        desk.blink(clock.now_ms());
        ticks = ticks.wrapping_add(1);
        if ticks % CLOCK_PERIOD == 0 {
            desk.tick(crate::time::now());
        }
        if desk.has_damage() {
            let before = frame.bytes_written();
            draw(&mut desk, &mut frame, back.as_mut());
            services.frame_bytes = frame.bytes_written();
            services.last_draw_bytes = services.frame_bytes - before;
        }
        if !busy {
            core::hint::spin_loop();
        }
    }
}

/// Repaint the damaged areas: off screen, then onto the display, when
/// there is a back buffer; straight onto the display otherwise.
fn draw(desk: &mut Server, frame: &mut Framebuffer, back: Option<&mut Framebuffer>) {
    match back {
        Some(back) => {
            let painted = desk.repaint(back);
            for &rect in painted.rects() {
                frame.present(back, rect);
            }
        }
        None => {
            desk.repaint(frame);
        }
    }
    frame.flush();
}

/// Give the kernel's arena the largest stretch of free RAM above the
/// kernel image, the WAD module and the boot information.
fn init_ram(boot: Option<&BootInfo<'static>>) {
    const ALIGN: u64 = 2 << 20;
    extern "C" {
        static __kernel_end: u8;
    }
    let Some(boot) = boot else { return };
    // SAFETY: only the symbol's address is taken; the linker defines it.
    let kernel_end = unsafe { core::ptr::addr_of!(__kernel_end) as u64 } - crate::paging::KERNEL_BASE;
    let module_end = boot.module("doom").map_or(0, |m| m.end);
    let floor = kernel_end.max(module_end).max(boot.end()).max(ALIGN).div_ceil(ALIGN) * ALIGN;
    if let Some((start, end)) = boot.free_span(floor, MAPPED_RAM) {
        // SAFETY: the span is usable RAM inside the identity map, above the
        // kernel image, the module and the boot information; nothing else
        // in the kernel allocates physical memory, and this runs once.
        unsafe { crate::arena::init_ram(start as usize, end as usize) };
    }
}

/// Find the WAD GRUB loaded as the `doom` module and build the game's
/// tables in the kernel's arena.
fn load_doom(boot: Option<&BootInfo<'static>>) -> Result<Game, &'static str> {
    const ALIGN: u64 = 2 << 20;
    let boot = boot.ok_or("there is no boot information")?;
    let module = boot
        .module("doom")
        .ok_or("GRUB loaded no WAD (expected /boot/doom.wad).")?;
    if module.start < ALIGN {
        return Err("the WAD overlaps the kernel");
    }
    if crate::arena::ram().remaining() == 0 {
        return Err("there is no free memory above the WAD");
    }
    // SAFETY: GRUB loaded the module into RAM inside the identity-mapped
    // window and nothing writes it; it stays for the kernel's lifetime.
    let data = unsafe {
        core::slice::from_raw_parts(module.start as *const u8, (module.end - module.start) as usize)
    };
    Game::new(data, crate::arena::ram())
}

/// The keys DOOM reads as held: arrows or WASD move, Alt or , and .
/// strafe, Ctrl fires, Space or E opens doors, Shift runs.
fn controls(keys: &Keyboard) -> Controls {
    let held = |code: u16| i32::from(keys.held(code));
    let (up, down) = (held(0x148) | held(0x11), held(0x150) | held(0x1f));
    let (left, right) = (held(0x14b), held(0x14d));
    let strafing = keys.held(0x38) || keys.held(0x138);
    let sideways = held(0x20) - held(0x1e) + held(0x34) - held(0x33);
    Controls {
        forward: up - down,
        strafe: sideways + if strafing { right - left } else { 0 },
        turn: if strafing { 0 } else { left - right },
        run: keys.held(0x2a) || keys.held(0x36),
        fire: keys.held(0x1d) || keys.held(0x11d),
        use_: keys.held(0x39) || keys.held(0x12),
    }
}

/// Carry out what the appserver could not do itself: COM1 mirroring of the
/// Terminal, window event lines, and power requests.
fn settle(
    serial: &mut Com1,
    keyboard: &mut Keyboard,
    desk: &mut Server,
    effects: Effects,
    from_serial: bool,
) {
    if let Some(notice) = effects.notice {
        let _ = write!(serial, "\r\x1b[2KSLC DESKTOP {notice}\r\n");
        if effects.terminal.is_none() {
            console::serial_prompt(serial, desk.terminal());
        }
    }
    if let Some(change) = effects.terminal {
        let terminal = desk.terminal();
        match change {
            Change::Report | Change::Full | Change::Halt | Change::Reboot => {
                console::report(serial, terminal);
                console::serial_prompt(serial, terminal);
            }
            Change::Panel if from_serial => {
                if terminal.view != View::Activity {
                    console::report(serial, terminal);
                }
                console::serial_prompt(serial, terminal);
            }
            Change::Prompt if from_serial => console::serial_prompt(serial, terminal),
            _ => {}
        }
    }
    if effects.halt || effects.terminal == Some(Change::Halt) {
        serial.write(b"\r\nSLC DESKTOP halt\r\n");
        crate::halt();
    }
    if effects.reboot || effects.terminal == Some(Change::Reboot) {
        if keyboard.reset_machine() {
            crate::halt();
        }
        desk.terminal_mut().log(
            Tone::Error,
            format_args!("The i8042 controller rejected the reset request."),
        );
        console::report(serial, desk.terminal());
        console::serial_prompt(serial, desk.terminal());
    }
}
