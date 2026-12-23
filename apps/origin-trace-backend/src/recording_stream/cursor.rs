//! A reader's position in a stream: the next decision or record, with a
//! buffer of a few thousand words and nothing more.
//!
//! The cursor is the only thing that turns words into decisions. A branch
//! word is a run of decisions that goes on across consecutive branch words, a
//! record or an entry word ends the run, and the cursor says which of these
//! comes next without consuming it, so a decoder can ask "is a call-out
//! waiting here?" before it decides.
use super::{
    error::{Reason, Result, StreamError},
    source::WordSource,
    words::{Entry, Header, MAX_RECORD_WORDS, Pos, Word, classify},
};
use crate::count_text::plural;

/// Words read from the source at a time (32 KiB).
const BLOCK_WORDS: usize = 4096;

/// What comes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// At least one decision.
    Bits,
    Entry(Entry),
    /// A header, and the index of its word.
    Record(Header, u64),
    /// The stream holds nothing more (yet).
    End,
}

/// A record read whole.
pub struct Record {
    pub header: Header,
    /// Index of the header.
    pub index: u64,
    pub count: usize,
    pub words: [u64; MAX_RECORD_WORDS],
}

impl Record {
    pub fn empty() -> Self {
        Self {
            header: Header {
                kind: 0,
                count: 0,
                payload: 0,
            },
            index: 0,
            count: 0,
            words: [0; MAX_RECORD_WORDS],
        }
    }
    pub fn words(&self) -> &[u64] {
        &self.words[..self.count]
    }
}

/// A saved place of a cursor.
#[derive(Clone, Copy)]
pub struct Mark {
    next: u64,
    cur: u64,
    cur_index: u64,
    total: u32,
    remaining: u32,
}

pub struct Cursor<'a> {
    src: &'a dyn WordSource,
    buf: Vec<u64>,
    buf_first: u64,
    limit: u64,
    /// The last word of the stream is no evidence inside a record.
    distrust_last: bool,
    /// The next word to classify as an item.
    next: u64,
    /// The branch word being consumed, its index, its decisions and how many
    /// are left.
    cur: u64,
    cur_index: u64,
    total: u32,
    remaining: u32,
}

impl<'a> Cursor<'a> {
    pub fn new(src: &'a dyn WordSource) -> Self {
        Self {
            src,
            buf: Vec::new(),
            buf_first: 0,
            limit: src.len(),
            distrust_last: src.last_word_untrusted(),
            next: 0,
            cur: 0,
            cur_index: 0,
            total: 0,
            remaining: 0,
        }
    }

    /// A cursor standing at `pos`, which names a branch word when `bits` is
    /// not 0.
    pub fn at(src: &'a dyn WordSource, pos: Pos) -> Result<Self> {
        let mut cursor = Self::new(src);
        cursor.seek(pos)?;
        Ok(cursor)
    }

    pub fn seek(&mut self, pos: Pos) -> Result<()> {
        self.next = pos.word;
        self.remaining = 0;
        self.total = 0;
        if pos.bits == 0 {
            return Ok(());
        }
        let word = self.word(pos.word)?.ok_or_else(|| {
            StreamError::at(
                Reason::Container,
                pos,
                "the place is past the end of the stream",
            )
        })?;
        match classify(word) {
            Word::Branch { bits } if bits >= pos.bits => {
                self.cur = word;
                self.cur_index = pos.word;
                self.total = bits;
                self.remaining = bits - pos.bits;
                self.next = pos.word + 1;
                Ok(())
            }
            _ => Err(StreamError::at(
                Reason::Container,
                pos,
                "the place is not inside a branch word",
            )),
        }
    }

    /// Where the next decision or record is.
    pub fn pos(&self) -> Pos {
        if self.remaining > 0 {
            Pos::new(self.cur_index, self.total - self.remaining)
        } else {
            Pos::new(self.next, 0)
        }
    }

    /// Index of the next word the cursor has not classified.
    pub fn next_word(&self) -> u64 {
        self.next
    }

    /// Every word this cursor knows of is consumed. The stream may hold more:
    /// the next look asks.
    pub fn at_known_end(&self) -> bool {
        self.remaining == 0 && self.next >= self.limit
    }

