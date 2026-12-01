//! A TLS 1.3 client (RFC 8446) as a pure state machine: bytes from the
//! server go in through `feed`, bytes for the server come out, and
//! decrypted application data is handed back. The caller moves the bytes
//! over TCP.
//!
//! Cipher suites: TLS_CHACHA20_POLY1305_SHA256 (preferred) and
//! TLS_AES_128_GCM_SHA256. Key exchange: X25519 only. No PSK, no 0-RTT,
//! no HelloRetryRequest. The server must present a certificate and prove it
//! with CertificateVerify; both checks go through the caller's `Verifier`
//! and cannot be skipped.
use crate::crypto::hmac::{self, Hmac};
use crate::crypto::sha2::{Hash, Sha256};
use crate::crypto::{aes, chacha, equal, x25519};

pub const CHACHA20_POLY1305_SHA256: u16 = 0x1303;
pub const AES_128_GCM_SHA256: u16 = 0x1301;
const OFFERED: [u16; 2] = [CHACHA20_POLY1305_SHA256, AES_128_GCM_SHA256];
/// Signature schemes we can verify (CertificateVerify and certificates).
pub const SCHEMES: [u16; 8] = [0x0403, 0x0503, 0x0804, 0x0805, 0x0806, 0x0401, 0x0501, 0x0601];

const RECORD_MAX: usize = 16384 + 256 + 5;
const HANDSHAKE_MAX: usize = 48 * 1024;
const LEAF_MAX: usize = 8192;
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91, 0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e,
    0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// Certificate checks the handshake requires. An implementation must
/// verify the chain to a trusted root, validity dates and the host name,
/// and the CertificateVerify signature with the leaf's public key.
pub trait Verifier {
    fn chain(&mut self, host: &[u8], certificates: &[&[u8]]) -> Result<(), &'static str>;
    fn signature(&mut self, leaf: &[u8], scheme: u16, content: &[u8], signature: &[u8]) -> Result<(), &'static str>;
}

#[derive(Clone, Copy)]
struct Keys {
    key: [u8; 32],
    iv: [u8; 12],
    seq: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Start,
    WaitServerHello,
    WaitEncrypted,
    Connected,
    Closed,
}

/// What one call to `feed` produced.
#[derive(Default, Debug)]
pub struct Progress {
    /// Bytes written to `out` that must be sent to the server.
    pub send: usize,
    /// Decrypted application bytes written to `app`.
    pub data: usize,
}

pub struct Client {
    host: [u8; 255],
    host_len: usize,
    random: [u8; 32],
    secret: [u8; 32],
    pub suite: u16,
    pub state: State,
    transcript: Sha256,
    hs: [u8; 32],
    c_hs: [u8; 32],
    s_hs: [u8; 32],
    c_ap: [u8; 32],
    s_ap: [u8; 32],
    read: Option<Keys>,
    write: Option<Keys>,
    rbuf: [u8; RECORD_MAX],
    rlen: usize,
    hbuf: [u8; HANDSHAKE_MAX],
    hlen: usize,
    leaf: [u8; LEAF_MAX],
    leaf_len: usize,
    certified: bool,
    proven: bool,
}

fn put16(out: &mut [u8], at: &mut usize, v: u16) {
    out[*at..*at + 2].copy_from_slice(&v.to_be_bytes());
    *at += 2;
}

fn be16(b: &[u8]) -> usize {
    (b[0] as usize) << 8 | b[1] as usize
}

fn be24(b: &[u8]) -> usize {
    (b[0] as usize) << 16 | (b[1] as usize) << 8 | b[2] as usize
}

fn hash_of(t: &Sha256) -> [u8; 32] {
    let mut h = [0u8; 32];
    t.clone().finish(&mut h);
    h
}

fn derive(secret: &[u8], label: &[u8], context: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    hmac::expand_label::<Sha256>(secret, label, context, &mut out);
    out
}

fn empty_hash() -> [u8; 32] {
    let mut h = [0u8; 32];
    Sha256::digest(b"", &mut h);
    h
}

