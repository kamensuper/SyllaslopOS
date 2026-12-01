#![allow(dead_code)]

mod arena;
mod audio;
mod bootinfo;
mod clipboard;
mod codec;
mod crypto;
mod console;
mod desktop;
mod doom;
mod graphics;
mod input;
mod io;
mod net;
mod paging;
mod rtc;
mod time;
mod user;
mod serial;
mod smp;
mod storage;
mod timer;
mod web;

fn halt() -> ! {
    unreachable!("the host tests never halt the machine")
}
