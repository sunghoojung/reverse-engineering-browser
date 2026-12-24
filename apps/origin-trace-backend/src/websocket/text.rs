//! What a search over stored files reads of one segment of a message log: each
//! message and each reason on its own, without the heads between them.
use super::{
    log::{self, DROPPED, Entries, FAILED, MESSAGE, PAGE_CLOSE, SERVER_CLOSE},
    records::DIRECTIONS,
};
use serde_json::{Value, json};
use std::borrow::Cow;

pub(crate) const KIND: &str = "websocket_messages";

/// Bytes a search reads as one text, and where they stand in the segment.
pub(crate) struct Text<'a> {
    entry: &'static str,
    /// The direction and number of a message.
    message: Option<(usize, u64)>,
    /// Its first byte is the message's first byte.
    from_start: bool,
    pub(crate) bytes: Cow<'a, [u8]>,
    /// Where each part of `bytes` starts, there and in the segment.
    parts: Vec<(usize, usize)>,
}

impl Text<'_> {
    /// Where the byte at `offset` stands in the segment.
    pub(crate) fn place(&self, offset: usize) -> usize {
        let after = self.parts.partition_point(|(start, _)| *start <= offset);
        let (start, at) = self.parts[after.saturating_sub(1)];
        at + (offset - start)
    }
    /// Names what holds the byte at `offset`, so that it can be read whole.
    pub(crate) fn named(&self, offset: usize) -> Value {
        json!({
            "entry": self.entry,
            "direction": self.message.map(|(direction, _)| DIRECTIONS[direction]),
            "number": self.message.map(|(_, number)| number),
            "offset": self.from_start.then_some(offset),
        })
    }
}

/// The texts of a segment. The parts of a message that stand between those of
/// the other direction are joined, unless one may be missing between them; the
/// parts in another segment are not here.
pub(crate) struct Texts<'a> {
    segment: &'a [u8],
    entries: Entries<'a>,
    open: [Option<Text<'a>>; 2],
    /// Read, and given after the one before it.
    ready: Option<Text<'a>>,
}

/// None when the bytes are not a segment this reader knows.
pub(crate) fn texts(segment: &[u8]) -> Option<Texts<'_>> {
    log::header(segment)?;
    Some(Texts {
        segment,
        entries: Entries::new(segment),
        open: [None, None],
        ready: None,
    })
}

impl<'a> Iterator for Texts<'a> {
    type Item = Text<'a>;
    fn next(&mut self) -> Option<Text<'a>> {
        if let Some(text) = self.ready.take() {
            return Some(text);
        }
        for entry in self.entries.by_ref() {
            let held = entry.bytes(self.segment);
            let name = match entry.kind {
                MESSAGE => "message",
                PAGE_CLOSE => "page_close",
                SERVER_CLOSE => "server_close",
                DROPPED => "dropped",
                FAILED => "failed",
                _ => continue,
            };
            let text = |message, from_start| Text {
                entry: name,
                message,
                from_start,
                bytes: Cow::Borrowed(held),
                parts: vec![(0, entry.place())],
            };
            if entry.kind != MESSAGE {
                if held.is_empty() {
                    continue;
                }
                return Some(text(None, true));
            }
            let open = &mut self.open[entry.direction];
            // A part can be missing here, and what follows can be another message.
            let before = open.take_if(|_| entry.broken);
            match open {
                Some(joined) => {
                    let bytes = joined.bytes.to_mut();
                    joined.parts.push((bytes.len(), entry.place()));
                    bytes.extend_from_slice(held);
                }
                None => {
                    *open = Some(text(Some((entry.direction, entry.message)), entry.first()));
                }
            }
            let done = open.take_if(|_| entry.last());
            if before.is_some() {
                self.ready = done;
                return before;
            }
            if done.is_some() {
                return done;
            }
        }
        // What goes on in the next segment, or was cut off.
        self.open.iter_mut().find_map(Option::take)
    }
}