impl Client {
    /// An idle client, for static storage (it is about 75 KiB).
    pub const EMPTY: Client = Client {
        host: [0; 255],
        host_len: 0,
        random: [0; 32],
        secret: [0; 32],
        suite: 0,
        state: State::Start,
        transcript: Sha256::INIT,
        hs: [0; 32],
        c_hs: [0; 32],
        s_hs: [0; 32],
        c_ap: [0; 32],
        s_ap: [0; 32],
        read: None,
        write: None,
        rbuf: [0; RECORD_MAX],
        rlen: 0,
        hbuf: [0; HANDSHAKE_MAX],
        hlen: 0,
        leaf: [0; LEAF_MAX],
        leaf_len: 0,
        certified: false,
        proven: false,
    };

    /// `random` and `secret` must come from a good random source.
    pub fn new(host: &[u8], random: [u8; 32], secret: [u8; 32]) -> Self {
        let mut c = Self::EMPTY;
        c.restart(host, random, secret);
        c
    }

    /// Reset in place for a new connection to `host`.
    pub fn restart(&mut self, host: &[u8], random: [u8; 32], secret: [u8; 32]) {
        let n = host.len().min(255);
        self.host[..n].copy_from_slice(&host[..n]);
        self.host_len = n;
        self.random = random;
        self.secret = secret;
        self.suite = 0;
        self.state = State::Start;
        self.transcript = Sha256::INIT;
        for k in [&mut self.hs, &mut self.c_hs, &mut self.s_hs, &mut self.c_ap, &mut self.s_ap] {
            *k = [0; 32];
        }
        self.read = None;
        self.write = None;
        self.rlen = 0;
        self.hlen = 0;
        self.leaf_len = 0;
        self.certified = false;
        self.proven = false;
    }

    pub fn host(&self) -> &[u8] {
        &self.host[..self.host_len]
    }

    /// Write the ClientHello record into `out`; returns its length.
    pub fn hello(&mut self, out: &mut [u8]) -> usize {
        let host_len = self.host_len;
        let mut m = [0u8; 512];
        let mut at = 4;
        put16(&mut m, &mut at, 0x0303);
        m[at..at + 32].copy_from_slice(&self.random);
        at += 32;
        m[at] = 0; // empty legacy session id
        at += 1;
        put16(&mut m, &mut at, (OFFERED.len() * 2) as u16);
        for s in OFFERED {
            put16(&mut m, &mut at, s);
        }
        m[at..at + 2].copy_from_slice(&[1, 0]);
        at += 2;
        let ext_at = at;
        at += 2;
        // server_name
        put16(&mut m, &mut at, 0);
        put16(&mut m, &mut at, (host_len + 5) as u16);
        put16(&mut m, &mut at, (host_len + 3) as u16);
        m[at] = 0;
        at += 1;
        put16(&mut m, &mut at, host_len as u16);
        m[at..at + host_len].copy_from_slice(&self.host[..host_len]);
        at += host_len;
        // supported_groups: x25519
        for v in [10u16, 4, 2, 0x001d] {
            put16(&mut m, &mut at, v);
        }
        // signature_algorithms
        put16(&mut m, &mut at, 13);
        put16(&mut m, &mut at, (2 + SCHEMES.len() * 2) as u16);
        put16(&mut m, &mut at, (SCHEMES.len() * 2) as u16);
        for s in SCHEMES {
            put16(&mut m, &mut at, s);
        }
        // supported_versions: TLS 1.3
        put16(&mut m, &mut at, 43);
        put16(&mut m, &mut at, 3);
        m[at] = 2;
        at += 1;
        put16(&mut m, &mut at, 0x0304);
        // key_share: x25519
        let public = x25519::x25519(&self.secret, &x25519::BASE);
        for v in [51u16, 38, 36, 0x001d, 32] {
            put16(&mut m, &mut at, v);
        }
        m[at..at + 32].copy_from_slice(&public);
        at += 32;
        let ext_len = (at - ext_at - 2) as u16;
        m[ext_at..ext_at + 2].copy_from_slice(&ext_len.to_be_bytes());
        let body = at - 4;
        m[0] = 1;
        m[1..4].copy_from_slice(&[(body >> 16) as u8, (body >> 8) as u8, body as u8]);
        self.transcript.update(&m[..at]);
        self.state = State::WaitServerHello;
        out[..5].copy_from_slice(&[22, 3, 1, (at >> 8) as u8, at as u8]);
        out[5..5 + at].copy_from_slice(&m[..at]);
        5 + at
    }