    /// Decisions left in the branch word being consumed.
    pub fn remaining_in_word(&self) -> u32 {
        self.remaining
    }

    fn word(&mut self, index: u64) -> Result<Option<u64>> {
        if index >= self.limit {
            self.limit = self.src.len();
            if index >= self.limit {
                return Ok(None);
            }
        }
        if index < self.buf_first || index >= self.buf_first + self.buf.len() as u64 {
            let n = ((self.limit - index) as usize).min(BLOCK_WORDS);
            self.buf.resize(n, 0);
            let got = self.src.read(index, &mut self.buf)?;
            self.buf.truncate(got);
            self.buf_first = index;
            if got == 0 {
                return Ok(None);
            }
        }
        Ok(Some(self.buf[(index - self.buf_first) as usize]))
    }

    /// Reads one word the cursor does not own, for a reader that looks back.
    pub fn peek_word(&mut self, index: u64) -> Result<Option<u64>> {
        self.word(index)
    }

    pub fn peek(&mut self) -> Result<Item> {
        if self.remaining > 0 {
            return Ok(Item::Bits);
        }
        loop {
            let Some(word) = self.word(self.next)? else {
                return Ok(Item::End);
            };
            match classify(word) {
                // The word a producer was storing when it died may be 0: it
                // holds nothing, so the stream ends before it.
                Word::Invalid if self.distrust_last && self.next + 1 >= self.limit => {
                    return Ok(Item::End);
                }
                Word::Invalid => {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        self.next,
                        "the word is 0, which no writer stores",
                    ));
                }
                Word::Branch { bits: 0 } => self.next += 1,
                Word::Branch { bits } => {
                    self.cur = word;
                    self.cur_index = self.next;
                    self.total = bits;
                    self.remaining = bits;
                    self.next += 1;
                    return Ok(Item::Bits);
                }
                Word::Entry(entry) => return Ok(Item::Entry(entry)),
                Word::Header(header) => return Ok(Item::Record(header, self.next)),
            }
        }
    }

    /// One decision, or `None` when the next item is not a decision.
    pub fn take_bit(&mut self) -> Result<Option<bool>> {
        if self.peek()? != Item::Bits {
            return Ok(None);
        }
        self.remaining -= 1;
        Ok(Some((self.cur >> self.remaining) & 1 == 1))
    }

    /// A symbol of `width` decisions, highest first. The decisions of one
    /// symbol are appended together, so a record inside one is a failure. A
    /// symbol cut by the end of a stream still being written is not: the
    /// cursor stays where it was and the answer is `None`.
    pub fn take_symbol(&mut self, width: u32) -> Result<Option<u32>> {
        let mark = self.mark();
        let mut value = 0u32;
        for taken in 0..width {
            match self.take_bit()? {
                Some(bit) => value = (value << 1) | bit as u32,
                None if taken == 0 || self.peek()? == Item::End => {
                    self.reset(mark);
                    return Ok(None);
                }
                None => {
                    return Err(StreamError::at(
                        Reason::Desync,
                        self.pos(),
                        "a symbol of several decisions is cut by a record",
                    ));
                }
            }
        }
        Ok(Some(value))
    }

    /// The cursor's place, to come back to after a read that found too little.
    pub fn mark(&self) -> Mark {
        Mark {
            next: self.next,
            cur: self.cur,
            cur_index: self.cur_index,
            total: self.total,
            remaining: self.remaining,
        }
    }

    pub fn reset(&mut self, mark: Mark) {
        self.next = mark.next;
        self.cur = mark.cur;
        self.cur_index = mark.cur_index;
        self.total = mark.total;
        self.remaining = mark.remaining;
    }

    /// Consumes the entry word `peek` reported.
    pub fn take_entry(&mut self) -> Entry {
        let word = self.buf[(self.next - self.buf_first) as usize];
        self.next += 1;
        match classify(word) {
            Word::Entry(entry) => entry,
            _ => unreachable!("take_entry follows a peek that found an entry"),
        }
    }

    /// Consumes the record `peek` reported. A record that names more words
    /// than the stream holds is cut short: it leaves the cursor where it was.
    pub fn take_record(&mut self, out: &mut Record) -> Result<()> {
        self.peek_record(out)?;
        self.next = out.index + 1 + out.count as u64;
        Ok(())
    }

    /// Reads the record `peek` reported without consuming it.
    pub fn peek_record(&mut self, out: &mut Record) -> Result<()> {
        let Item::Record(header, index) = self.peek()? else {
            return Err(StreamError::at(
                Reason::Desync,
                self.pos(),
                "a record was expected",
            ));
        };
        let count = header.count as usize;
        for (i, slot) in out.words.iter_mut().enumerate().take(count) {
            let at = index + 1 + i as u64;
            // The word in progress when a producer died is no evidence inside
            // a record: the record was cut.
            let word = if self.distrust_last && at + 1 >= self.limit {
                None
            } else {
                self.word(at)?
            };
            match word {
                Some(word) => *slot = word,
                None => {
                    return Err(StreamError::at_word(
                        Reason::CutRecord,
                        index,
                        format!(
                            "the record names {} and the stream holds {i}",
                            plural(count, "word", "words")
                        ),
                    ));
                }
            }
        }
        out.header = header;
        out.index = index;
        out.count = count;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording_stream::source::MemorySource;
    use crate::recording_stream::words::{Entry, Header};

    fn header(kind: u8, count: u8) -> u64 {
        Header {
            kind,
            count,
            payload: 5,
        }
        .encode()
    }

    #[test]
    fn decisions_run_across_branch_words_and_stop_at_records() {
        let src = MemorySource(vec![
            0b1_0110,        // 0 1 1 0
            1,               // no decisions
            0b1_1,           // 1
            header(0x02, 1), // time record
            99,              // its word
            Entry {
                route: 1,
                function: 7,
                caller: 9,
            }
            .encode(),
            0b11, // 1
        ]);
        let mut cursor = Cursor::new(&src);
        let mut got = Vec::new();
        while let Some(bit) = cursor.take_bit().unwrap() {
            got.push(bit as u8);
        }
        assert_eq!(got, [0, 1, 1, 0, 1]);
        assert_eq!(cursor.pos(), Pos::new(3, 0));
        let mut record = Record::empty();
        cursor.take_record(&mut record).unwrap();
        assert_eq!((record.header.kind, record.words()), (0x02, &[99u64][..]));
        let Item::Entry(entry) = cursor.peek().unwrap() else {
            panic!("an entry follows the record")
        };
        assert_eq!(entry.function, 7);
        cursor.take_entry();
        assert_eq!(cursor.take_bit().unwrap(), Some(true));
        assert_eq!(cursor.peek().unwrap(), Item::End);
    }

    #[test]
    fn a_place_inside_a_branch_word_resumes_there() {
        let src = MemorySource(vec![0b1_1010]);
        let mut cursor = Cursor::at(&src, Pos::new(0, 2)).unwrap();
        assert_eq!(cursor.take_bit().unwrap(), Some(true));
        assert_eq!(cursor.take_bit().unwrap(), Some(false));
        assert_eq!(cursor.pos(), Pos::new(1, 0));
        assert!(Cursor::at(&src, Pos::new(0, 5)).is_err());
    }

    #[test]
    fn a_cut_record_and_a_zero_word_are_named() {
        let src = MemorySource(vec![header(0x03, 40), 1, 2]);
        let mut cursor = Cursor::new(&src);
        let mut record = Record::empty();
        let error = cursor.take_record(&mut record).unwrap_err();
        assert_eq!(error.reason, Reason::CutRecord);
        assert_eq!(cursor.pos(), Pos::new(0, 0));
        let src = MemorySource(vec![0]);
        let error = Cursor::new(&src).peek().unwrap_err();
        assert_eq!(error.reason, Reason::BadWord);
    }

    #[test]
    fn a_symbol_cut_by_a_record_is_a_desync() {
        let src = MemorySource(vec![0b11, header(0x02, 1), 7]);
        let mut cursor = Cursor::new(&src);
        let error = cursor.take_symbol(3).unwrap_err();
        assert_eq!(error.reason, Reason::Desync);
    }
}
