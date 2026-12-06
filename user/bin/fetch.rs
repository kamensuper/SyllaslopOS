//! fetch: ring-3 HTTP/HTTPS CLI fetcher (/bin/fetch <url>) via nr::NET_GET.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

static mut BODY: [u8; 256 * 1024] = [0u8; 256 * 1024];

fn main(args: syl::Args) -> i32 {
    let Some(url) = args.get(1) else {
        eprintln!("usage: fetch <http:// or https:// url>");
        return 1;
    };
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(BODY) };
    let n = syl::net_get(url, buf);
    if n < 0 {
        eprintln!("fetch: error {}", syl::error(n));
        return 1;
    }
    let _ = syl::write_all(1, &buf[..n as usize]);
    0
}
