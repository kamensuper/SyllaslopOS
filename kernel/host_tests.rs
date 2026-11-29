#![allow(dead_code)]

mod bootinfo;
mod console;
mod desktop;
mod graphics;
mod input;
mod io;
mod paging;
mod rtc;
mod serial;

fn halt() -> ! {
    unreachable!("the host tests never halt the machine")
}
