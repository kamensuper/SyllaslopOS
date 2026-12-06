//! wc as a real program: lines, words and bytes of standard input.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(_: syl::Args) -> i32 {
    let (mut lines, mut words, mut bytes) = (0u64, 0u64, 0u64);
    let mut in_word = false;
    let mut buf = [0u8; 512];
    loop {
        let n = syl::read(0, &mut buf);
        if n <= 0 {
            break;
        }
        for &b in &buf[..n as usize] {
            bytes += 1;
            if b == b'\n' {
                lines += 1;
            }
            if b.is_ascii_whitespace() {
                in_word = false;
            } else if !in_word {
                in_word = true;
                words += 1;
            }
        }
    }
    println!("{lines:7} {words:7} {bytes:7}");
    0
}
