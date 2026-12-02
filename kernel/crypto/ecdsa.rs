//! ECDSA verification on NIST P-256 and P-384 (FIPS 186-4), with points
//! in Jacobian coordinates over Montgomery-form field elements.
use super::bignum::{Big, Mont};
use core::cmp::Ordering;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Curve {
    P256,
    P384,
}

struct Params {
    p: &'static str,
    n: &'static str,
    b: &'static str,
    gx: &'static str,
    gy: &'static str,
}

const P256: Params = Params {
    p: "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
    n: "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
    b: "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
    gx: "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
    gy: "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
};

const P384: Params = Params {
    p: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
    n: "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
    b: "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
    gx: "aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7",
    gy: "3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
};

fn hex_big(s: &str) -> Big {
    let mut bytes = [0u8; 48];
    let n = s.len() / 2;
    for i in 0..n {
        bytes[i] = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap_or(0);
    }
    Big::from_be(&bytes[..n]).unwrap()
}

impl Curve {
    pub fn bytes(self) -> usize {
        match self {
            Curve::P256 => 32,
            Curve::P384 => 48,
        }
    }
}

#[derive(Clone, Copy)]
struct Point {
    x: Big,
    y: Big,
    z: Big,
}

struct Field {
    f: Mont,
    b: Big,
}

impl Field {
    fn sq(&self, a: &Big) -> Big {
        self.f.mul(a, a)
    }
    fn mul(&self, a: &Big, b: &Big) -> Big {
        self.f.mul(a, b)
    }
    fn add(&self, a: &Big, b: &Big) -> Big {
        self.f.add(a, b)
    }
    fn sub(&self, a: &Big, b: &Big) -> Big {
        self.f.sub(a, b)
    }

    fn double(&self, p: &Point) -> Point {
        if p.z.is_zero() {
            return *p;
        }
        let delta = self.sq(&p.z);
        let gamma = self.sq(&p.y);
        let beta = self.mul(&p.x, &gamma);
        let t = self.mul(&self.sub(&p.x, &delta), &self.add(&p.x, &delta));
        let alpha = self.add(&self.add(&t, &t), &t);
        let b4 = self.add(&self.add(&beta, &beta), &self.add(&beta, &beta));
        let b8 = self.add(&b4, &b4);
        let x3 = self.sub(&self.sq(&alpha), &b8);
        let yz = self.add(&p.y, &p.z);
        let z3 = self.sub(&self.sub(&self.sq(&yz), &gamma), &delta);
        let g2 = self.sq(&gamma);
        let g8 = {
            let g2x2 = self.add(&g2, &g2);
            let g2x4 = self.add(&g2x2, &g2x2);
            self.add(&g2x4, &g2x4)
        };
        let y3 = self.sub(&self.mul(&alpha, &self.sub(&b4, &x3)), &g8);
        Point { x: x3, y: y3, z: z3 }
    }

    fn add_points(&self, p: &Point, q: &Point) -> Point {
        if p.z.is_zero() {
            return *q;
        }
        if q.z.is_zero() {
            return *p;
        }
        let z1z1 = self.sq(&p.z);
        let z2z2 = self.sq(&q.z);
        let u1 = self.mul(&p.x, &z2z2);
        let u2 = self.mul(&q.x, &z1z1);
        let s1 = self.mul(&self.mul(&p.y, &q.z), &z2z2);
        let s2 = self.mul(&self.mul(&q.y, &p.z), &z1z1);
        if u1 == u2 {
            return if s1 == s2 { self.double(p) } else { Point { x: Big::ZERO, y: Big::ZERO, z: Big::ZERO } };
        }
        let h = self.sub(&u2, &u1);
        let h2 = self.add(&h, &h);
        let i = self.sq(&h2);
        let j = self.mul(&h, &i);
        let r = {
            let d = self.sub(&s2, &s1);
            self.add(&d, &d)
        };
        let v = self.mul(&u1, &i);
        let x3 = self.sub(&self.sub(&self.sq(&r), &j), &self.add(&v, &v));
        let s1j = self.mul(&s1, &j);
        let y3 = self.sub(&self.mul(&r, &self.sub(&v, &x3)), &self.add(&s1j, &s1j));
        let zs = self.add(&p.z, &q.z);
        let z3 = self.mul(&self.sub(&self.sub(&self.sq(&zs), &z1z1), &z2z2), &h);
        Point { x: x3, y: y3, z: z3 }
    }

    /// Is (x, y) (plain, < p) on y^2 = x^3 - 3x + b?
    fn on_curve(&self, x: &Big, y: &Big) -> bool {
        let (mx, my) = (self.f.to(x), self.f.to(y));
        let x3 = self.mul(&self.sq(&mx), &mx);
        let three_x = self.add(&self.add(&mx, &mx), &mx);
        let rhs = self.add(&self.sub(&x3, &three_x), &self.f.to(&self.b));
        self.sq(&my) == rhs
    }
}