    fn keys(&self, secret: &[u8; 32]) -> Keys {
        let mut k = Keys { key: [0; 32], iv: [0; 12], seq: 0 };
        let len = if self.suite == AES_128_GCM_SHA256 { 16 } else { 32 };
        hmac::expand_label::<Sha256>(secret, b"key", b"", &mut k.key[..len]);
        hmac::expand_label::<Sha256>(secret, b"iv", b"", &mut k.iv);
        k
    }

    fn nonce(k: &Keys) -> [u8; 12] {
        let mut n = k.iv;
        for (i, b) in k.seq.to_be_bytes().iter().enumerate() {
            n[4 + i] ^= b;
        }
        n
    }

    /// Encrypt `data` as one record of `kind` into `out`; returns its length.
    fn seal_record(&mut self, kind: u8, data: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
        let suite = self.suite;
        let k = self.write.as_mut().ok_or("no write keys yet")?;
        let len = data.len() + 1 + 16;
        if data.len() > 16384 || out.len() < 5 + len {
            return Err("record too large");
        }
        let header = [23, 3, 3, (len >> 8) as u8, len as u8];
        out[..5].copy_from_slice(&header);
        out[5..5 + data.len()].copy_from_slice(data);
        out[5 + data.len()] = kind;
        let nonce = Self::nonce(k);
        let body = &mut out[5..5 + data.len() + 1];
        let tag = if suite == AES_128_GCM_SHA256 {
            aes::seal(&k.key[..16], &nonce, &header, body)
        } else {
            chacha::seal(&k.key, &nonce, &header, body)
        };
        out[5 + data.len() + 1..5 + len].copy_from_slice(&tag);
        k.seq += 1;
        Ok(5 + len)
    }

