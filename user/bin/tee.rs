//! tee: copy standard input to standard output and to files.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn main(args: syl::Args) -> i32 {
    let mut add = false;
    let mut fds = [0u64; 8];
    let mut n = 0;
    let mut status = 0;
    for name in args.iter().skip(1) {
        if name == b"-a" {
            add = true;
            continue;
        }
        if n == fds.len() {
            eprintln!("tee: too many files");
            return 2;
        }
        let fd = if add { syl::append(name) } else { syl::create(name) };
        if fd < 0 {
            eprintln!("tee: {}: {}", syl::text(name), syl::error(fd));
            status = 1;
            continue;
        }
        fds[n] = fd as u64;
        n += 1;
    }
    let mut buf = [0u8; 4096];
    loop {
        let got = syl::read(0, &mut buf);
        if got <= 0 {
            break;
        }
        let data = &buf[..got as usize];
        syl::write_all(1, data);
        for &fd in &fds[..n] {
            if !syl::write_all(fd, data) {
                status = 1;
            }
        }
    }
    for &fd in &fds[..n] {
        let e = syl::close(fd);
        if e < 0 {
            eprintln!("tee: {}", syl::error(e));
            status = 1;
        }
    }
    status
}
