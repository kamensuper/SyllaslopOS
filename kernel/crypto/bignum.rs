//! Fixed-size unsigned big integers and Montgomery arithmetic, for RSA
//! and elliptic-curve signature verification. Only public values pass
//! through here (signatures, keys, hashes), so speed and simplicity win
//! over constant time.
use core::cmp::Ordering;

/// Up to 4224 bits: enough for 4096-bit RSA keys.
pub const LIMBS: usize = 132;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Big {
    pub l: [u32; LIMBS],
}

impl Big {
    pub const ZERO: Big = Big { l: [0; LIMBS] };

    pub fn from_u32(v: u32) -> Big {
        let mut b = Big::ZERO;
        b.l[0] = v;
        b
    }

    /// Big-endian bytes (leading zeros allowed).
    pub fn from_be(bytes: &[u8]) -> Option<Big> {
        let start = bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len());
        let bytes = &bytes[start..];
        if bytes.len() > LIMBS * 4 {
            return None;
        }
        let mut b = Big::ZERO;
        for (i, &byte) in bytes.iter().rev().enumerate() {
            b.l[i / 4] |= (byte as u32) << (8 * (i % 4));
        }
        Some(b)
    }

    /// Write as exactly `out.len()` big-endian bytes (truncating high bytes).
    pub fn to_be(&self, out: &mut [u8]) {
        let n = out.len();
        for (i, o) in out.iter_mut().enumerate() {
            let k = n - 1 - i;
            *o = if k / 4 < LIMBS { (self.l[k / 4] >> (8 * (k % 4))) as u8 } else { 0 };
        }
    }

    pub fn is_zero(&self) -> bool {
        self.l.iter().all(|&x| x == 0)
    }

    pub fn bits(&self) -> usize {
        for i in (0..LIMBS).rev() {
            if self.l[i] != 0 {
                return 32 * i + 32 - self.l[i].leading_zeros() as usize;
            }
        }
        0
    }

    pub fn bit(&self, i: usize) -> bool {
        (self.l[i / 32] >> (i % 32)) & 1 == 1
    }

    pub fn compare(&self, o: &Big) -> Ordering {
        for i in (0..LIMBS).rev() {
            match self.l[i].cmp(&o.l[i]) {
                Ordering::Equal => continue,
                other => return other,
            }
        }
        Ordering::Equal
    }

    /// self -= o; returns the borrow.
    pub fn sub_assign(&mut self, o: &Big) -> bool {
        let mut borrow = 0i64;
        for i in 0..LIMBS {
            let d = self.l[i] as i64 - o.l[i] as i64 - borrow;
            self.l[i] = d as u32;
            borrow = (d < 0) as i64;
        }
        borrow != 0
    }

    /// self += o; returns the carry.
    pub fn add_assign(&mut self, o: &Big) -> bool {
        let mut carry = 0u64;
        for i in 0..LIMBS {
            let s = self.l[i] as u64 + o.l[i] as u64 + carry;
            self.l[i] = s as u32;
            carry = s >> 32;
        }
        carry != 0
    }
}

/// Arithmetic modulo an odd modulus `m` in Montgomery form (R = 2^(32n)).
pub struct Mont {
    pub m: Big,
    n: usize,
    minv: u32,
    r2: Big,
}

impl Mont {
    pub fn new(m: &Big) -> Option<Mont> {
        if m.l[0] & 1 == 0 {
            return None;
        }
        let n = m.bits().div_ceil(32).max(1);
        if n + 2 > LIMBS {
            return None;
        }
        let mut inv = 1u32;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u32.wrapping_sub(m.l[0].wrapping_mul(inv)));
        }
        let mut mont = Mont { m: *m, n, minv: inv.wrapping_neg(), r2: Big::ZERO };
        // R^2 mod m by doubling 1 a total of 64n times.
        let mut x = Big::from_u32(1);
        for _ in 0..64 * n {
            let carry = x.add_assign(&x.clone());
            if carry || x.compare(m) != Ordering::Less {
                x.sub_assign(m);
            }
        }
        mont.r2 = x;
        Some(mont)
    }

    /// a * b * R^-1 mod m (CIOS).
    pub fn mul(&self, a: &Big, b: &Big) -> Big {
        let (n, m) = (self.n, &self.m.l);
        let mut t = [0u32; LIMBS + 2];
        for i in 0..n {
            let mut c = 0u64;
            for j in 0..n {
                let s = t[j] as u64 + a.l[j] as u64 * b.l[i] as u64 + c;
                t[j] = s as u32;
                c = s >> 32;
            }
            let s = t[n] as u64 + c;
            t[n] = s as u32;
            t[n + 1] = (s >> 32) as u32;
            let q = t[0].wrapping_mul(self.minv);
            let s = t[0] as u64 + q as u64 * m[0] as u64;
            let mut c = s >> 32;
            for j in 1..n {
                let s = t[j] as u64 + q as u64 * m[j] as u64 + c;
                t[j - 1] = s as u32;
                c = s >> 32;
            }
            let s = t[n] as u64 + c;
            t[n - 1] = s as u32;
            t[n] = t[n + 1] + (s >> 32) as u32;
            t[n + 1] = 0;
        }
        let mut r = Big::ZERO;
        r.l[..n + 1].copy_from_slice(&t[..n + 1]);
        if r.compare(&self.m) != Ordering::Less {
            r.sub_assign(&self.m);
        }
        r
    }

    /// Into Montgomery form (a < m).
    pub fn to(&self, a: &Big) -> Big {
        self.mul(a, &self.r2)
    }

    /// Out of Montgomery form.
    pub fn from(&self, a: &Big) -> Big {
        self.mul(a, &Big::from_u32(1))
    }

    /// Plain a * b mod m.
    pub fn modmul(&self, a: &Big, b: &Big) -> Big {
        self.mul(&self.to(a), b)
    }

    /// Plain base^exp mod m.
    pub fn pow(&self, base: &Big, exp: &Big) -> Big {
        let x = self.to(&self.reduce(base));
        let mut acc = self.to(&Big::from_u32(1));
        for i in (0..exp.bits()).rev() {
            acc = self.mul(&acc, &acc);
            if exp.bit(i) {
                acc = self.mul(&acc, &x);
            }
        }
        self.from(&acc)
    }

    /// a^-1 mod m for prime m (Fermat).
    pub fn inverse(&self, a: &Big) -> Big {
        let mut e = self.m;
        e.sub_assign(&Big::from_u32(2));
        self.pow(a, &e)
    }

    /// a mod m for a < 4m (enough for hashes and curve coordinates here).
    pub fn reduce(&self, a: &Big) -> Big {
        let mut r = *a;
        while r.compare(&self.m) != Ordering::Less {
            r.sub_assign(&self.m);
        }
        r
    }

    pub fn add(&self, a: &Big, b: &Big) -> Big {
        let mut r = *a;
        let carry = r.add_assign(b);
        if carry || r.compare(&self.m) != Ordering::Less {
            r.sub_assign(&self.m);
        }
        r
    }

    pub fn sub(&self, a: &Big, b: &Big) -> Big {
        let mut r = *a;
        if r.sub_assign(b) {
            r.add_assign(&self.m);
        }
        r
    }
}