    /// Encrypt application data for the server.
    pub fn seal(&mut self, data: &[u8], out: &mut [u8]) -> Result<usize, &'static str> {
        if self.state != State::Connected {
            return Err("the TLS connection is not established");
        }
        let mut sent = 0;
        for chunk in data.chunks(16384) {
            sent += self.seal_record(23, chunk, &mut out[sent..])?;
        }
        Ok(sent)
    }

    /// Feed bytes received from the server.
    pub fn feed(&mut self, mut input: &[u8], verifier: &mut dyn Verifier, out: &mut [u8], app: &mut [u8]) -> Result<Progress, &'static str> {
        let mut progress = Progress::default();
        while !input.is_empty() || self.complete_record().is_some() {
            if let Some(len) = self.complete_record() {
                let mut record = [0u8; RECORD_MAX];
                record[..len].copy_from_slice(&self.rbuf[..len]);
                self.rbuf.copy_within(len..self.rlen, 0);
                self.rlen -= len;
                let r = self.record(&mut record[..len], verifier, &mut out[progress.send..], &mut app[progress.data..]);
                match r {
                    Ok(p) => {
                        progress.send += p.send;
                        progress.data += p.data;
                    }
                    Err(e) => {
                        self.state = State::Closed;
                        return Err(e);
                    }
                }
                continue;
            }
            let n = input.len().min(RECORD_MAX - self.rlen);
            self.rbuf[self.rlen..self.rlen + n].copy_from_slice(&input[..n]);
            self.rlen += n;
            input = &input[n..];
            if self.complete_record().is_none() && n == 0 {
                return Err("oversized TLS record");
            }
        }
        Ok(progress)
    }

    fn complete_record(&self) -> Option<usize> {
        if self.rlen < 5 {
            return None;
        }
        let len = 5 + be16(&self.rbuf[3..5]);
        (self.rlen >= len).then_some(len)
    }

    fn record(&mut self, record: &mut [u8], verifier: &mut dyn Verifier, out: &mut [u8], app: &mut [u8]) -> Result<Progress, &'static str> {
        let (kind, body_len) = (record[0], record.len() - 5);
        if body_len > 16384 + 256 {
            return Err("record overflow");
        }
        match (kind, self.read.is_some()) {
            (20, _) => return Ok(Progress::default()), // middlebox-compatibility ChangeCipherSpec
            (21, false) => return Err(alert_text(record.get(6).copied().unwrap_or(0))),
            (22, false) => {
                let (header, body) = record.split_at_mut(5);
                let _ = header;
                return self.handshake_bytes(body, verifier, out);
            }
            (23, true) => {}
            _ => return Err("unexpected TLS record"),
        }
        // Decrypt.
        let suite = self.suite;
        let k = self.read.as_mut().unwrap();
        if body_len < 17 {
            return Err("short encrypted record");
        }
        let mut header = [0u8; 5];
        header.copy_from_slice(&record[..5]);
        let nonce = Self::nonce(k);
        let (body, tag) = record[5..].split_at_mut(body_len - 16);
        let ok = if suite == AES_128_GCM_SHA256 {
            aes::open(&k.key[..16], &nonce, &header, body, tag)
        } else {
            chacha::open(&k.key, &nonce, &header, body, tag)
        };
        if !ok {
            return Err("a TLS record failed its integrity check");
        }
        k.seq += 1;
        let Some(end) = body.iter().rposition(|&b| b != 0) else {
            return Err("encrypted record without a content type");
        };
        let (inner, content) = (body[end], &mut body[..end]);
        match inner {
            22 => self.handshake_bytes(content, verifier, out),
            23 if self.state == State::Connected => {
                if app.len() < content.len() {
                    return Err("application buffer full");
                }
                app[..content.len()].copy_from_slice(content);
                Ok(Progress { send: 0, data: content.len() })
            }
            21 => {
                if content.get(1) == Some(&0) {
                    self.state = State::Closed;
                    Ok(Progress::default())
                } else {
                    Err(alert_text(content.get(1).copied().unwrap_or(0)))
                }
            }
            _ => Err("unexpected inner TLS content"),
        }
    }

    fn handshake_bytes(&mut self, data: &[u8], verifier: &mut dyn Verifier, out: &mut [u8]) -> Result<Progress, &'static str> {
        if self.hlen + data.len() > HANDSHAKE_MAX {
            return Err("handshake message too large");
        }
        self.hbuf[self.hlen..self.hlen + data.len()].copy_from_slice(data);
        self.hlen += data.len();
        let mut progress = Progress::default();
        loop {
            if self.hlen < 4 {
                break;
            }
            let len = 4 + be24(&self.hbuf[1..4]);
            if self.hlen < len {
                break;
            }
            let mut msg = [0u8; HANDSHAKE_MAX];
            msg[..len].copy_from_slice(&self.hbuf[..len]);
            self.hbuf.copy_within(len..self.hlen, 0);
            self.hlen -= len;
            progress.send += self.message(&msg[..len], verifier, &mut out[progress.send..])?;
        }
        Ok(progress)
    }

    fn message(&mut self, m: &[u8], verifier: &mut dyn Verifier, out: &mut [u8]) -> Result<usize, &'static str> {
        let (kind, body) = (m[0], &m[4..]);
        match (self.state, kind) {
            (State::WaitServerHello, 2) => {
                self.server_hello(body)?;
                self.transcript.update(m);
                self.handshake_keys(body)?;
                Ok(0)
            }
            (State::WaitEncrypted, 8) => {
                self.transcript.update(m);
                Ok(0)
            }
            (State::WaitEncrypted, 11) if !self.certified => {
                self.certificate(body, verifier)?;
                self.transcript.update(m);
                Ok(0)
            }
            (State::WaitEncrypted, 15) if self.certified && !self.proven => {
                if body.len() < 4 || body.len() < 4 + be16(&body[2..4]) {
                    return Err("malformed CertificateVerify");
                }
                let scheme = be16(body) as u16;
                if !matches!(scheme, 0x0403 | 0x0503 | 0x0804 | 0x0805 | 0x0806) {
                    return Err("CertificateVerify uses a scheme TLS 1.3 forbids");
                }
                let mut content = [0u8; 64 + 34 + 32];
                content[..64].fill(0x20);
                content[64..97].copy_from_slice(b"TLS 1.3, server CertificateVerify");
                content[97] = 0;
                content[98..].copy_from_slice(&hash_of(&self.transcript));
                verifier.signature(&self.leaf[..self.leaf_len], scheme, &content, &body[4..4 + be16(&body[2..4])])?;
                self.proven = true;
                self.transcript.update(m);
                Ok(0)
            }
            (State::WaitEncrypted, 20) => {
                if !(self.certified && self.proven) {
                    return Err("the server did not prove its identity with a certificate");
                }
                let key = derive(&self.s_hs, b"finished", b"");
                let mut expected = [0u8; 32];
                Hmac::<Sha256>::mac(&key, &hash_of(&self.transcript), &mut expected);
                if !equal(&expected, body) {
                    return Err("the server's Finished message is wrong");
                }
                self.transcript.update(m);
                self.finish(out)
            }
            (State::Connected, 4) => Ok(0), // NewSessionTicket: no resumption
            (State::Connected, 24) => {
                // KeyUpdate: new read keys; answer if the server asked.
                self.s_ap = derive(&self.s_ap, b"traffic upd", b"");
                self.read = Some(self.keys(&self.s_ap.clone()));
                if body.first() == Some(&1) {
                    let sent = self.seal_record(22, &[24, 0, 0, 1, 0], out)?;
                    self.c_ap = derive(&self.c_ap, b"traffic upd", b"");
                    self.write = Some(self.keys(&self.c_ap.clone()));
                    return Ok(sent);
                }
                Ok(0)
            }
            _ => Err("unexpected TLS handshake message"),
        }
    }

    fn server_hello(&mut self, b: &[u8]) -> Result<(), &'static str> {
        let bad = "malformed ServerHello";
        if b.len() < 38 {
            return Err(bad);
        }
        if b[2..34] == HRR_RANDOM {
            return Err("the server asked for a HelloRetryRequest, which is not supported");
        }
        let sid = b[34] as usize;
        let mut at = 35 + sid;
        let suite = be16(b.get(at..at + 2).ok_or(bad)?) as u16;
        if !OFFERED.contains(&suite) {
            return Err("the server chose a cipher suite we did not offer");
        }
        self.suite = suite;
        at += 3;
        let end = at + 2 + be16(b.get(at..at + 2).ok_or(bad)?);
        at += 2;
        let (mut version, mut share) = (false, false);
        while at + 4 <= end.min(b.len()) {
            let (t, l) = (be16(&b[at..]), be16(&b[at + 2..]));
            let v = b.get(at + 4..at + 4 + l).ok_or(bad)?;
            match t {
                43 => version = v == [3, 4],
                51 if l == 36 && be16(v) == 0x001d && be16(&v[2..]) == 32 => {
                    self.hs[..].copy_from_slice(&v[4..36]); // stash the server share
                    share = true;
                }
                _ => {}
            }
            at += 4 + l;
        }
        if !version {
            return Err("the server does not speak TLS 1.3");
        }
        if !share {
            return Err("the server did not send an X25519 key share");
        }
        Ok(())
    }

    fn handshake_keys(&mut self, _body: &[u8]) -> Result<(), &'static str> {
        let server_public = self.hs;
        let shared = x25519::x25519(&self.secret, &server_public);
        if shared == [0; 32] {
            return Err("the server's key share is invalid");
        }
        self.secret = [0; 32];
        let mut early = [0u8; 32];
        hmac::extract::<Sha256>(&[], &[0; 32], &mut early);
        let derived = derive(&early, b"derived", &empty_hash());
        hmac::extract::<Sha256>(&derived, &shared, &mut self.hs);
        let th = hash_of(&self.transcript);
        self.c_hs = derive(&self.hs, b"c hs traffic", &th);
        self.s_hs = derive(&self.hs, b"s hs traffic", &th);
        self.read = Some(self.keys(&self.s_hs.clone()));
        self.write = Some(self.keys(&self.c_hs.clone()));
        self.state = State::WaitEncrypted;
        Ok(())
    }

    fn certificate(&mut self, b: &[u8], verifier: &mut dyn Verifier) -> Result<(), &'static str> {
        let bad = "malformed Certificate message";
        let ctx = *b.first().ok_or(bad)? as usize;
        let mut at = 1 + ctx;
        let end = at + 3 + be24(b.get(at..at + 3).ok_or(bad)?);
        at += 3;
        let mut certs: [&[u8]; 8] = [&[]; 8];
        let mut n = 0;
        while at < end.min(b.len()) {
            let len = be24(b.get(at..at + 3).ok_or(bad)?);
            let cert = b.get(at + 3..at + 3 + len).ok_or(bad)?;
            at += 3 + len;
            let ext = be16(b.get(at..at + 2).ok_or(bad)?);
            at += 2 + ext;
            if n < certs.len() {
                certs[n] = cert;
                n += 1;
            }
        }
        if n == 0 {
            return Err("the server sent no certificate");
        }
        if certs[0].len() > LEAF_MAX {
            return Err("the server's certificate is too large");
        }
        let host = self.host;
        verifier.chain(&host[..self.host_len], &certs[..n])?;
        self.leaf[..certs[0].len()].copy_from_slice(certs[0]);
        self.leaf_len = certs[0].len();
        self.certified = true;
        Ok(())
    }

    fn finish(&mut self, out: &mut [u8]) -> Result<usize, &'static str> {
        let through_server = hash_of(&self.transcript);
        let derived = derive(&self.hs, b"derived", &empty_hash());
        let mut master = [0u8; 32];
        hmac::extract::<Sha256>(&derived, &[0; 32], &mut master);
        self.c_ap = derive(&master, b"c ap traffic", &through_server);
        self.s_ap = derive(&master, b"s ap traffic", &through_server);
        let key = derive(&self.c_hs, b"finished", b"");
        let mut verify = [0u8; 32];
        Hmac::<Sha256>::mac(&key, &through_server, &mut verify);
        let mut msg = [0u8; 36];
        msg[..4].copy_from_slice(&[20, 0, 0, 32]);
        msg[4..].copy_from_slice(&verify);
        let sent = self.seal_record(22, &msg, out)?;
        self.transcript.update(&msg);
        self.read = Some(self.keys(&self.s_ap.clone()));
        self.write = Some(self.keys(&self.c_ap.clone()));
        self.hs = [0; 32];
        self.state = State::Connected;
        Ok(sent)
    }

    #[cfg(test)]
    fn secrets(&self) -> ([u8; 32], [u8; 32], [u8; 32], [u8; 32]) {
        (self.c_hs, self.s_hs, self.c_ap, self.s_ap)
    }
}

