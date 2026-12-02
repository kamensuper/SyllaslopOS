//! X.509 certificates (RFC 5280) for TLS: DER parsing, chain building to
//! Mozilla's trusted roots, validity dates, host names, and the
//! CertificateVerify signature. This is the `tls::Verifier` HTTPS uses;
//! there is no way to turn any of it off.
use crate::crypto::{ecdsa, rsa, HashAlg};

static ROOTS: &[u8] = include_bytes!("assets/roots.bin");
const MAX_DEPTH: usize = 6;

/// One DER element: tag, contents, and the whole encoding.
struct Tlv<'a> {
    tag: u8,
    body: &'a [u8],
    whole: &'a [u8],
}

fn tlv(b: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *b.first()?;
    let first = *b.get(1)?;
    let (len, head) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 3 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = len << 8 | *b.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let end = head.checked_add(len)?;
    if end > b.len() {
        return None;
    }
    Some((Tlv { tag, body: &b[head..end], whole: &b[..end] }, &b[end..]))
}

fn expect(b: &[u8], tag: u8) -> Option<(Tlv<'_>, &[u8])> {
    let (t, rest) = tlv(b)?;
    (t.tag == tag).then_some((t, rest))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SigAlg {
    RsaPkcs1(HashAlg),
    RsaPss(HashAlg),
    Ecdsa(HashAlg),
}

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];

fn hash_oid(oid: &[u8]) -> Option<HashAlg> {
    match oid {
        OID_SHA256 => Some(HashAlg::Sha256),
        OID_SHA384 => Some(HashAlg::Sha384),
        OID_SHA512 => Some(HashAlg::Sha512),
        _ => None,
    }
}

/// AlgorithmIdentifier of a signature.
fn sig_alg(alg: &[u8]) -> Option<SigAlg> {
    let (oid, params) = expect(alg, 0x06)?;
    let o = oid.body;
    let rsa = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01];
    if o.len() == 9 && o[..8] == rsa {
        return match o[8] {
            0x0b => Some(SigAlg::RsaPkcs1(HashAlg::Sha256)),
            0x0c => Some(SigAlg::RsaPkcs1(HashAlg::Sha384)),
            0x0d => Some(SigAlg::RsaPkcs1(HashAlg::Sha512)),
            0x0a => {
                // RSASSA-PSS-params: hashAlgorithm [0], maskGenAlgorithm [1],
                // saltLength [2]. Require an explicit SHA-2 hash, MGF1 with
                // the same hash, and a hash-length salt.
                let (seq, _) = expect(params, 0x30)?;
                let (mut hash, mut mgf_ok, mut salt) = (None, false, 20u32);
                let mut rest = seq.body;
                while !rest.is_empty() {
                    let (field, r) = tlv(rest)?;
                    rest = r;
                    match field.tag {
                        0xa0 => {
                            let (alg, _) = expect(field.body, 0x30)?;
                            hash = hash_oid(expect(alg.body, 0x06)?.0.body);
                        }
                        0xa1 => {
                            let (alg, _) = expect(field.body, 0x30)?;
                            let (_, inner) = expect(alg.body, 0x06)?;
                            let (h, _) = expect(inner, 0x30)?;
                            mgf_ok = hash_oid(expect(h.body, 0x06)?.0.body) == hash;
                        }
                        0xa2 => {
                            let (i, _) = expect(field.body, 0x02)?;
                            salt = i.body.iter().fold(0u32, |a, &b| a << 8 | b as u32);
                        }
                        _ => {}
                    }
                }
                let h = hash?;
                (mgf_ok && salt as usize == h.len()).then_some(SigAlg::RsaPss(h))
            }
            _ => None,
        };
    }
    match o {
        [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02] => Some(SigAlg::Ecdsa(HashAlg::Sha256)),
        [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03] => Some(SigAlg::Ecdsa(HashAlg::Sha384)),
        _ => None,
    }
}

/// A public key from a SubjectPublicKeyInfo.
enum Key<'a> {
    Rsa { n: &'a [u8], e: &'a [u8] },
    Ec { curve: ecdsa::Curve, x: &'a [u8], y: &'a [u8] },
}

