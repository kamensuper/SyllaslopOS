//! Busy-loop for a while, printing a line each second: shows that a
//! program cannot stop the desktop or other programs.
//! `spin [seconds]` (default 10).
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let seconds: i64 = args.get(1).and_then(|a| syl::text(a).parse().ok()).unwrap_or(10);
    let pid = syl::getpid();
    let start = syl::time();
    let mut last = start;
    let mut loops: u64 = 0;
    while syl::time() - start < seconds {
        loops = loops.wrapping_add(1);
        let now = syl::time();
        if now != last {
            last = now;
            println!("spin {pid}: {}s", now - start);
        }
    }
    println!("spin {pid}: done ({loops} loops)");
    0
}
