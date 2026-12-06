//! cat as a real program: print files, or copy stdin with none.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let mut status = 0;
    let mut buf = [0u8; 4096];
    if args.len() < 2 {
        loop {
            let n = syl::read(0, &mut buf);
            if n <= 0 {
                return 0;
            }
            syl::write_all(1, &buf[..n as usize]);
        }
    }
    for name in args.iter().skip(1) {
        let fd = syl::open(name);
        if fd < 0 {
            eprintln!("cat: {}: {}", syl::text(name), syl::error(fd));
            status = 1;
            continue;
        }
        loop {
            let n = syl::read(fd as u64, &mut buf);
            if n <= 0 {
                break;
            }
            syl::write_all(1, &buf[..n as usize]);
        }
        syl::close(fd as u64);
    }
    status
}