/// An ECDSA signature in DER: SEQUENCE { INTEGER r, INTEGER s }.
pub fn parse_der(sig: &[u8]) -> Option<(&[u8], &[u8])> {
    fn int(b: &[u8]) -> Option<(&[u8], usize)> {
        if b.len() < 2 || b[0] != 2 || b[1] as usize > b.len() - 2 || b[1] & 0x80 != 0 {
            return None;
        }
        Some((&b[2..2 + b[1] as usize], 2 + b[1] as usize))
    }
    if sig.len() < 8 || sig[0] != 0x30 || sig[1] as usize != sig.len() - 2 || sig[1] & 0x80 != 0 {
        return None;
    }
    let (r, used) = int(&sig[2..])?;
    let (s, used2) = int(&sig[2 + used..])?;
    (2 + used + used2 == sig.len()).then_some((r, s))
}

/// Verify an ECDSA signature (r, s as big-endian integers) over `hash`
/// with the public key (x, y).
pub fn verify(curve: Curve, x: &[u8], y: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
    let params = match curve {
        Curve::P256 => &P256,
        Curve::P384 => &P384,
    };
    let (p, n) = (hex_big(params.p), hex_big(params.n));
    let (Some(fp), Some(fnn)) = (Mont::new(&p), Mont::new(&n)) else { return false };
    let field = Field { f: fp, b: hex_big(params.b) };
    let (Some(r), Some(s), Some(qx), Some(qy)) = (Big::from_be(r), Big::from_be(s), Big::from_be(x), Big::from_be(y)) else {
        return false;
    };
    let in_range = |v: &Big, m: &Big| !v.is_zero() && v.compare(m) == Ordering::Less;
    if !in_range(&r, &n) || !in_range(&s, &n) || qx.compare(&p) != Ordering::Less || qy.compare(&p) != Ordering::Less {
        return false;
    }
    if !field.on_curve(&qx, &qy) {
        return false;
    }
    // e = leftmost bits of the hash, as many as n has.
    let take = hash.len().min(curve.bytes());
    let Some(e) = Big::from_be(&hash[..take]) else { return false };
    let e = fnn.reduce(&e);
    let w = fnn.inverse(&s);
    let u1 = fnn.modmul(&e, &w);
    let u2 = fnn.modmul(&r, &w);
    let one = field.f.to(&Big::from_u32(1));
    let g = Point { x: field.f.to(&hex_big(params.gx)), y: field.f.to(&hex_big(params.gy)), z: one };
    let q = Point { x: field.f.to(&qx), y: field.f.to(&qy), z: one };
    let gq = field.add_points(&g, &q);
    let mut acc = Point { x: Big::ZERO, y: Big::ZERO, z: Big::ZERO };
    for i in (0..u1.bits().max(u2.bits())).rev() {
        acc = field.double(&acc);
        acc = match (u1.bit(i), u2.bit(i)) {
            (true, true) => field.add_points(&acc, &gq),
            (true, false) => field.add_points(&acc, &g),
            (false, true) => field.add_points(&acc, &q),
            (false, false) => acc,
        };
    }
    if acc.z.is_zero() {
        return false;
    }
    let z = field.f.from(&acc.z);
    let zinv = field.f.inverse(&z);
    let zinv2 = field.f.modmul(&zinv, &zinv);
    let x_affine = field.f.modmul(&field.f.from(&acc.x), &zinv2);
    fnn.reduce(&x_affine) == r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{hex, rsa, HashAlg};

    fn alg(name: &str) -> HashAlg {
        match name {
            "sha256" => HashAlg::Sha256,
            "sha384" => HashAlg::Sha384,
            _ => HashAlg::Sha512,
        }
    }

    #[test]
    fn signatures_from_openssl_verify_and_tampered_ones_do_not() {
        let mut checked = 0;
        for line in include_str!("testdata/sig_cross.txt").lines() {
            let f: std::vec::Vec<&str> = line.split(' ').collect();
            let a = alg(f[1]);
            let msg = hex(f[if f[0].starts_with("rsa") { 4 } else { 4 }]);
            let mut h = [0u8; 64];
            a.digest(&[&msg], &mut h);
            let hash = &h[..a.len()];
            let mut bad_hash = hash.to_vec();
            bad_hash[3] ^= 1;
            match f[0] {
                "rsa-pkcs1" | "rsa-pss" => {
                    let (n, e, sig) = (hex(f[2]), hex(&format!("{:0>6}", f[3])), hex(f[5]));
                    let v = if f[0] == "rsa-pss" { rsa::verify_pss } else { rsa::verify_pkcs1 };
                    assert!(v(&n, &e, a, hash, &sig), "{}", &line[..40]);
                    assert!(!v(&n, &e, a, &bad_hash, &sig), "tampered {}", &line[..40]);
                    let mut bad_sig = sig.clone();
                    bad_sig[10] ^= 0x40;
                    assert!(!v(&n, &e, a, hash, &bad_sig));
                }
                _ => {
                    let curve = if f[0] == "ecdsa-p256" { Curve::P256 } else { Curve::P384 };
                    let (x, y, sig) = (hex(f[2]), hex(f[3]), hex(f[5]));
                    let (r, s) = parse_der(&sig).unwrap();
                    assert!(verify(curve, &x, &y, hash, r, s), "{}", &line[..40]);
                    assert!(!verify(curve, &x, &y, &bad_hash, r, s), "tampered {}", &line[..40]);
                    let mut bad_y = y.clone();
                    bad_y[5] ^= 1;
                    assert!(!verify(curve, &x, &bad_y, hash, r, s), "point off the curve");
                }
            }
            checked += 1;
        }
        assert_eq!(checked, 21);
    }
}
