//! cp as a real program: copy one file.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let (Some(from), Some(to), None) = (args.get(1), args.get(2), args.get(3)) else {
        eprintln!("usage: cp from to");
        return 2;
    };
    let src = syl::open(from);
    if src < 0 {
        eprintln!("cp: {}: {}", syl::text(from), syl::error(src));
        return 1;
    }
    let dst = syl::create(to);
    if dst < 0 {
        eprintln!("cp: {}: {}", syl::text(to), syl::error(dst));
        return 1;
    }
    let mut buf = [0u8; 4096];
    loop {
        let n = syl::read(src as u64, &mut buf);
        if n < 0 {
            eprintln!("cp: {}: {}", syl::text(from), syl::error(n));
            return 1;
        }
        if n == 0 {
            break;
        }
        if !syl::write_all(dst as u64, &buf[..n as usize]) {
            eprintln!("cp: {}: write failed", syl::text(to));
            return 1;
        }
    }
    syl::close(src as u64);
    let e = syl::close(dst as u64);
    if e < 0 {
        eprintln!("cp: {}: {}", syl::text(to), syl::error(e));
        return 1;
    }
    0
}