fn bit_string(b: &[u8]) -> Option<&[u8]> {
    (b.first() == Some(&0)).then(|| &b[1..])
}

fn key(spki: &[u8]) -> Option<Key<'_>> {
    let (seq, _) = expect(spki, 0x30)?;
    let (alg, rest) = expect(seq.body, 0x30)?;
    let (bits, _) = expect(rest, 0x03)?;
    let bits = bit_string(bits.body)?;
    let (oid, params) = expect(alg.body, 0x06)?;
    match oid.body {
        OID_RSA => {
            let (s, _) = expect(bits, 0x30)?;
            let (n, rest) = expect(s.body, 0x02)?;
            let (e, _) = expect(rest, 0x02)?;
            Some(Key::Rsa { n: n.body, e: e.body })
        }
        OID_EC => {
            let (c, _) = expect(params, 0x06)?;
            let curve = match c.body {
                OID_P256 => ecdsa::Curve::P256,
                OID_P384 => ecdsa::Curve::P384,
                _ => return None,
            };
            let size = curve.bytes();
            if bits.len() != 1 + 2 * size || bits[0] != 4 {
                return None;
            }
            Some(Key::Ec { curve, x: &bits[1..1 + size], y: &bits[1 + size..] })
        }
        _ => None,
    }
}

fn verify_with(spki: &[u8], alg: SigAlg, data: &[u8], sig: &[u8]) -> bool {
    let h = match alg {
        SigAlg::RsaPkcs1(h) | SigAlg::RsaPss(h) | SigAlg::Ecdsa(h) => h,
    };
    let mut hash = [0u8; 64];
    h.digest(&[data], &mut hash);
    let hash = &hash[..h.len()];
    match (key(spki), alg) {
        (Some(Key::Rsa { n, e }), SigAlg::RsaPkcs1(h)) => rsa::verify_pkcs1(n, e, h, hash, sig),
        (Some(Key::Rsa { n, e }), SigAlg::RsaPss(h)) => rsa::verify_pss(n, e, h, hash, sig),
        (Some(Key::Ec { curve, x, y }), SigAlg::Ecdsa(_)) => {
            ecdsa::parse_der(sig).is_some_and(|(r, s)| ecdsa::verify(curve, x, y, hash, r, s))
        }
        _ => false,
    }
}

/// The fields of a certificate that verification uses.
pub struct Cert<'a> {
    tbs: &'a [u8],
    alg: SigAlg,
    sig: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    not_before: i64,
    not_after: i64,
    spki: &'a [u8],
    ca: bool,
    path_len: Option<u32>,
    cert_sign: Option<bool>,
    san: &'a [u8],
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn time(t: &Tlv) -> Option<i64> {
    let digits = |s: &[u8]| -> Option<i64> {
        s.iter().try_fold(0i64, |a, &c| c.is_ascii_digit().then(|| a * 10 + (c - b'0') as i64))
    };
    let b = t.body;
    let (year, rest) = match (t.tag, b.len()) {
        (0x17, 13) => {
            let y = digits(&b[..2])?;
            (if y < 50 { 2000 + y } else { 1900 + y }, &b[2..])
        }
        (0x18, 15) => (digits(&b[..4])?, &b[4..]),
        _ => return None,
    };
    if rest[10] != b'Z' {
        return None;
    }
    let f = |i: usize| digits(&rest[i..i + 2]);
    let (mo, d, h, mi, s) = (f(0)?, f(2)?, f(4)?, f(6)?, f(8)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days(year, mo, d) * 86400 + h * 3600 + mi * 60 + s)
}

pub fn parse(der: &[u8]) -> Result<Cert<'_>, &'static str> {
    parse_inner(der).ok_or("a certificate could not be parsed")?
}

