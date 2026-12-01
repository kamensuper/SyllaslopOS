//! Cryptography for TLS, written for SyllaslopOS and checked against
//! published test vectors. Constant-time where secrets are involved
//! (comparisons, field arithmetic); no allocation.
pub mod sha2;
pub mod hmac;
pub mod x25519;
pub mod chacha;
pub mod aes;
#[cfg(test)]
mod aead_tests;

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
