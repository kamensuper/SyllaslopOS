//! upper: copy standard input to standard output in capitals, as it
//! arrives (a filter for trying pipes).
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

fn main(_: syl::Args) -> i32 {
    let mut buf = [0u8; 512];
    loop {
        let n = syl::read(0, &mut buf);
        if n <= 0 {
            return if n < 0 { 1 } else { 0 };
        }
        let data = &mut buf[..n as usize];
        data.make_ascii_uppercase();
        if !syl::write_all(1, data) {
            return 1;
        }
    }
}