fn parse_inner(der: &[u8]) -> Option<Result<Cert<'_>, &'static str>> {
    let (cert, _) = expect(der, 0x30)?;
    let (tbs, rest) = expect(cert.body, 0x30)?;
    let (alg, rest) = expect(rest, 0x30)?;
    let (sig, _) = expect(rest, 0x03)?;
    let Some(alg) = sig_alg(alg.body) else { return Some(Err("a certificate uses an unsupported signature algorithm")) };
    let mut f = tbs.body;
    if f.first() == Some(&0xa0) {
        f = tlv(f)?.1;
    }
    let (_, f) = expect(f, 0x02)?; // serial
    let (inner_alg, f) = expect(f, 0x30)?;
    if sig_alg(inner_alg.body) != Some(alg) {
        return Some(Err("a certificate's two signature algorithms disagree"));
    }
    let (issuer, f) = expect(f, 0x30)?;
    let (validity, f) = expect(f, 0x30)?;
    let (nb, v) = tlv(validity.body)?;
    let (na, _) = tlv(v)?;
    let (subject, f) = expect(f, 0x30)?;
    let (spki, mut f) = expect(f, 0x30)?;
    let mut c = Cert {
        tbs: tbs.whole,
        alg,
        sig: bit_string(sig.body)?,
        issuer: issuer.whole,
        subject: subject.whole,
        not_before: time(&nb)?,
        not_after: time(&na)?,
        spki: spki.whole,
        ca: false,
        path_len: None,
        cert_sign: None,
        san: &[],
    };
    while !f.is_empty() {
        let (field, rest) = tlv(f)?;
        f = rest;
        if field.tag != 0xa3 {
            continue;
        }
        let (exts, _) = expect(field.body, 0x30)?;
        let mut e = exts.body;
        while !e.is_empty() {
            let (ext, rest) = expect(e, 0x30)?;
            e = rest;
            let (oid, mut r) = expect(ext.body, 0x06)?;
            let mut critical = false;
            if r.first() == Some(&0x01) {
                let (b, rest) = tlv(r)?;
                critical = b.body == [0xff];
                r = rest;
            }
            let (value, _) = expect(r, 0x04)?;
            match oid.body {
                [0x55, 0x1d, 0x11] => c.san = expect(value.body, 0x30)?.0.body,
                [0x55, 0x1d, 0x13] => {
                    let (seq, _) = expect(value.body, 0x30)?;
                    let mut b = seq.body;
                    if b.first() == Some(&0x01) {
                        let (flag, rest) = tlv(b)?;
                        c.ca = flag.body == [0xff];
                        b = rest;
                    }
                    if let Some((n, _)) = expect(b, 0x02) {
                        c.path_len = Some(n.body.iter().fold(0u32, |a, &x| a.saturating_mul(256).saturating_add(x as u32)));
                    }
                }
                [0x55, 0x1d, 0x0f] => {
                    let (bits, _) = expect(value.body, 0x03)?;
                    c.cert_sign = Some(bits.body.get(1).is_some_and(|b| b & 0x04 != 0));
                }
                // Known, safe to process without acting on them.
                [0x55, 0x1d, 0x25] | [0x55, 0x1d, 0x20] | [0x55, 0x1d, 0x23] | [0x55, 0x1d, 0x0e] | [0x55, 0x1d, 0x1f] => {}
                _ if critical => return Some(Err("a certificate has a critical extension this verifier does not understand")),
                _ => {}
            }
        }
    }
    Some(Ok(c))
}

/// Does the leaf name `host`? Exact match or a left-most `*.` wildcard
/// covering exactly one label; case-insensitive; IP literals never match.
pub fn host_matches(pattern: &[u8], host: &[u8]) -> bool {
    let ip = host.iter().all(|&b| b.is_ascii_digit() || b == b'.') || host.contains(&b':');
    if ip || host.is_empty() {
        return false;
    }
    if let Some(suffix) = pattern.strip_prefix(b"*.") {
        let Some(dot) = host.iter().position(|&b| b == b'.') else { return false };
        return dot > 0 && suffix.contains(&b'.') && host[dot + 1..].eq_ignore_ascii_case(suffix);
    }
    !pattern.contains(&b'*') && pattern.eq_ignore_ascii_case(host)
}

fn names_host(cert: &Cert, host: &[u8]) -> bool {
    let mut b = cert.san;
    while let Some((name, rest)) = tlv(b) {
        b = rest;
        if name.tag == 0x82 && host_matches(name.body, host) {
            return true;
        }
    }
    false
}

