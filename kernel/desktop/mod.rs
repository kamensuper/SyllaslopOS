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
mod canvas;
mod decorator;
mod dock;
mod icons;
mod server;

use core::fmt::Write;

use apps::Program;
use server::{Effects, Server};

use crate::bootinfo::BootInfo;
use crate::console::{self, Change, Services, Tone, View};
use crate::graphics::Framebuffer;
use crate::input::{Event, Keyboard, SerialKeys};
use crate::rtc;
use crate::serial::Com1;

/// Input events handled before each repaint, so pointer motion coalesces.
const BATCH: usize = 32;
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
    desk.open(Program::Terminal, &services);
    let terminal = desk.terminal_mut();
    terminal.log(
        Tone::Accent,
        format_args!("Syllaslop Desktop with slc {}", console::VERSION),
    );
    terminal.log(
        Tone::Muted,
        format_args!("Type help for commands. Ctrl+Esc opens the launcher."),
    );
    desk.tick(rtc::now());
    desk.invalidate();
    desk.repaint(&mut frame);
    frame.flush();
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

    let mut serial_keys = SerialKeys::default();
    let mut ticks = 0u32;
    loop {
        let mut busy = false;
        for _ in 0..BATCH {
            let Some(event) = keyboard.poll_event() else {
                break;
            };
            busy = true;
            let effects = match event {
                Event::Key(key) => desk.key(key, &services),
                Event::Pointer(motion) => desk.motion(motion, &services),
            };
            settle(&mut serial, &mut keyboard, &mut desk, effects, false);
        }
        if let Some(key) = serial.read().and_then(|byte| serial_keys.feed(byte)) {
            busy = true;
            let effects = desk.serial_key(key, &services);
            settle(&mut serial, &mut keyboard, &mut desk, effects, true);
        }
        ticks = ticks.wrapping_add(1);
        if ticks % CLOCK_PERIOD == 0 {
            desk.tick(rtc::now());
        }
        if desk.has_damage() {
            let before = frame.bytes_written();
            desk.repaint(&mut frame);
            frame.flush();
            services.frame_bytes = frame.bytes_written();
            services.last_draw_bytes = services.frame_bytes - before;
        }
        if !busy {
            core::hint::spin_loop();
        }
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
