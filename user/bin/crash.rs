//! Crash on purpose, to show that a program's fault ends the program and
//! not SyllaslopOS. `crash [null|write|kernel|exec|ud|divide|halt|panic]`.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let how = args.get(1).unwrap_or(b"null");
    println!("crash: about to do something bad ({})...", syl::text(how));
    // SAFETY: none of this is safe; that is the point.
    unsafe {
        match how {
            b"win" => {
                // A program with a window faults: the window must go too.
                let w = syl::win_create(120, 60, b"crash");
                let px = [0x00cc0000u32; 120 * 60];
                if w >= 0 {
                    syl::win_blit(w as u64, &px);
                    syl::sleep_ms(500);
                }
                let v = core::ptr::read_volatile(core::ptr::null::<u64>());
                println!("read {v}?!");
            }
            b"null" => {
                let v = core::ptr::read_volatile(core::ptr::null::<u64>());
                println!("read {v}?!");
            }
            b"write" => {
                // Code pages are read-only.
                core::ptr::write_volatile(main as fn(syl::Args) -> i32 as usize as *mut u8, 0xcc);
            }
            b"kernel" => {
                // Kernel memory is out of reach.
                let v = core::ptr::read_volatile(0xffff_ffff_8010_0000 as *const u64);
                println!("read kernel memory {v:#x}?!");
            }
            b"exec" => {
                // The stack is not executable.
                let code = [0xc3u8; 4];
                let f: extern "C" fn() = core::mem::transmute(code.as_ptr());
                f();
            }
            b"ud" => core::arch::asm!("ud2"),
            b"divide" => {
                let zero = core::ptr::read_volatile(&0u64);
                core::arch::asm!("div {0}", in(reg) zero, inout("rax") 1u64 => _, inout("rdx") 0u64 => _);
            }
            b"halt" => core::arch::asm!("hlt"),
            b"panic" => panic!("crash was asked to panic"),
            _ => {
                eprintln!("crash: unknown way {}", syl::text(how));
                return 2;
            }
        }
    }
    println!("crash: ...and nothing happened?");
    1
}