fn alert_text(code: u8) -> &'static str {
    match code {
        0 => "the server closed the connection",
        40 => "the server refused the handshake (handshake_failure)",
        42 | 43 | 44 | 45 | 46 => "the server rejected a certificate",
        70 => "the server does not support TLS 1.3 (protocol_version)",
        80 => "the server reported an internal error",
        112 => "the server does not know this host name (unrecognized_name)",
        _ => "the server sent a TLS alert",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hex;
    use std::boxed::Box;
    use std::vec::Vec;

    fn fixture(name: &str) -> Vec<u8> {
        let line = include_str!("testdata_rfc8448.txt").lines().find(|l| l.starts_with(&(name.to_string() + " "))).unwrap();
        hex(line.split(' ').nth(1).unwrap())
    }

    /// Accepts the RFC's self-signed test certificate and records what it saw.
    #[derive(Default)]
    struct Trusting {
        certs: usize,
        scheme: u16,
        refuse_chain: bool,
    }

    impl Verifier for Trusting {
        fn chain(&mut self, host: &[u8], certificates: &[&[u8]]) -> Result<(), &'static str> {
            assert_eq!(host, b"server");
            self.certs = certificates.len();
            if self.refuse_chain {
                Err("untrusted test certificate")
            } else {
                Ok(())
            }
        }
        fn signature(&mut self, leaf: &[u8], scheme: u16, content: &[u8], signature: &[u8]) -> Result<(), &'static str> {
            assert!(leaf.len() > 100 && content.starts_with(&[0x20; 64]) && signature.len() == 128);
            self.scheme = scheme;
            Ok(())
        }
    }

    /// A client whose ClientHello is RFC 8448's, so the server's real
    /// recorded replies can be fed to it.
    fn rfc_client() -> Box<Client> {
        let mut c = Box::new(Client::new(b"server", [0; 32], fixture("client_private").try_into().unwrap()));
        c.transcript.update(&fixture("client_hello"));
        c.state = State::WaitServerHello;
        c
    }

    fn record(kind: u8, body: &[u8]) -> Vec<u8> {
        [&[kind, 3, 3, (body.len() >> 8) as u8, body.len() as u8][..], body].concat()
    }

    #[test]
    fn handshake_and_data_match_rfc_8448_byte_for_byte() {
        let mut c = rfc_client();
        let mut v = Trusting::default();
        let (mut out, mut app) = (vec![0u8; 4096], vec![0u8; 4096]);
        let p = c.feed(&record(22, &fixture("server_hello")), &mut v, &mut out, &mut app).unwrap();
        assert_eq!((p.send, c.state, c.suite), (0, State::WaitEncrypted, AES_128_GCM_SHA256));
        assert_eq!(c.secrets().0.to_vec(), fixture("c_hs"));
        assert_eq!(c.secrets().1.to_vec(), fixture("s_hs"));
        // The server's encrypted flight, delivered in awkward pieces.
        let flight = fixture("server_flight");
        let mut sent = 0;
        for piece in flight.chunks(97) {
            sent += c.feed(piece, &mut v, &mut out[sent..], &mut app).unwrap().send;
        }
        assert_eq!((v.certs, v.scheme), (1, 0x0804), "the chain and rsa_pss_rsae_sha256 signature were checked");
        assert_eq!(c.state, State::Connected);
        assert_eq!(c.secrets().2.to_vec(), fixture("c_ap"));
        assert_eq!(c.secrets().3.to_vec(), fixture("s_ap"));
        assert_eq!(out[..sent].to_vec(), fixture("client_finished_record"), "our Finished is the RFC's");
        // NewSessionTicket is accepted and ignored; then application data both ways.
        assert_eq!(c.feed(&fixture("server_ticket_record"), &mut v, &mut out, &mut app).unwrap().data, 0);
        let n = c.seal(&fixture("client_app_payload"), &mut out).unwrap();
        assert_eq!(out[..n].to_vec(), fixture("client_app_record"));
        let p = c.feed(&fixture("server_app_record"), &mut v, &mut out, &mut app).unwrap();
        assert_eq!(app[..p.data].to_vec(), fixture("server_app_payload"));
    }

    #[test]
    fn certificate_failures_and_tampering_stop_the_handshake() {
        let (mut out, mut app) = (vec![0u8; 4096], vec![0u8; 4096]);
        // A verifier that rejects the chain: no Finished is ever sent.
        let mut c = rfc_client();
        let mut v = Trusting { refuse_chain: true, ..Default::default() };
        c.feed(&record(22, &fixture("server_hello")), &mut v, &mut out, &mut app).unwrap();
        assert_eq!(c.feed(&fixture("server_flight"), &mut v, &mut out, &mut app).err(), Some("untrusted test certificate"));
        assert_eq!(c.state, State::Closed);
        assert!(c.seal(b"GET /", &mut out).is_err());
        // One flipped bit in the encrypted flight fails the integrity check.
        let mut c = rfc_client();
        let mut v = Trusting::default();
        c.feed(&record(22, &fixture("server_hello")), &mut v, &mut out, &mut app).unwrap();
        let mut flight = fixture("server_flight");
        flight[300] ^= 4;
        assert_eq!(c.feed(&flight, &mut v, &mut out, &mut app).err(), Some("a TLS record failed its integrity check"));
    }

    #[test]
    fn our_client_hello_is_well_formed() {
        let mut c = Box::new(Client::new(b"example.org", [7; 32], [9; 32]));
        let mut out = [0u8; 600];
        let n = c.hello(&mut out);
        assert_eq!(&out[..3], &[22, 3, 1]);
        assert_eq!(be16(&out[3..5]) + 5, n);
        assert_eq!(out[5], 1);
        assert_eq!(be24(&out[6..9]) + 9, n);
        let body = &out[..n];
        assert!(body.windows(11).any(|w| w == b"example.org"), "SNI");
        assert!(body.windows(5).any(|w| w == [0, 43, 0, 3, 2]), "supported_versions");
        let public = x25519::x25519(&[9; 32], &x25519::BASE);
        assert!(body.windows(32).any(|w| w == public), "key share");
        assert_eq!(c.state, State::WaitServerHello);
    }
}
