//! fpu: floating point in ring 3 (SSE). Sums 1/(i*i + k) for i up to N
//! over several rounds, twice, and checks both runs agree bit for bit:
//! two copies at once on one or more CPUs catch registers leaking
//! between programs. `fpu [N]`.
#![no_std]
#![no_main]

#[macro_use]
extern crate syl;

syl::entry!(main);

fn sum(n: u32) -> f64 {
    let mut total = 0.0f64;
    for k in 0..20u32 {
        let mut s = 0.0f64;
        for i in 1..=n {
            let x = f64::from(i);
            s += 1.0 / (x * x + f64::from(k));
        }
        total += s;
    }
    total
}

fn main(args: syl::Args) -> i32 {
    let mut n = 50_000u32;
    if let Some(a) = args.iter().nth(1) {
        let mut v = 0u32;
        for &d in a {
            if d.is_ascii_digit() {
                v = v.saturating_mul(10).saturating_add(u32::from(d - b'0'));
            }
        }
        if v > 0 {
            n = v;
        }
    }
    let a = sum(n);
    let b = sum(n);
    if a.to_bits() == b.to_bits() {
        println!("fpu {}: ok {:.9}", n, a);
        0
    } else {
        println!("fpu {}: MISMATCH {} {}", n, a, b);
        1
    }
}
