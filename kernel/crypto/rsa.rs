//! RSA signature verification: PKCS#1 v1.5 (RFC 8017 8.2.2) and PSS
//! with MGF1 and a salt as long as the hash (RFC 8017 8.1.2; what TLS 1.3
//! and certificates use).
use super::bignum::{Big, Mont};
use super::{equal, HashAlg};

const MAX: usize = 512;

/// s^e mod n as k = len(n) bytes, or None if the inputs are out of range.
fn public_op(n: &[u8], e: &[u8], sig: &[u8], out: &mut [u8; MAX]) -> Option<usize> {
    let n_big = Big::from_be(n)?;
    let k = n_big.bits().div_ceil(8);
    if !(128..=MAX).contains(&k) || sig.len() != k {
        return None;
    }
    let s = Big::from_be(sig)?;
    if s.compare(&n_big) != core::cmp::Ordering::Less {
        return None;
    }
    let mont = Mont::new(&n_big)?;
    let m = mont.pow(&s, &Big::from_be(e)?);
    m.to_be(&mut out[..k]);
    Some(k)
}

fn digest_info(alg: HashAlg) -> &'static [u8] {
    match alg {
        HashAlg::Sha256 => &[0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20],
        HashAlg::Sha384 => &[0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00, 0x04, 0x30],
        HashAlg::Sha512 => &[0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00, 0x04, 0x40],
    }
}

/// PKCS#1 v1.5: EM = 00 01 FF..FF 00 DigestInfo || H.
pub fn verify_pkcs1(n: &[u8], e: &[u8], alg: HashAlg, hash: &[u8], sig: &[u8]) -> bool {
    let mut em = [0u8; MAX];
    let Some(k) = public_op(n, e, sig, &mut em) else { return false };
    let info = digest_info(alg);
    let t = info.len() + hash.len();
    if hash.len() != alg.len() || k < t + 11 {
        return false;
    }
    let mut want = [0u8; MAX];
    want[1] = 1;
    want[2..k - t - 1].fill(0xff);
    want[k - t..k - hash.len()].copy_from_slice(info);
    want[k - hash.len()..k].copy_from_slice(hash);
    equal(&em[..k], &want[..k])
}

/// PSS with MGF1(alg) and salt length = hash length.
pub fn verify_pss(n: &[u8], e: &[u8], alg: HashAlg, hash: &[u8], sig: &[u8]) -> bool {
    let mut buf = [0u8; MAX];
    let Some(k) = public_op(n, e, sig, &mut buf) else { return false };
    let mod_bits = Big::from_be(n).map_or(0, |b| b.bits());
    let em_bits = mod_bits - 1;
    let em_len = em_bits.div_ceil(8);
    let h_len = alg.len();
    let s_len = h_len;
    if hash.len() != h_len || em_len < h_len + s_len + 2 {
        return false;
    }
    if k > em_len && buf[..k - em_len].iter().any(|&b| b != 0) {
        return false;
    }
    let em = &buf[k - em_len..k];
    if em[em_len - 1] != 0xbc {
        return false;
    }
    let db_len = em_len - h_len - 1;
    let (masked, h) = (&em[..db_len], &em[db_len..db_len + h_len]);
    let top_bits = 8 * em_len - em_bits;
    if top_bits > 0 && masked[0] >> (8 - top_bits) != 0 {
        return false;
    }
    // DB = masked XOR MGF1(H).
    let mut db = [0u8; MAX];
    let mut counter = 0u32;
    let mut at = 0;
    while at < db_len {
        let mut block = [0u8; 64];
        alg.digest(&[h, &counter.to_be_bytes()], &mut block);
        for i in 0..h_len.min(db_len - at) {
            db[at + i] = masked[at + i] ^ block[i];
        }
        at += h_len;
        counter += 1;
    }
    if top_bits > 0 {
        db[0] &= 0xff >> top_bits;
    }
    let ps = db_len - s_len - 1;
    if db[..ps].iter().any(|&b| b != 0) || db[ps] != 1 {
        return false;
    }
    let salt = &db[ps + 1..db_len];
    let mut check = [0u8; 64];
    alg.digest(&[&[0u8; 8], hash, salt], &mut check);
    equal(&check[..h_len], h)
}
