//! Up to where the stream of a replay is known to be the recorded run.
//!
//! `run.json` names the word of the *recording* that the replay agreed to. A
//! replay counts its own words anew: it has none of the browser's records, and
//! one of a light recording has every step the recording lacks. So the word it
//! names says nothing about the steps a caller reads. What both streams hold,
//! in the same order, is matched here to find the word of the replay that
//! stands there.
//!
//! The answer is never too far. Of a complete recording every record and entry
//! is in both streams, and the decisions after the last one are the same words,
//! unless a record of the browser cut them. Of a light one the outside inputs
//! are, and nothing between two of them was compared, so the last input that
//! agreed is where it ends.
use super::{
    error::Result,
    source::WordSource,
    words::{Header, Word, classify, is_light, kind},
};

const BLOCK_WORDS: usize = 1 << 16;
/// Stands for the one-word JavaScript entry among the record kinds, which are
/// below 0x40.
const ENTRY: u8 = 0xff;
/// The `host_read` kind of an asynchronous WebAssembly call that went on. Only
/// a light stream has it: the replay has the steps instead.
const WASM_CALL_WENT_ON: u64 = 12;

/// Walks what two streams have in common.
struct Marks<'a> {
    source: &'a dyn WordSource,
    light: bool,
    at: u64,
    block: Vec<u64>,
    first: u64,
}

impl<'a> Marks<'a> {
    fn new(source: &'a dyn WordSource, light: bool) -> Self {
        Self {
            source,
            light,
            at: 0,
            block: Vec::new(),
            first: 0,
        }
    }

    fn word(&mut self, at: u64) -> Result<Option<u64>> {
        let held = at
            .checked_sub(self.first)
            .and_then(|within| self.block.get(within as usize));
        if let Some(word) = held {
            return Ok(Some(*word));
        }
        self.block.resize(BLOCK_WORDS, 0);
        let read = self.source.read(at, &mut self.block)?;
        self.block.truncate(read);
        self.first = at;
        Ok(self.block.first().copied())
    }

    /// Whether the replay writes this record where the recorder did.
    fn in_both(&self, record: Header) -> bool {
        if self.light {
            return (kind::HOST_FIRST..=kind::HOST_LAST).contains(&record.kind)
                && !(record.kind == kind::HOST_READ && record.payload & 0xff == WASM_CALL_WENT_ON);
        }
        !is_of_the_browser(record.kind)
    }

    /// The kind of the next record or entry both streams have, and the word
    /// after it.
    fn next(&mut self) -> Result<Option<(u8, u64)>> {
        while let Some(word) = self.word(self.at)? {
            match classify(word) {
                Word::Header(record) => {
                    self.at += 1 + u64::from(record.count);
                    if self.in_both(record) {
                        return Ok(Some((record.kind, self.at)));
                    }
                }
                Word::Entry(_) => {
                    self.at += 1;
                    if !self.light {
                        return Ok(Some((ENTRY, self.at)));
                    }
                }
                Word::Branch { .. } | Word::Invalid => self.at += 1,
            }
        }
        Ok(None)
    }
}

/// Records the browser adds to a stream, and the end the recorder gives it. A
/// replay has none of them, and each ended the branch word before it early.
fn is_of_the_browser(kind: u8) -> bool {
    matches!(
        kind,
        kind::TIME | kind::EVENT | kind::CHECKPOINT | kind::STREAM_END
    )
}

/// The word of `replayed` before which everything is the recorded run, given
/// the word of `recorded` up to which the replay agreed with it.
pub fn agreed_in_replay(
    recorded: &dyn WordSource,
    agreed_to: u64,
    replayed: &dyn WordSource,
) -> Result<u64> {
    let mut first = [0u64];
    recorded.read(0, &mut first)?;
    let light = matches!(
        classify(first[0]),
        Word::Header(begin) if begin.kind == kind::STREAM_BEGIN && is_light(begin.payload)
    );
    let mut theirs = Marks::new(recorded, light);
    let mut own = Marks::new(replayed, light);
    let (mut after, mut proven) = (0, 0);
    while let Some((kind, end)) = theirs.next()? {
        if end > agreed_to {
            break;
        }
        match own.next()? {
            Some((same, at)) if same == kind => proven = at,
            // The two do not tell of one run here, whatever the report says.
            _ => return Ok(proven),
        }
        after = end;
    }
    if light {
        return Ok(proven);
    }
    let mut alike = 0;
    for at in after..agreed_to {
        match theirs.word(at)?.map(classify) {
            Some(Word::Branch { .. }) => alike += 1,
            Some(Word::Header(record)) if is_of_the_browser(record.kind) => {
                alike = u64::saturating_sub(alike, 1);
                break;
            }
            _ => break,
        }
    }
    for at in proven..proven + alike {
        if !matches!(own.word(at)?.map(classify), Some(Word::Branch { .. })) {
            return Ok(at);
        }
    }
    Ok(proven + alike)
}

