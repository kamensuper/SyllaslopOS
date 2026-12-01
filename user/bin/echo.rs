//! echo as a real program.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

fn main(args: syl::Args) -> i32 {
    for (i, a) in args.iter().skip(1).enumerate() {
        if i > 0 {
            syl::write_all(1, b" ");
        }
        syl::write_all(1, a);
    }
    syl::write_all(1, b"\n");
    0
}
