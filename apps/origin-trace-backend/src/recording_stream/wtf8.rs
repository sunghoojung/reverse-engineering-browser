//! The length in UTF-16 units of a `source_text` blob, counted while its bytes
//! stream past, and the check that they are the form the contract names:
//! UTF-8 in which a surrogate that stands alone is written as its three-byte
//! form. A pair of surrogates is one four-byte sequence, never two three-byte
//! ones, so a writer that mixed the two forms up is found here.
use sha2::{Digest, Sha256};

/// A decoder that takes the bytes of a blob in any pieces.
#[derive(Clone, Copy, Debug, Default)]
pub struct Utf16Count {
    /// Continuation bytes the sequence in progress still needs.
    need: u8,
    /// Length of the sequence in progress, lead byte included.
    len: u8,
    cp: u32,
    /// The last sequence was a three-byte high surrogate, so a three-byte low
    /// surrogate right after it is a pair written in the wrong form.
    after_high: bool,
    /// UTF-16 units of the sequences that are complete.
    pub units: u64,
    /// A surrogate stands alone somewhere in the text.
    pub lone: bool,
}

impl Utf16Count {
    /// Takes the next bytes; the error says what is wrong with the blob.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        for &b in bytes {
            if self.need == 0 {
                let (need, cp) = match b {
                    0x00..=0x7f => {
                        self.units += 1;
                        self.after_high = false;
                        continue;
                    }
                    0xc2..=0xdf => (1, u32::from(b & 0x1f)),
                    0xe0..=0xef => (2, u32::from(b & 0x0f)),
                    0xf0..=0xf4 => (3, u32::from(b & 0x07)),
                    _ => return Err("a byte that starts no UTF-8 sequence"),
                };
                (self.need, self.len, self.cp) = (need, need + 1, cp);
                continue;
            }
            if b & 0xc0 != 0x80 {
                return Err("a UTF-8 sequence cut by a byte that does not continue it");
            }
            self.cp = self.cp << 6 | u32::from(b & 0x3f);
            self.need -= 1;
            if self.need > 0 {
                continue;
            }
            let cp = self.cp;
            match self.len {
                3 if cp < 0x800 => return Err("an overlong three-byte sequence"),
                4 if !(0x1_0000..=0x10_ffff).contains(&cp) => {
                    return Err("a four-byte sequence outside the code points");
                }
                _ => {}
            }
            let three = self.len == 3;
            if three && (0xdc00..=0xdfff).contains(&cp) && self.after_high {
                return Err("a surrogate pair written as two three-byte sequences");
            }
            self.after_high = three && (0xd800..=0xdbff).contains(&cp);
            // A pair is one four-byte form and a pair in two three-byte forms
            // was refused above, so a surrogate in three bytes is alone.
            self.lone |= three && (0xd800..=0xdfff).contains(&cp);
            self.units += if cp >= 0x1_0000 { 2 } else { 1 };
        }
        Ok(())
    }

    /// Whether the bytes ended between sequences: the length in UTF-16 units
    /// and whether a surrogate stands alone.
    pub fn finish(&self) -> Result<(u64, bool), &'static str> {
        if self.need != 0 {
            return Err("the blob ends inside a UTF-8 sequence");
        }
        Ok((self.units, self.lone))
    }
}

