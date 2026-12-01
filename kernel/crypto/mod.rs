//! Cryptography for TLS, written for SyllaslopOS and checked against
//! published test vectors. Constant-time where secrets are involved
//! (comparisons, field arithmetic); no allocation.
pub mod sha2;
pub mod hmac;
pub mod x25519;
pub mod chacha;
pub mod aes;
pub mod bignum;
pub mod rsa;
pub mod ecdsa;
pub mod rng;
#[cfg(test)]
mod aead_tests;

use sha2::{Hash as _, Sha256, Sha384, Sha512};

/// The hashes certificate and handshake signatures use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    pub fn len(self) -> usize {
        match self {
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }

    /// Hash the concatenation of `parts` into `out[..len()]`.
    pub fn digest(self, parts: &[&[u8]], out: &mut [u8]) {
        fn run<H: sha2::Hash>(parts: &[&[u8]], out: &mut [u8]) {
            let mut h = H::new();
            for p in parts {
                h.update(p);
            }
            h.finish(out);
        }
        match self {
            Self::Sha256 => run::<Sha256>(parts, out),
            Self::Sha384 => run::<Sha384>(parts, out),
            Self::Sha512 => run::<Sha512>(parts, out),
        }
    }
}

/// Compare two byte strings without an early exit, so the time taken does
/// not reveal where they first differ.
pub fn equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
pub fn hex(s: &str) -> std::vec::Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}
