//! X25519 Diffie-Hellman (RFC 7748). Field elements of GF(2^255 - 19) in
//! five 51-bit limbs; the Montgomery ladder runs in constant time, with
//! conditional swaps done by masking rather than branching.

type Fe = [u64; 5];
const MASK: u64 = (1 << 51) - 1;

fn load(b: &[u8; 32]) -> Fe {
    let le = |at: usize| {
        let mut x = [0u8; 8];
        x.copy_from_slice(&b[at..at + 8]);
        u64::from_le_bytes(x)
    };
    [le(0) & MASK, (le(6) >> 3) & MASK, (le(12) >> 6) & MASK, (le(19) >> 1) & MASK, (le(24) >> 12) & MASK]
}

fn carry(mut a: Fe) -> Fe {
    for _ in 0..2 {
        for i in 0..4 {
            a[i + 1] += a[i] >> 51;
            a[i] &= MASK;
        }
        a[0] += 19 * (a[4] >> 51);
        a[4] &= MASK;
    }
    a
}

fn add(a: &Fe, b: &Fe) -> Fe {
    carry([a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]])
}

fn sub(a: &Fe, b: &Fe) -> Fe {
    // Add 4p first so no limb goes negative.
    const P4: [u64; 5] = [0x1F_FFFF_FFFF_FFB4, 0x1F_FFFF_FFFF_FFFC, 0x1F_FFFF_FFFF_FFFC, 0x1F_FFFF_FFFF_FFFC, 0x1F_FFFF_FFFF_FFFC];
    carry([a[0] + P4[0] - b[0], a[1] + P4[1] - b[1], a[2] + P4[2] - b[2], a[3] + P4[3] - b[3], a[4] + P4[4] - b[4]])
}

fn mul(a: &Fe, b: &Fe) -> Fe {
    let m = |x: u64, y: u64| x as u128 * y as u128;
    let b19 = [b[0], b[1] * 19, b[2] * 19, b[3] * 19, b[4] * 19];
    let r0 = m(a[0], b[0]) + m(a[1], b19[4]) + m(a[2], b19[3]) + m(a[3], b19[2]) + m(a[4], b19[1]);
    let r1 = m(a[0], b[1]) + m(a[1], b[0]) + m(a[2], b19[4]) + m(a[3], b19[3]) + m(a[4], b19[2]);
    let r2 = m(a[0], b[2]) + m(a[1], b[1]) + m(a[2], b[0]) + m(a[3], b19[4]) + m(a[4], b19[3]);
    let r3 = m(a[0], b[3]) + m(a[1], b[2]) + m(a[2], b[1]) + m(a[3], b[0]) + m(a[4], b19[4]);
    let r4 = m(a[0], b[4]) + m(a[1], b[3]) + m(a[2], b[2]) + m(a[3], b[1]) + m(a[4], b[0]);
    let mut r = [r0, r1, r2, r3, r4];
    for i in 0..4 {
        r[i + 1] += r[i] >> 51;
        r[i] &= MASK as u128;
    }
    let top = r[4] >> 51;
    r[4] &= MASK as u128;
    let r0 = r[0] + top * 19;
    carry([r0 as u64 & MASK, r[1] as u64 + (r0 >> 51) as u64, r[2] as u64, r[3] as u64, r[4] as u64])
}

fn mul_small(a: &Fe, k: u64) -> Fe {
    mul(a, &[k, 0, 0, 0, 0])
}

/// a^(p - 2) = a^-1. The exponent is public, so a plain loop is fine.
fn invert(a: &Fe) -> Fe {
    // p - 2 = 2^255 - 21: bits 254..5 set, then 01011.
    let mut r: Fe = [1, 0, 0, 0, 0];
    for bit in (0..255).rev() {
        r = mul(&r, &r);
        let set = bit >= 5 || (0b01011 >> bit) & 1 == 1;
        if set {
            r = mul(&r, a);
        }
    }
    r
}

