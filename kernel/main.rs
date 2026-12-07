#![no_std]
#![no_main]

mod arena;
mod audio;
mod bootinfo;
mod clipboard;
mod codec;
mod crypto;
mod console;
mod crash;
mod desktop;
mod graphics;
mod input;
mod interrupts;
mod io;
mod mmio;
mod net;
mod paging;
mod path;
mod rtc;
mod time;
mod user;
mod serial;
mod smp;
mod storage;
mod timer;

use core::arch::asm;
use core::fmt::Write;
use core::panic::PanicInfo;
use core::ptr::addr_of;
use serial::Com1;

const MULTIBOOT2_MAGIC: u32 = 0x36d7_6289;

extern "C" {
    static __stack_bottom: u8;
    static __stack_top: u8;
}

#[no_mangle]
pub extern "C" fn kernel_main(magic: u32, info_phys: u64) -> ! {
    // SAFETY: entry runs at CPL0 with interrupts masked. This boot path
    // targets the PC machine's legacy COM1 UART.
    let mut serial = unsafe { Com1::init() };
    if magic != MULTIBOOT2_MAGIC || info_phys == 0 || info_phys & 7 != 0 {
        serial.write(b"SYLLASLOPOS: invalid multiboot2 handoff\r\n");
        halt();
    }

    let stack: usize;
    // SAFETY: this instruction only observes the current stack pointer.
    unsafe { asm!("mov {}, rsp", out(reg) stack, options(nomem, nostack, preserves_flags)) };
    let stack_range = addr_of!(__stack_bottom) as usize..addr_of!(__stack_top) as usize;
    if !stack_range.contains(&stack) {
        serial.write(b"SYLLASLOPOS: invalid kernel stack\r\n");
        halt();
    }

    serial.write(b"SYLLASLOPOS: x86_64 kernel entry ok\r\n");
    // SAFETY: single boot CPU at CPL0, interrupts masked, higher half mapped.
    unsafe { interrupts::install() };
    // SAFETY: as above, with the IDT live so a mistake here is reported.
    let guards = unsafe { paging::protect(info_phys) };
    crash::set_guards(guards);
    let _ = write!(
        serial,
        "SYLLASLOPOS: exceptions armed, null guard below {:#x}, stack guard at {:#x}\r\n",
        guards.null_end, guards.stack_guard
    );

    // SAFETY: the magic and entry stack were checked, GRUB handed off this
    // immutable physical blob, and the identity map above the null guard is
    // still live.
    let boot = unsafe { bootinfo::BootInfo::read(info_phys) };
    // The other CPUs come up and park (docs/smp.md). Their trampoline
    // page must not hold the boot information.
    if !(0x7_0000..0x7_1000).contains(&(info_phys & !0xfff)) {
        smp::start(boot.as_ref(), &mut serial);
    }
    let framebuffer = boot
        .as_ref()
        .filter(|info| !info.serial_only())
        .and_then(|info| {
            // SAFETY: single boot CPU, framebuffer unclaimed, no interrupts.
            unsafe { graphics::Framebuffer::attach(info) }
        });
    if let Some(frame) = framebuffer.as_ref() {
        let video = frame.video();
        let _ = write!(
            serial,
            "SYLLASLOPOS: framebuffer {}x{}x{} {}\r\n",
            video.width,
            video.height,
            video.bpp,
            frame.caching().label()
        );
    }
    // SAFETY: the legacy PC i8042 ports are unclaimed and IRQs are masked.
    let keyboard = unsafe { input::Keyboard::init() };
    // The millisecond clock and the RAM arena belong to the kernel, not to
    // the desktop: programs need both whichever front end starts. This
    // stays after `smp::start`, whose bring-up delays ran uncalibrated
    // before too.
    // SAFETY: CPL0, interrupts masked, called once; nothing else uses PIT
    // channel 2 or port 0x61.
    unsafe { timer::Clock::calibrate() };
    if let Some(info) = boot {
        bootinfo::register(info);
        init_ram(&info);
    }
    let _ = write!(serial, "SYLLASLOPOS: ram arena {} KiB free\r\n", arena::ram().remaining() / 1024);
    let wants_desktop = boot.as_ref().is_some_and(|info| info.desktop());
    match (wants_desktop, framebuffer, keyboard) {
        (true, Some(frame), Some(keys)) => desktop::run(serial, keys, frame, boot.as_ref()),
        (wanted, framebuffer, keyboard) => {
            if wanted {
                serial.write(b"SYLLASLOPOS: the desktop needs a framebuffer and an i8042 keyboard\r\n");
            }
            console::run(serial, keyboard, framebuffer, boot.as_ref())
        }
    }
}

/// Give the kernel's arena the largest stretch of free RAM above the
/// kernel image, the boot modules and the boot information.
fn init_ram(boot: &bootinfo::BootInfo<'static>) {
    extern "C" {
        static __kernel_end: u8;
    }
    // Only the symbol's address is taken; the linker defines it.
    let kernel_end = addr_of!(__kernel_end) as u64 - paging::KERNEL_BASE;
    if let Some((start, end)) = boot.arena_span(kernel_end) {
        // SAFETY: the span is usable RAM inside the identity map, above the
        // kernel image, the modules and the boot information; nothing else
        // in the kernel allocates physical memory, and this runs once,
        // before anything allocates.
        unsafe { arena::init_ram(start as usize, end as usize) };
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    crash::panic(info)
}

fn halt() -> ! {
    loop {
        // SAFETY: the boot CPU remains at CPL0 with maskable interrupts off.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}
