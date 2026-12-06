//! Read lines from the Terminal and echo them back with a count, until
//! Ctrl+D: shows input reaching a running program.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(_: syl::Args) -> i32 {
    let mut buf = [0u8; 256];
    let mut lines = 0;
    loop {
        let n = syl::read(0, &mut buf);
        if n <= 0 {
            break;
        }
        for line in buf[..n as usize].split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            lines += 1;
            println!("{lines}: {}", syl::text(line));
        }
    }
    println!("{lines} lines");
    0
}