fn store(a: &Fe) -> [u8; 32] {
    let mut a = carry(*a);
    // Fully reduce: subtract p once if a >= p (constant time).
    let mut q = (a[0] + 19) >> 51;
    q = (a[1] + q) >> 51;
    q = (a[2] + q) >> 51;
    q = (a[3] + q) >> 51;
    q = (a[4] + q) >> 51;
    a[0] += 19 * q;
    for i in 0..4 {
        a[i + 1] += a[i] >> 51;
        a[i] &= MASK;
    }
    a[4] &= MASK;
    let mut out = [0u8; 32];
    let words = [a[0] | a[1] << 51, a[1] >> 13 | a[2] << 38, a[2] >> 26 | a[3] << 25, a[3] >> 39 | a[4] << 12];
    for (i, w) in words.iter().enumerate() {
        out[8 * i..8 * i + 8].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn cswap(swap: u64, a: &mut Fe, b: &mut Fe) {
    let mask = 0u64.wrapping_sub(swap);
    for i in 0..5 {
        let t = mask & (a[i] ^ b[i]);
        a[i] ^= t;
        b[i] ^= t;
    }
}

/// X25519(scalar, u): the shared secret, or a public key when `u` is the
/// base point 9.
pub fn x25519(scalar: &[u8; 32], u: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let x1 = load(u);
    let (mut x2, mut z2, mut x3, mut z3): (Fe, Fe, Fe, Fe) = ([1, 0, 0, 0, 0], [0; 5], x1, [1, 0, 0, 0, 0]);
    let mut swap = 0u64;
    for t in (0..255).rev() {
        let bit = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= bit;
        cswap(swap, &mut x2, &mut x3);
        cswap(swap, &mut z2, &mut z3);
        swap = bit;
        let a = add(&x2, &z2);
        let aa = mul(&a, &a);
        let b = sub(&x2, &z2);
        let bb = mul(&b, &b);
        let e = sub(&aa, &bb);
        let c = add(&x3, &z3);
        let d = sub(&x3, &z3);
        let da = mul(&d, &a);
        let cb = mul(&c, &b);
        let s = add(&da, &cb);
        x3 = mul(&s, &s);
        let s = sub(&da, &cb);
        z3 = mul(&x1, &mul(&s, &s));
        x2 = mul(&aa, &bb);
        z2 = mul(&e, &add(&aa, &mul_small(&e, 121665)));
    }
    cswap(swap, &mut x2, &mut x3);
    cswap(swap, &mut z2, &mut z3);
    store(&mul(&x2, &invert(&z2)))
}

pub const BASE: [u8; 32] = {
    let mut b = [0u8; 32];
    b[0] = 9;
    b
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hex;

    fn arr(s: &str) -> [u8; 32] {
        hex(s).try_into().unwrap()
    }

    #[test]
    fn x25519_matches_rfc_7748() {
        // Section 5.2 test vectors.
        assert_eq!(
            x25519(&arr("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"), &arr("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c")),
            arr("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
        );
        // Iterated: k = u = 9, then u = old k, k = result; after 1 and 1000 rounds.
        let (mut k, mut u) = (BASE, BASE);
        for round in 1..=1000 {
            let r = x25519(&k, &u);
            u = k;
            k = r;
            if round == 1 {
                assert_eq!(k, arr("422c8e7a6227d7bca1350b3e2bb7279f7897b87bb6854b783c60e80311ae3079"));
            }
        }
        assert_eq!(k, arr("684cf59ba83309552800ef566f2f4d3c1c3887c49360e3875f2eb94d99532c51"));
        // Section 6.1 Diffie-Hellman example.
        let alice = arr("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob = arr("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let alice_pub = x25519(&alice, &BASE);
        let bob_pub = x25519(&bob, &BASE);
        assert_eq!(alice_pub, arr("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"));
        assert_eq!(bob_pub, arr("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f"));
        let shared = arr("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(x25519(&alice, &bob_pub), shared);
        assert_eq!(x25519(&bob, &alice_pub), shared);
    }

    #[test]
    fn x25519_agrees_with_an_independent_implementation() {
        // Generated with Python's `cryptography` (OpenSSL) for random keys.
        for line in include_str!("testdata/x25519_cross.txt").lines() {
            let f: std::vec::Vec<&str> = line.split(' ').collect();
            assert_eq!(x25519(&arr(f[0]), &arr(f[1])), arr(f[2]), "{line}");
        }
    }
}