#[cfg(test)]
mod tests {
    use super::super::{source::MemorySource, words::Entry};
    use super::*;

    fn record(kind: u8, payload: u64, body: &[u64]) -> Vec<u64> {
        let count = body.len() as u8;
        let mut words = vec![
            Header {
                kind,
                count,
                payload,
            }
            .encode(),
        ];
        words.extend(body);
        words
    }

    fn entry(function: u32) -> Vec<u64> {
        vec![
            Entry {
                route: 0,
                function,
                caller: 0,
            }
            .encode(),
        ]
    }

    fn agreed(recorded: &[Vec<u64>], agreed_to: u64, replayed: &[Vec<u64>]) -> u64 {
        let (recorded, replayed) = (recorded.concat(), replayed.concat());
        agreed_in_replay(&MemorySource(recorded), agreed_to, &MemorySource(replayed)).unwrap()
    }

    const DECISIONS: u64 = 0b1011;

    #[test]
    fn a_complete_recording_is_followed_word_by_word_past_the_records_of_the_browser() {
        let begin = record(kind::STREAM_BEGIN, 1, &[1, 2, 3, 7]);
        let event = record(kind::EVENT, 0, &[0; 40]);
        let call = record(kind::HOST_CALL, 9, &[4, 5]);
        let branches = vec![DECISIONS; 3];
        let recorded = [
            begin.clone(),
            branches.clone(),
            event.clone(),
            vec![DECISIONS],
            entry(1),
            branches.clone(),
            call.clone(),
            branches.clone(),
        ];
        // The replay joins the decisions the event cut: four words are three.
        let replayed = [
            begin,
            branches.clone(),
            entry(1),
            branches.clone(),
            call,
            branches,
        ];
        // Five words of the beginning and three of decisions, of which the event
        // may have cut the last.
        assert_eq!(agreed(&recorded, 8, &replayed), 8);
        assert_eq!(agreed(&recorded, 49, &replayed), 7);
        assert_eq!(agreed(&recorded, 50, &replayed), 7);
        // The entry is word 50 of the one and word 8 of the other.
        assert_eq!(agreed(&recorded, 51, &replayed), 9);
        assert_eq!(agreed(&recorded, 53, &replayed), 11);
        // Inside the call record: the decisions before it agreed.
        assert_eq!(agreed(&recorded, 56, &replayed), 12);
        assert_eq!(agreed(&recorded, 57, &replayed), 15);
        assert_eq!(agreed(&recorded, 60, &replayed), 18);
        assert_eq!(agreed(&recorded, 0, &replayed), 0);
    }

    #[test]
    fn a_light_recording_is_proven_up_to_the_last_input_that_agreed() {
        let call = |payload| record(kind::HOST_CALL, payload, &[4]);
        let recorded = [
            record(kind::STREAM_BEGIN, 3, &[1, 2, 3, 4]),
            record(kind::HOST_PLACE, 1, &[1, 2, 3]),
            call(7),
            record(kind::HOST_READ, 1 << 8 | WASM_CALL_WENT_ON, &[1]),
            record(kind::EVENT, 0, &[0; 40]),
            call(8),
            call(9),
        ];
        let steps = [entry(1), vec![DECISIONS; 6]].concat();
        let replayed = [
            record(kind::STREAM_BEGIN, 1, &[1, 2, 3, 7]),
            steps.clone(),
            call(7),
            steps.clone(),
            call(8),
            steps.clone(),
            call(9),
            steps,
        ];
        // Before the first call nothing was compared, and between two of them
        // neither.
        assert_eq!(agreed(&recorded, 9, &replayed), 0);
        assert_eq!(agreed(&recorded, 11, &replayed), 14);
        assert_eq!(agreed(&recorded, 55, &replayed), 14);
        assert_eq!(agreed(&recorded, 56, &replayed), 23);
        assert_eq!(agreed(&recorded, 58, &replayed), 32);
    }

    #[test]
    fn streams_that_tell_of_two_runs_are_proven_up_to_where_they_part() {
        let recorded = [entry(1), record(kind::HOST_CALL, 9, &[4]), entry(2)];
        let replayed = [entry(1), record(kind::HOST_GET, 9, &[4]), entry(2)];
        assert_eq!(agreed(&recorded, 4, &replayed), 1);
        assert_eq!(agreed(&recorded, 4, &replayed[..1]), 1);
    }
}
