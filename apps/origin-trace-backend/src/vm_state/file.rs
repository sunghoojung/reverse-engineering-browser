//! The numbers of a `states.bin`, read once from its front
//! (protocol/vm-states-v1.md).
use std::io::{self, Read};

pub const MAGIC: &[u8; 8] = b"REBSTAT1";
const BUFFER_BYTES: usize = 256 << 10;

/// Why a file of states could not be read.
#[derive(Debug)]
pub enum Unread {
    Io(io::Error),
    /// The file is not what the contract says, at this byte.
    Damaged {
        at: u64,
        what: &'static str,
    },
    /// It ends inside a record.
    Cut {
        at: u64,
    },
    /// More than the index has numbers for.
    TooMany(&'static str),
}

impl From<io::Error> for Unread {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the states could not be read: {error}"),
            Self::Damaged { at, what } => {
                write!(f, "the file of states is damaged at byte {at}: {what}")
            }
            Self::Cut { at } => write!(f, "the file of states ends inside a record at byte {at}"),
            Self::TooMany(what) => write!(f, "the states hold more than 4,294,967,294 {what}"),
        }
    }
}

pub type Result<T> = std::result::Result<T, Unread>;

pub struct Source<R> {
    from: R,
    buffer: Box<[u8]>,
    at: usize,
    end: usize,
    /// Bytes of the file before the buffer.
    before: u64,
}

impl<R: Read> Source<R> {
    pub fn new(from: R) -> Self {
        Self {
            from,
            buffer: vec![0; BUFFER_BYTES].into_boxed_slice(),
            at: 0,
            end: 0,
            before: 0,
        }
    }

    pub fn offset(&self) -> u64 {
        self.before + self.at as u64
    }

    pub fn damaged<T>(&self, what: &'static str) -> Result<T> {
        Err(Unread::Damaged {
            at: self.offset(),
            what,
        })
    }

    /// False at the end of the file.
    fn fill(&mut self) -> Result<bool> {
        self.before += self.end as u64;
        self.at = 0;
        self.end = loop {
            match self.from.read(&mut self.buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                other => break other?,
            }
        };
        Ok(self.end > 0)
    }

    /// The next byte, or `None` at the end of the file.
    pub fn next(&mut self) -> Result<Option<u8>> {
        if self.at == self.end && !self.fill()? {
            return Ok(None);
        }
        self.at += 1;
        Ok(Some(self.buffer[self.at - 1]))
    }

    pub fn byte(&mut self) -> Result<u8> {
        match self.next()? {
            Some(byte) => Ok(byte),
            None => Err(Unread::Cut { at: self.offset() }),
        }
    }

    pub fn unsigned(&mut self) -> Result<u64> {
        let first = self.byte()?;
        if first < 0x80 {
            return Ok(first.into());
        }
        let mut value = u64::from(first & 0x7f);
        for shift in (7..64).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                break;
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value);
            }
        }
        self.damaged("a number has more than 64 bits")
    }

    pub fn signed(&mut self) -> Result<i64> {
        let value = self.unsigned()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }

    pub fn eight(&mut self) -> Result<[u8; 8]> {
        let mut bytes = [0; 8];
        for byte in &mut bytes {
            *byte = self.byte()?;
        }
        Ok(bytes)
    }

    /// The next `count` bytes, in as many parts as the buffer makes of them.
    pub fn bytes(&mut self, count: u64, mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let mut left = count;
        while left > 0 {
            if self.at == self.end && !self.fill()? {
                return Err(Unread::Cut { at: self.offset() });
            }
            let part = (self.end - self.at).min(usize::try_from(left).unwrap_or(usize::MAX));
            each(&self.buffer[self.at..self.at + part])?;
            self.at += part;
            left -= part as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_across_the_ends_of_the_buffer() {
        // A reader that hands out one byte at a time.
        struct Slow<'a>(std::iter::Copied<std::slice::Iter<'a, u8>>);
        impl Read for Slow<'_> {
            fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
                Ok(self.0.next().map_or(0, |byte| {
                    to[0] = byte;
                    1
                }))
            }
        }
        let bytes = [
            0x00, 0xac, 0x02, 0x01, 0x02, // 0, 300, -1, 1
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01, // all 64 bits
            1, 2, 3,
        ];
        let mut source = Source::new(Slow(bytes.iter().copied()));
        assert_eq!(source.unsigned().unwrap(), 0);
        assert_eq!(source.unsigned().unwrap(), 300);
        assert_eq!(source.signed().unwrap(), -1);
        assert_eq!(source.signed().unwrap(), 1);
        assert_eq!(source.unsigned().unwrap(), u64::MAX);
        let mut got = Vec::new();
        source
            .bytes(3, |part| {
                got.extend_from_slice(part);
                Ok(())
            })
            .unwrap();
        assert_eq!(got, [1, 2, 3]);
        assert_eq!(source.offset(), bytes.len() as u64);
        assert!(source.next().unwrap().is_none());
        assert!(matches!(source.byte(), Err(Unread::Cut { at: 18 })));
    }

    #[test]
    fn a_number_of_more_than_64_bits_is_damage() {
        for last in [[0x02].as_slice(), &[0x81, 0x00]] {
            let mut bytes = vec![0xff; 9];
            bytes.extend(last);
            assert!(matches!(
                Source::new(bytes.as_slice()).unsigned(),
                Err(Unread::Damaged { .. })
            ));
        }
    }
}
