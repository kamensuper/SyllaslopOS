//! AES-128/256 (FIPS 197) and AES-GCM (NIST SP 800-38D).
//!
//! The S-box is a table lookup, so this AES is not hardened against cache
//! timing; TLS prefers ChaCha20-Poly1305 and uses AES-GCM only when a
//! server offers nothing else. GHASH multiplies bit by bit with masks.
use super::equal;

const SBOX: [u8; 256] = {
    // Generated at compile time from the multiplicative inverse in GF(2^8)
    // and the affine transform, rather than pasted.
    let mut s = [0u8; 256];
    let (mut p, mut q) = (1u8, 1u8);
    loop {
        // p *= 3
        p = p ^ (p << 1) ^ (if p & 0x80 != 0 { 0x1b } else { 0 });
        // q /= 3
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        s[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    s[0] = 0x63;
    s
};

fn xtime(x: u8) -> u8 {
    (x << 1) ^ (((x >> 7) & 1) * 0x1b)
}

pub struct Aes {
    rk: [[u8; 16]; 15],
    rounds: usize,
}

impl Aes {
    pub fn new(key: &[u8]) -> Self {
        let nk = key.len() / 4;
        assert!(nk == 4 || nk == 8, "AES-128 or AES-256");
        let rounds = nk + 6;
        let mut w = [[0u8; 4]; 60];
        for i in 0..nk {
            w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in nk..4 * (rounds + 1) {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [SBOX[t[1] as usize] ^ rcon, SBOX[t[2] as usize], SBOX[t[3] as usize], SBOX[t[0] as usize]];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = t.map(|b| SBOX[b as usize]);
            }
            for j in 0..4 {
                w[i][j] = w[i - nk][j] ^ t[j];
            }
        }
        let mut rk = [[0u8; 16]; 15];
        for r in 0..=rounds {
            for c in 0..4 {
                rk[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
            }
        }
        Self { rk, rounds }
    }

    pub fn encrypt(&self, b: &mut [u8; 16]) {
        for i in 0..16 {
            b[i] ^= self.rk[0][i];
        }
        for r in 1..=self.rounds {
            for x in b.iter_mut() {
                *x = SBOX[*x as usize];
            }
            // ShiftRows (column-major state).
            let s = *b;
            for c in 0..4 {
                for row in 0..4 {
                    b[4 * c + row] = s[4 * ((c + row) % 4) + row];
                }
            }
            if r != self.rounds {
                for c in 0..4 {
                    let col = [b[4 * c], b[4 * c + 1], b[4 * c + 2], b[4 * c + 3]];
                    let all = col[0] ^ col[1] ^ col[2] ^ col[3];
                    for row in 0..4 {
                        b[4 * c + row] = col[row] ^ all ^ xtime(col[row] ^ col[(row + 1) % 4]);
                    }
                }
            }
            for i in 0..16 {
                b[i] ^= self.rk[r][i];
            }
        }
    }
}

fn gmul(x: u128, y: u128) -> u128 {
    let (mut z, mut v) = (0u128, y);
    for i in 0..128 {
        let bit = (x >> (127 - i)) & 1;
        z ^= v & 0u128.wrapping_sub(bit);
        let lsb = v & 1;
        v = (v >> 1) ^ (0xe1u128 << 120 & 0u128.wrapping_sub(lsb));
    }
    z
}

fn ghash(h: u128, aad: &[u8], ct: &[u8]) -> u128 {
    let mut y = 0u128;
    for part in [aad, ct] {
        for chunk in part.chunks(16) {
            let mut b = [0u8; 16];
            b[..chunk.len()].copy_from_slice(chunk);
            y = gmul(y ^ u128::from_be_bytes(b), h);
        }
    }
    let lens = ((aad.len() as u128 * 8) << 64) | (ct.len() as u128 * 8);
    gmul(y ^ lens, h)
}

fn ctr(aes: &Aes, nonce: &[u8; 12], data: &mut [u8]) {
    for (i, chunk) in data.chunks_mut(16).enumerate() {
        let mut block = [0u8; 16];
        block[..12].copy_from_slice(nonce);
        block[12..].copy_from_slice(&(2 + i as u32).to_be_bytes());
        aes.encrypt(&mut block);
        for (b, k) in chunk.iter_mut().zip(block) {
            *b ^= k;
        }
    }
}

fn gcm_tag(aes: &Aes, nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let mut h = [0u8; 16];
    aes.encrypt(&mut h);
    let s = ghash(u128::from_be_bytes(h), aad, ct);
    let mut j0 = [0u8; 16];
    j0[..12].copy_from_slice(nonce);
    j0[15] = 1;
    aes.encrypt(&mut j0);
    (u128::from_be_bytes(j0) ^ s).to_be_bytes()
}

pub fn seal(key: &[u8], nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
    let aes = Aes::new(key);
    ctr(&aes, nonce, data);
    gcm_tag(&aes, nonce, aad, data)
}

pub fn open(key: &[u8], nonce: &[u8; 12], aad: &[u8], data: &mut [u8], expected: &[u8]) -> bool {
    let aes = Aes::new(key);
    if !equal(&gcm_tag(&aes, nonce, aad, data), expected) {
        return false;
    }
    ctr(&aes, nonce, data);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::hex;

    #[test]
    fn aes_matches_fips_197_and_gcm_matches_mcgrew_viega() {
        // FIPS 197 appendix C.1 and C.3.
        let mut b: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
        Aes::new(&hex("000102030405060708090a0b0c0d0e0f")).encrypt(&mut b);
        assert_eq!(b.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
        let mut b: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
        Aes::new(&hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")).encrypt(&mut b);
        assert_eq!(b.to_vec(), hex("8ea2b7ca516745bfeafc49904b496089"));
        // GCM spec test case 2: zero key, zero nonce, one zero block.
        let mut data = [0u8; 16];
        let t = seal(&[0u8; 16], &[0u8; 12], &[], &mut data);
        assert_eq!(data.to_vec(), hex("0388dace60b6a392f328c2b971b2fe78"));
        assert_eq!(t.to_vec(), hex("ab6e47d42cec13bdf53a67b21257bddf"));
    }
}
