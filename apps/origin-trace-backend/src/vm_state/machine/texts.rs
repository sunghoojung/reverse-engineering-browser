//! The texts of a run, each once. One that grew out of an earlier one is stored as
//! what was added, so a log of a megabyte that gets a letter at every step stays
//! small.
use super::super::{
    column::{Column, Writer},
    file::Result,
};

/// Bytes of two texts that are compared.
const LOOKED: u64 = 64 << 10;

#[derive(Clone, Copy)]
struct Text {
    at: u64,
    own: u64,
    /// Bytes with those of the texts before it.
    all: u64,
    before: u32,
}

pub struct Texts {
    texts: Vec<Text>,
    bytes: Column<u8>,
}

#[derive(Default)]
pub(super) struct Making {
    texts: Vec<Text>,
    bytes: Writer<u8>,
}

impl Making {
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Starts a text, whose bytes come with `add`.
    pub fn start(&mut self, before: Option<u32>, own: u64) -> Option<()> {
        let earlier = match before {
            Some(number) => self.texts.get(number as usize)?.all,
            None => 0,
        };
        self.texts.push(Text {
            at: self.bytes.len() as u64,
            own,
            all: earlier.checked_add(own)?,
            before: before.unwrap_or(super::NONE),
        });
        Some(())
    }

    pub fn add(&mut self, bytes: &[u8]) -> Result<()> {
        Ok(self.bytes.extend(bytes)?)
    }

    pub fn finish(self) -> Result<Texts> {
        Ok(Texts {
            texts: self.texts,
            bytes: self.bytes.finish()?,
        })
    }
}

impl Texts {
    /// Bytes of a text.
    pub fn len(&self, number: u64) -> u64 {
        self.texts[number as usize].all
    }

    /// The first bytes of a text, UTF-8 in which a surrogate that stands alone has
    /// its three bytes.
    pub fn read(&self, number: u64, most: u64) -> Vec<u8> {
        let mut text = self.texts[number as usize];
        let mut out = vec![0; text.all.min(most) as usize];
        loop {
            let start = text.all - text.own;
            if start < out.len() as u64 {
                let to = &mut out[start as usize..];
                let count = to.len().min(text.own as usize);
                to[..count].copy_from_slice(&self.bytes[text.at as usize..][..count]);
            }
            if text.before == super::NONE {
                return out;
            }
            text = self.texts[text.before as usize];
        }
    }

    /// A text of at most `most` bytes for people: a surrogate that stands alone is
    /// a replacement sign, and the text is cut where a letter ends.
    pub fn shown(&self, number: u64, most: u64) -> String {
        let mut bytes = self.read(number, most);
        if self.len(number) > most {
            while bytes.last().is_some_and(|byte| byte & 0xc0 == 0x80) {
                bytes.pop();
            }
            if bytes.last().is_some_and(|byte| *byte >= 0xc0) {
                bytes.pop();
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Whether a text starts with another. Of long ones that did not grow out of each
    /// other only the lengths and the first bytes are compared.
    pub fn starts_with(&self, number: u64, other: u64) -> bool {
        let mut text = number;
        loop {
            if text == other {
                return true;
            }
            match self.texts[text as usize].before {
                super::NONE => break,
                before => text = before.into(),
            }
        }
        self.len(other) <= self.len(number)
            && self.read(number, self.len(other).min(LOOKED)) == self.read(other, LOOKED)
    }

    /// How many letters JavaScript counts in a text. `None` for one of more bytes than
    /// are worth reading for that.
    pub fn unit_count(&self, number: u64) -> Option<usize> {
        (self.len(number) <= 1 << 20).then(|| self.units(number).len())
    }

    /// One letter of a text, by its number.
    pub fn unit(&self, number: u64, at: u64) -> Option<u16> {
        // Each unit takes at least one byte, and at most three.
        let bytes = self.read(number, at.saturating_add(1).saturating_mul(3));
        if bytes.is_ascii() {
            return bytes.get(at as usize).map(|byte| u16::from(*byte));
        }
        units(&bytes).get(at as usize).copied()
    }

    /// The units JavaScript counts a text in.
    pub fn units(&self, number: u64) -> Vec<u16> {
        units(&self.read(number, u64::MAX))
    }
}

/// UTF-16 of UTF-8 whose lone surrogates have three bytes.
fn units(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let lead = bytes[at];
        let (count, mut code) = match lead {
            0..0x80 => (1, u32::from(lead)),
            0x80..0xe0 => (2, u32::from(lead & 0x1f)),
            0xe0..0xf0 => (3, u32::from(lead & 0x0f)),
            _ => (4, u32::from(lead & 0x07)),
        };
        for byte in bytes.iter().skip(at + 1).take(count - 1) {
            code = code << 6 | u32::from(byte & 0x3f);
        }
        if code >= 0x10000 {
            out.push((0xd7c0 + (code >> 10)) as u16);
            out.push((0xdc00 + (code & 0x3ff)) as u16);
        } else {
            out.push(code as u16);
        }
        at += count;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_grew_reads_whole_and_in_part() {
        let mut making = Making::default();
        for (before, own) in [(None, "ab"), (Some(0), "cé"), (Some(1), "\u{1f600}")] {
            making.start(before, own.len() as u64).unwrap();
            making.add(own.as_bytes()).unwrap();
        }
        assert!(making.start(Some(9), 0).is_none());
        let texts = making.finish().unwrap();
        assert_eq!(texts.read(2, u64::MAX), "abcé\u{1f600}".as_bytes());
        assert_eq!(texts.read(1, 1), b"a");
        assert_eq!(texts.shown(1, 4), "abc");
        assert_eq!(texts.shown(2, 7), "abcé");
        assert_eq!(
            texts.units(2),
            "abcé\u{1f600}".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(units(&[0xed, 0xa0, 0x80, b'x']), [0xd800, u16::from(b'x')]);
    }
}
