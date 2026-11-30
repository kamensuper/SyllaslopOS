#![allow(dead_code)]

mod arena;
mod bootinfo;
mod console;
mod desktop;
mod doom;
mod graphics;
mod input;
mod io;
mod paging;
mod rtc;
mod serial;
mod timer;

fn halt() -> ! {
    unreachable!("the host tests never halt the machine")
}