/// The digest V8 gives a script: that of its UTF-16 units, the lower byte first.
/// The bytes are a `source_text` blob, which [`Utf16Count`] has checked.
pub fn utf16_sha256(text: &[u8]) -> String {
    let mut hasher = Sha256::new();
    let mut units = Vec::with_capacity(1 << 16);
    let mut at = 0;
    while at < text.len() {
        let next = |i: usize| u32::from(text.get(at + i).copied().unwrap_or(0) & 0x3f);
        let lead = u32::from(text[at]);
        let (len, cp) = match lead {
            0x00..=0x7f => (1, lead),
            0x80..=0xdf => (2, (lead & 0x1f) << 6 | next(1)),
            0xe0..=0xef => (3, (lead & 0x0f) << 12 | next(1) << 6 | next(2)),
            _ => (
                4,
                (lead & 0x07) << 18 | next(1) << 12 | next(2) << 6 | next(3),
            ),
        };
        at += len;
        // A surrogate that stands alone is its own unit.
        match cp.checked_sub(0x1_0000) {
            None => units.extend_from_slice(&(cp as u16).to_le_bytes()),
            Some(pair) => {
                units.extend_from_slice(&(0xd800 | (pair >> 10) as u16).to_le_bytes());
                units.extend_from_slice(&(0xdc00 | (pair & 0x3ff) as u16).to_le_bytes());
            }
        }
        if units.len() >= 1 << 16 {
            hasher.update(&units);
            units.clear();
        }
    }
    hasher.update(&units);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(bytes: &[u8]) -> Result<u64, &'static str> {
        let mut c = Utf16Count::default();
        c.feed(bytes)?;
        c.finish().map(|(units, _)| units)
    }

    #[test]
    fn counts_utf16_units() {
        assert_eq!(count(b""), Ok(0));
        assert_eq!(count(b"abc"), Ok(3));
        assert_eq!(count("é€".as_bytes()), Ok(2));
        assert_eq!(count("😀".as_bytes()), Ok(2));
        // A lone high and a lone low surrogate, each in its three-byte form.
        assert_eq!(count(&[0xed, 0xa0, 0x80]), Ok(1));
        assert_eq!(count(&[0xed, 0xb0, 0x80]), Ok(1));
        // A low surrogate and then a high one is two lone units.
        assert_eq!(count(&[0xed, 0xb0, 0x80, 0xed, 0xa0, 0x80]), Ok(2));
    }

    /// V8 digests the units, whatever form the stream keeps them in.
    #[test]
    fn digests_the_units_of_a_text() {
        let digest = |units: &[u16]| {
            let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
            format!("{:x}", Sha256::digest(bytes))
        };
        for text in ["", "abc", "é€ 😀 \u{10ffff}", &"é😀x".repeat(30_000)] {
            let units: Vec<u16> = text.encode_utf16().collect();
            assert_eq!(utf16_sha256(text.as_bytes()), digest(&units));
        }
        let lone = [b"a".as_slice(), &[0xed, 0xa0, 0xbd], b"b"].concat();
        assert_eq!(utf16_sha256(&lone), digest(&[0x61, 0xd83d, 0x62]));
    }

    #[test]
    fn refuses_what_is_not_the_form() {
        assert!(count(&[0xed, 0xa0, 0x80, 0xed, 0xb0, 0x80]).is_err());
        assert!(count(&[0xc0, 0x80]).is_err());
        assert!(count(&[0xe0, 0x80, 0x80]).is_err());
        assert!(count(&[0xf4, 0x90, 0x80, 0x80]).is_err());
        assert!(count(&[0xf0, 0x80, 0x80, 0x80]).is_err());
        assert!(count(&[0xe2, 0x82]).is_err());
        assert!(count(&[0xe2, 0x41, 0x41]).is_err());
        assert!(count(&[0x80]).is_err());
        assert!(count(&[0xff]).is_err());
    }

    #[test]
    fn a_sequence_may_span_pieces() {
        let mut c = Utf16Count::default();
        for b in "a€😀".as_bytes() {
            c.feed(&[*b]).unwrap();
        }
        assert_eq!(c.finish(), Ok((4, false)));
    }

    #[test]
    fn says_whether_a_surrogate_stands_alone() {
        let lone = |bytes: &[u8]| {
            let mut c = Utf16Count::default();
            c.feed(bytes).unwrap();
            c.finish().unwrap().1
        };
        assert!(!lone("a😀€".as_bytes()));
        assert!(lone(&[b'a', 0xed, 0xa0, 0x80]));
        assert!(lone(&[0xed, 0xb0, 0x80]));
        assert!(lone(&[0xed, 0xb0, 0x80, 0xed, 0xa0, 0x80]));
    }
}
