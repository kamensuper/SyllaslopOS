//! The first SyllaslopOS program: says hello from ring 3.
#![no_std]
#![no_main]

#[path = "../syl.rs"]
#[macro_use]
mod syl;

fn main(args: syl::Args) -> i32 {
    let cs: u16;
    // SAFETY: reading CS has no side effects.
    unsafe { core::arch::asm!("mov {0:x}, cs", out(reg) cs) };
    println!("Hello from ring 3!");
    println!("I am process {}, running at privilege level {} (cs = {:#x}).", syl::getpid(), cs & 3, cs);
    println!("My code is at {:#x}, my stack near {:#x}.", main as fn(syl::Args) -> i32 as usize, &cs as *const u16 as usize);
    let mut cwd = [0u8; 160];
    if let Some(dir) = syl::getcwd(&mut cwd) {
        println!("Working folder: {}", syl::text(dir));
    }
    if args.len() > 1 {
        print!("You said:");
        for a in args.iter().skip(1) {
            print!(" {}", syl::text(a));
        }
        println!();
    }
    0
}