/// Trusted roots: (subject DER, SPKI DER).
fn roots(store: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let ok = store.starts_with(b"SRT1");
    let count = if ok { (store[4] as usize) << 8 | store[5] as usize } else { 0 };
    let mut at = 6;
    (0..count).map_while(move |_| {
        let sl = (*store.get(at)? as usize) << 8 | *store.get(at + 1)? as usize;
        let subject = store.get(at + 2..at + 2 + sl)?;
        at += 2 + sl;
        let kl = (*store.get(at)? as usize) << 8 | *store.get(at + 1)? as usize;
        let spki = store.get(at + 2..at + 2 + kl)?;
        at += 2 + kl;
        Some((subject, spki))
    })
}

/// Verify that `certificates` (leaf first, as the server sent them) chain
/// to a root in `store`, are valid at `now` and name `host`.
pub fn verify_chain(store: &[u8], host: &[u8], certificates: &[&[u8]], now: i64) -> Result<(), &'static str> {
    let leaf = parse(certificates.first().ok_or("the server sent no certificate")?)?;
    if now < leaf.not_before {
        return Err("the site's certificate is not valid yet (or the clock is wrong)");
    }
    if now > leaf.not_after {
        return Err("the site's certificate has expired");
    }
    if !names_host(&leaf, host) {
        return Err("the site's certificate is for a different name");
    }
    let mut current = leaf;
    for depth in 0..MAX_DEPTH {
        for (subject, spki) in roots(store) {
            if subject == current.issuer && verify_with(spki, current.alg, current.tbs, current.sig) {
                return Ok(());
            }
            if subject == current.subject && spki == current.spki {
                return Ok(()); // the server sent the trusted root itself
            }
        }
        let next = certificates[1..].iter().filter_map(|der| parse(der).ok()).find(|c| {
            c.subject == current.issuer
                && c.ca
                && c.cert_sign != Some(false)
                && c.path_len.map_or(true, |p| depth as u32 <= p)
                && now >= c.not_before
                && now <= c.not_after
                && verify_with(c.spki, current.alg, current.tbs, current.sig)
        });
        match next {
            Some(c) => current = c,
            None => return Err("the site's certificate is not signed by a trusted authority"),
        }
    }
    Err("the certificate chain is too long")
}

/// Check a TLS 1.3 CertificateVerify signature with the leaf's key.
pub fn verify_handshake_signature(leaf: &[u8], scheme: u16, content: &[u8], sig: &[u8]) -> Result<(), &'static str> {
    let cert = parse(leaf)?;
    let alg = match scheme {
        0x0403 => SigAlg::Ecdsa(HashAlg::Sha256),
        0x0503 => SigAlg::Ecdsa(HashAlg::Sha384),
        0x0804 => SigAlg::RsaPss(HashAlg::Sha256),
        0x0805 => SigAlg::RsaPss(HashAlg::Sha384),
        0x0806 => SigAlg::RsaPss(HashAlg::Sha512),
        _ => return Err("unsupported CertificateVerify scheme"),
    };
    // ecdsa_secp256r1_sha256 needs a P-256 key and secp384r1 a P-384 key.
    match (key(cert.spki), scheme) {
        (Some(Key::Ec { curve: ecdsa::Curve::P256, .. }), 0x0403) | (Some(Key::Ec { curve: ecdsa::Curve::P384, .. }), 0x0503) => {}
        (Some(Key::Rsa { .. }), 0x0804..=0x0806) => {}
        _ => return Err("the server signed with a scheme that does not match its key"),
    }
    if verify_with(cert.spki, alg, content, sig) {
        Ok(())
    } else {
        Err("the server could not prove it owns its certificate")
    }
}

/// The verifier HTTPS uses: Mozilla's roots and the current time.
pub struct WebVerifier {
    pub now: i64,
}

