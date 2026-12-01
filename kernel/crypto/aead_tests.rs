//! Cross-checks of both AEADs against an independent implementation
//! (Python's cryptography, i.e. OpenSSL) over many lengths.
use super::{aes, chacha, hex};

#[test]
fn aeads_agree_with_openssl_across_lengths() {
    for line in include_str!("testdata/aead_cross.txt").lines() {
        let f: std::vec::Vec<&str> = line.split(' ').collect();
        let key = hex(f[1]);
        let nonce: [u8; 12] = hex(f[2]).try_into().unwrap();
        let aad = if f[3] == "-" { std::vec::Vec::new() } else { hex(f[3]) };
        let plain = if f[4] == "-" { std::vec::Vec::new() } else { hex(f[4]) };
        let want = hex(f[5]);
        let mut data = plain.clone();
        let tag = if f[0] == "chacha" {
            chacha::seal(&key[..].try_into().unwrap(), &nonce, &aad, &mut data)
        } else {
            aes::seal(&key, &nonce, &aad, &mut data)
        };
        assert_eq!([&data[..], &tag[..]].concat(), want, "{line}");
        let ok = if f[0] == "chacha" {
            chacha::open(&key[..].try_into().unwrap(), &nonce, &aad, &mut data, &tag)
        } else {
            aes::open(&key, &nonce, &aad, &mut data, &tag)
        };
        assert!(ok && data == plain, "{line}");
    }
}
