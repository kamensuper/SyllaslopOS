//! bench: cycles per system call - getpid (served where the program
//! runs) and a bad seek (on another CPU, served by CPU 0).
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn cycles() -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: rdtsc is allowed in ring 3 here.
    unsafe { core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack)) };
    (u64::from(hi) << 32) | u64::from(lo)
}

fn main(_: syl::Args) -> i32 {
    const N: u64 = 10_000;
    let t = cycles();
    for _ in 0..N {
        syl::getpid();
    }
    let local = (cycles() - t) / N;
    let t = cycles();
    for _ in 0..N / 10 {
        syl::seek(99, 0, 0);
    }
    let other = (cycles() - t) / (N / 10);
    println!("getpid {local} cycles/call, seek {other} cycles/call");
    0
}