impl super::tls::Verifier for WebVerifier {
    fn chain(&mut self, host: &[u8], certificates: &[&[u8]]) -> Result<(), &'static str> {
        verify_chain(ROOTS, host, certificates, self.now)
    }
    fn signature(&mut self, leaf: &[u8], scheme: u16, content: &[u8], signature: &[u8]) -> Result<(), &'static str> {
        verify_handshake_signature(leaf, scheme, content, signature)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hex;
    use std::vec::Vec;

    /// Captured on 2026-12-01 with Python's ssl; "now" is that moment.
    const NOW: i64 = 1_796_109_918;

    fn chain(bytes: &[u8]) -> Vec<&[u8]> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + 3 <= bytes.len() {
            let n = (bytes[at] as usize) << 16 | (bytes[at + 1] as usize) << 8 | bytes[at + 2] as usize;
            out.push(&bytes[at + 3..at + 3 + n]);
            at += 3 + n;
        }
        out
    }

    const SITES: [(&str, &[u8]); 4] = [
        ("www.wikipedia.org", include_bytes!("testdata/chains/www.wikipedia.org.bin")),
        ("example.com", include_bytes!("testdata/chains/example.com.bin")),
        ("github.com", include_bytes!("testdata/chains/github.com.bin")),
        ("www.google.com", include_bytes!("testdata/chains/www.google.com.bin")),
    ];

    #[test]
    fn real_chains_verify_to_mozilla_roots() {
        assert!(roots(ROOTS).count() >= 100);
        for (host, bytes) in SITES {
            let c = chain(bytes);
            assert_eq!(verify_chain(ROOTS, host.as_bytes(), &c, NOW), Ok(()), "{host}");
        }
        // Wikipedia's wildcard covers other single-label subdomains.
        let c = chain(SITES[0].1);
        assert_eq!(verify_chain(ROOTS, b"en.wikipedia.org", &c, NOW), Ok(()));
    }

    #[test]
    fn bad_chains_are_refused() {
        let c = chain(SITES[1].1);
        assert_eq!(verify_chain(ROOTS, b"example.org", &c, NOW).err(), Some("the site's certificate is for a different name"));
        assert_eq!(verify_chain(ROOTS, b"example.com", &c, NOW + 3 * 365 * 86400).err(), Some("the site's certificate has expired"));
        assert!(verify_chain(ROOTS, b"example.com", &c, NOW - 2 * 365 * 86400).is_err(), "not yet valid");
        // No trusted roots at all.
        assert_eq!(verify_chain(b"SRT1\0\0", b"example.com", &c, NOW).err(), Some("the site's certificate is not signed by a trusted authority"));
        // Only the leaf: the issuer is missing.
        assert!(verify_chain(ROOTS, b"example.com", &c[..1], NOW).is_err());
        // A tampered leaf (one byte of the signed part) breaks the signature.
        let mut leaf = c[0].to_vec();
        let at = leaf.len() / 2;
        leaf[at] ^= 1;
        let mut tampered = c.clone();
        tampered[0] = &leaf;
        assert!(verify_chain(ROOTS, b"example.com", &tampered, NOW).is_err());
    }

    #[test]
    fn host_names_match_strictly() {
        assert!(host_matches(b"*.wikipedia.org", b"en.wikipedia.org"));
        assert!(host_matches(b"Example.COM", b"example.com"));
        assert!(!host_matches(b"*.wikipedia.org", b"wikipedia.org"));
        assert!(!host_matches(b"*.wikipedia.org", b"a.b.wikipedia.org"));
        assert!(!host_matches(b"*.org", b"wikipedia.org"), "no wildcards over a public suffix label");
        assert!(!host_matches(b"f*.example.com", b"foo.example.com"));
        assert!(!host_matches(b"93.184.216.34", b"93.184.216.34"), "IP literals are not supported");
    }

    #[test]
    fn certificate_verify_signatures_check_scheme_and_key() {
        for line in include_str!("testdata/cv.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let scheme = u16::from_str_radix(f[0], 16).unwrap();
            let (leaf, content, sig) = (hex(f[1]), hex(f[2]), hex(f[3]));
            assert_eq!(verify_handshake_signature(&leaf, scheme, &content, &sig), Ok(()), "{}", f[0]);
            let mut other = content.clone();
            other[70] ^= 1;
            assert!(verify_handshake_signature(&leaf, scheme, &other, &sig).is_err());
            let wrong = if scheme == 0x0403 { 0x0804 } else { 0x0403 };
            assert!(verify_handshake_signature(&leaf, wrong, &content, &sig).is_err(), "scheme must match the key");
        }
    }
}
