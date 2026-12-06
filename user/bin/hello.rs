//! The first SyllaslopOS program: says hello from ring 3.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let cs: u16;
    // SAFETY: reading CS has no side effects.
    unsafe { core::arch::asm!("mov {0:x}, cs", out(reg) cs) };
    println!("Hello from ring 3.");
    let mut cwd = [0u8; 160];
    let dir = syl::getcwd(&mut cwd).unwrap_or(b"?");
    println!("pid {}  cs {:#x} (CPL {})  cwd {}", syl::getpid(), cs, cs & 3, syl::text(dir));
    if args.len() > 1 {
        print!("args:");
        for a in args.iter().skip(1) {
            print!(" {}", syl::text(a));
        }
        println!();
    }
    0
}
