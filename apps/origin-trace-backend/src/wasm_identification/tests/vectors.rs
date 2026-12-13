//! The constant tables checked against independent implementations and known
//! vectors, so a table that matches real modules cannot drift silently.
use super::*;
use std::collections::BTreeSet;

/// Every SHA-2 table digests as the sha2 crate does, so a copied table
/// cannot drift silently.
#[test]
fn sha2_tables_reproduce_sha2_digests() {
    use sha2::Digest;
    use wasm_constants::{SHA224_H, SHA256_H, SHA256_K, SHA384_H, SHA512_H, SHA512_K};
    fn sha256(initial: &[u32; 8], message: &[u8], out: usize) -> Vec<u8> {
        let mut state = *initial;
        let mut data = message.to_vec();
        data.push(0x80);
        while data.len() % 64 != 56 {
            data.push(0);
        }
        data.extend(((message.len() as u64) * 8).to_be_bytes());
        for block in data.chunks(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut v = state;
            for i in 0..64 {
                let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
                let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
                let t1 = v[7]
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(SHA256_K[i])
                    .wrapping_add(w[i]);
                let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
                let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
                let t2 = s0.wrapping_add(maj);
                v = [
                    t1.wrapping_add(t2),
                    v[0],
                    v[1],
                    v[2],
                    v[3].wrapping_add(t1),
                    v[4],
                    v[5],
                    v[6],
                ];
            }
            for (slot, value) in state.iter_mut().zip(v) {
                *slot = slot.wrapping_add(value);
            }
        }
        state
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .take(out)
            .collect()
    }
    fn sha512(initial: &[u64; 8], message: &[u8], out: usize) -> Vec<u8> {
        let mut state = *initial;
        let mut data = message.to_vec();
        data.push(0x80);
        while data.len() % 128 != 112 {
            data.push(0);
        }
        data.extend(((message.len() as u128) * 8).to_be_bytes());
        for block in data.chunks(128) {
            let mut w = [0u64; 80];
            for i in 0..16 {
                w[i] = u64::from_be_bytes(block[i * 8..i * 8 + 8].try_into().unwrap());
            }
            for i in 16..80 {
                let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
                let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut v = state;
            for i in 0..80 {
                let s1 = v[4].rotate_right(14) ^ v[4].rotate_right(18) ^ v[4].rotate_right(41);
                let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
                let t1 = v[7]
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(SHA512_K[i])
                    .wrapping_add(w[i]);
                let s0 = v[0].rotate_right(28) ^ v[0].rotate_right(34) ^ v[0].rotate_right(39);
                let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
                let t2 = s0.wrapping_add(maj);
                v = [
                    t1.wrapping_add(t2),
                    v[0],
                    v[1],
                    v[2],
                    v[3].wrapping_add(t1),
                    v[4],
                    v[5],
                    v[6],
                ];
            }
            for (slot, value) in state.iter_mut().zip(v) {
                *slot = slot.wrapping_add(value);
            }
        }
        state
            .iter()
            .flat_map(|word| word.to_be_bytes())
            .take(out)
            .collect()
    }
    for message in [&b""[..], b"abc", &[0x5a; 200]] {
        assert_eq!(
            sha256(&SHA256_H, message, 32),
            sha2::Sha256::digest(message).to_vec()
        );
        assert_eq!(
            sha256(&SHA224_H, message, 28),
            sha2::Sha224::digest(message).to_vec()
        );
        assert_eq!(
            sha512(&SHA512_H, message, 64),
            sha2::Sha512::digest(message).to_vec()
        );
        assert_eq!(
            sha512(&SHA384_H, message, 48),
            sha2::Sha384::digest(message).to_vec()
        );
    }
}

#[test]
fn md5_crc_and_aes_tables_reproduce_known_vectors() {
    fn md5(message: &[u8]) -> String {
        const SHIFTS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
        let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
        let mut data = message.to_vec();
        data.push(0x80);
        while data.len() % 64 != 56 {
            data.push(0);
        }
        data.extend(((message.len() as u64) * 8).to_le_bytes());
        for block in data.chunks(64) {
            let m = (0..16)
                .map(|i| u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap()))
                .collect::<Vec<_>>();
            let [mut a, mut b, mut c, mut d] = state;
            for i in 0..64 {
                let (f, g) = match i / 16 {
                    0 => ((b & c) | (!b & d), i),
                    1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                    2 => (b ^ c ^ d, (3 * i + 5) % 16),
                    _ => (c ^ (b | !d), (7 * i) % 16),
                };
                let rotated = a
                    .wrapping_add(f)
                    .wrapping_add(wasm_constants::MD5_T[i])
                    .wrapping_add(m[g])
                    .rotate_left(SHIFTS[(i / 16) * 4 + i % 4]);
                (a, b, c, d) = (d, b.wrapping_add(rotated), b, c);
            }
            for (slot, value) in state.iter_mut().zip([a, b, c, d]) {
                *slot = slot.wrapping_add(value);
            }
        }
        hex::encode(
            state
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    }
    assert_eq!(md5(b""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    let check = |polynomial, reflected, init: u32, xorout: u32| {
        let table = wasm_constants::crc_table(polynomial, reflected);
        let mut crc = init;
        for byte in b"123456789" {
            crc = if reflected {
                (crc >> 8) ^ table[((crc ^ u32::from(*byte)) & 0xff) as usize]
            } else {
                (crc << 8) ^ table[(((crc >> 24) ^ u32::from(*byte)) & 0xff) as usize]
            };
        }
        crc ^ xorout
    };
    assert_eq!(check(0xedb8_8320, true, !0, !0), 0xcbf4_3926);
    assert_eq!(check(0x82f6_3b78, true, !0, !0), 0xe306_9283);
    assert_eq!(check(0x04c1_1db7, false, !0, !0), 0xfc89_1918);
    let sbox = wasm_constants::aes_sbox();
    assert_eq!(
        (sbox[0x00], sbox[0x01], sbox[0x53], sbox[0xff]),
        (0x63, 0x7c, 0xed, 0x16)
    );
    let te0 = &wasm_constants::catalog()
        .iter()
        .find(|set| set.id == "aes_te0")
        .unwrap()
        .values;
    let td0 = &wasm_constants::catalog()
        .iter()
        .find(|set| set.id == "aes_td0")
        .unwrap()
        .values;
    assert_eq!((te0[0], te0[1]), (0xc663_63a5, 0xf87c_7c84));
    assert_eq!(td0[0], 0x51f4_a750);
    // Each set id is unique, so a match names one set.
    let ids = wasm_constants::catalog()
        .iter()
        .map(|set| set.id)
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), wasm_constants::catalog().len());
}
