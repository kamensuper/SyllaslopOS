#![allow(dead_code)]

mod arena;
mod audio;
mod bootinfo;
mod clipboard;
mod codec;
mod crypto;
mod console;
mod desktop;
mod graphics;
mod input;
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

fn halt() -> ! {
    unreachable!("the host tests never halt the machine")
}
