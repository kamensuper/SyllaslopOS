//! HMAC (RFC 2104) and HKDF (RFC 5869), plus TLS 1.3's HKDF-Expand-Label
//! (RFC 8446 section 7.1).
use super::sha2::Hash;

#[derive(Clone)]
pub struct Hmac<H: Hash> {
    inner: H,
    outer: H,
}

impl<H: Hash> Hmac<H> {
    pub fn new(key: &[u8]) -> Self {
        let mut k = [0u8; 128];
        if key.len() > H::BLOCK {
            H::digest(key, &mut k);
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let (mut ipad, mut opad) = ([0u8; 128], [0u8; 128]);
        for i in 0..H::BLOCK {
            ipad[i] = k[i] ^ 0x36;
            opad[i] = k[i] ^ 0x5c;
        }
        let mut inner = H::new();
        inner.update(&ipad[..H::BLOCK]);
        let mut outer = H::new();
        outer.update(&opad[..H::BLOCK]);
        Self { inner, outer }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finish(self, out: &mut [u8]) {
        let mut ih = [0u8; 64];
        self.inner.finish(&mut ih);
        let mut outer = self.outer;
        outer.update(&ih[..H::LEN]);
        outer.finish(out);
    }

    pub fn mac(key: &[u8], data: &[u8], out: &mut [u8]) {
        let mut h = Self::new(key);
        h.update(data);
        h.finish(out);
    }
}

/// HKDF-Extract: PRK = HMAC(salt, ikm). An empty salt means LEN zero bytes.
pub fn extract<H: Hash>(salt: &[u8], ikm: &[u8], prk: &mut [u8]) {
    let zeros = [0u8; 64];
    let salt = if salt.is_empty() { &zeros[..H::LEN] } else { salt };
    Hmac::<H>::mac(salt, ikm, prk);
}

/// HKDF-Expand: fill `out` (at most 255 * LEN bytes) from `prk` and `info`.
pub fn expand<H: Hash>(prk: &[u8], info: &[u8], out: &mut [u8]) {
    assert!(out.len() <= 255 * H::LEN);
    let mut t = [0u8; 64];
    let mut have = 0;
    let mut counter = 1u8;
    while have < out.len() {
        let mut h = Hmac::<H>::new(prk);
        if counter > 1 {
            h.update(&t[..H::LEN]);
        }
        h.update(info);
        h.update(&[counter]);
        h.finish(&mut t);
        let n = (out.len() - have).min(H::LEN);
        out[have..have + n].copy_from_slice(&t[..n]);
        have += n;
        counter += 1;
    }
}

/// TLS 1.3 HKDF-Expand-Label(secret, "tls13 " + label, context, length).
pub fn expand_label<H: Hash>(secret: &[u8], label: &[u8], context: &[u8], out: &mut [u8]) {
    let mut info = [0u8; 2 + 1 + 6 + 255 + 1 + 255];
    let mut n = 0;
    info[n..n + 2].copy_from_slice(&(out.len() as u16).to_be_bytes());
    n += 2;
    info[n] = (6 + label.len()) as u8;
    n += 1;
    info[n..n + 6].copy_from_slice(b"tls13 ");
    n += 6;
    info[n..n + label.len()].copy_from_slice(label);
    n += label.len();
    info[n] = context.len() as u8;
    n += 1;
    info[n..n + context.len()].copy_from_slice(context);
    n += context.len();
    expand::<H>(secret, &info[..n], out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hex;
    use crate::crypto::sha2::{Sha256, Sha384};

    #[test]
    fn hmac_matches_rfc_4231() {
        let mut out = [0u8; 48];
        Hmac::<Sha256>::mac(&[0x0b; 20], b"Hi There", &mut out);
        assert_eq!(out[..32].to_vec(), hex("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"));
        Hmac::<Sha256>::mac(b"Jefe", b"what do ya want for nothing?", &mut out);
        assert_eq!(out[..32].to_vec(), hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
        Hmac::<Sha384>::mac(b"Jefe", b"what do ya want for nothing?", &mut out);
        assert_eq!(out.to_vec(), hex("af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"));
        // A key longer than the block is hashed first.
        Hmac::<Sha256>::mac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First", &mut out);
        assert_eq!(out[..32].to_vec(), hex("60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"));
    }

    #[test]
    fn hkdf_matches_rfc_5869_case_1() {
        let ikm = [0x0b; 22];
        let salt = hex("000102030405060708090a0b0c");
        let info = hex("f0f1f2f3f4f5f6f7f8f9");
        let mut prk = [0u8; 32];
        extract::<Sha256>(&salt, &ikm, &mut prk);
        assert_eq!(prk.to_vec(), hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"));
        let mut okm = [0u8; 42];
        expand::<Sha256>(&prk, &info, &mut okm);
        assert_eq!(okm.to_vec(), hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"));
    }

    #[test]
    fn tls13_key_schedule_matches_rfc_8448() {
        // RFC 8448 "Simple 1-RTT Handshake": early secret with no PSK, and
        // derived = Expand-Label(early, "derived", SHA-256(""), 32).
        let mut early = [0u8; 32];
        extract::<Sha256>(&[], &[0u8; 32], &mut early);
        assert_eq!(early.to_vec(), hex("33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a"));
        let mut empty_hash = [0u8; 32];
        Sha256::digest(b"", &mut empty_hash);
        let mut derived = [0u8; 32];
        expand_label::<Sha256>(&early, b"derived", &empty_hash, &mut derived);
        assert_eq!(derived.to_vec(), hex("6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba"));
        assert!(crate::crypto::equal(&derived, &derived) && !crate::crypto::equal(&derived, &early));
    }
}
