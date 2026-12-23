//! What a message took on the wire. The network service reports those sizes in
//! batches and over another pipe than the messages, so an entry can stand after
//! its messages or before them, also in another segment. The entries of one
//! direction are in the order of its messages and leave none out, so any of them
//! says on which side of it the size of a message stands.
use super::{
    log::{Entries, WIRE_SIZES},
    read::Log,
    records::u64_at,
};
use crate::error::Result;
use std::collections::HashMap;

/// A size is reported at most half a second after its message. A segment that
/// starts this long after or before a message is the last one searched for it.
const NEAR_NS: u64 = 2_000_000_000;

/// A message whose size is looked for.
pub(super) struct Wanted {
    pub(super) number: u64,
    pub(super) start_ns: u64,
    pub(super) end_ns: u64,
    /// The part of the log that holds the last of it.
    pub(super) part: usize,
}

/// The sizes found, by direction and number, and the messages of each direction
/// whose sizes a part holds: the first, and the one after the last.
#[derive(Default)]
struct Found {
    sizes: HashMap<(usize, u64), u64>,
    parts: HashMap<usize, [Option<(u64, u64)>; 2]>,
}

impl Log<'_> {
    /// The sizes on the wire of the messages wanted of each direction, which are
    /// in the order of their numbers. A size that is not there is left out.
    pub(super) fn wire_sizes(
        &mut self,
        wanted: &[Vec<Wanted>; 2],
    ) -> Result<HashMap<(usize, u64), u64>> {
        let mut found = Found::default();
        for (direction, messages) in wanted.iter().enumerate() {
            for message in messages {
                if !found.sizes.contains_key(&(direction, message.number)) {
                    self.find_size(direction, message, wanted, &mut found)?;
                }
            }
        }
        Ok(found.sizes)
    }

    /// Reads parts of the log until one holds the size of `message` or says that
    /// it is not there.
    fn find_size(
        &mut self,
        direction: usize,
        message: &Wanted,
        wanted: &[Vec<Wanted>; 2],
        found: &mut Found,
    ) -> Result<()> {
        let mut later = false;
        for at in message.part..self.parts.len() {
            match self.sizes_in(at, wanted, found)?[direction] {
                Some((first, _)) if message.number < first => break,
                Some((_, end)) if message.number < end => return Ok(()),
                Some(_) => later = true,
                None => {}
            }
            let near = message.end_ns.saturating_add(NEAR_NS);
            if self.parts[at].first_ns.is_some_and(|first| first > near) {
                break;
            }
        }
        if later {
            return Ok(());
        }
        for at in (0..message.part).rev() {
            if let Some((first, _)) = self.sizes_in(at, wanted, found)?[direction]
                && first <= message.number
            {
                break;
            }
            let near = message.start_ns.saturating_sub(NEAR_NS);
            if self.parts[at].first_ns.is_some_and(|first| first < near) {
                break;
            }
        }
        Ok(())
    }

    /// The messages whose sizes a part holds, by direction. Reads it once and
    /// takes the sizes of every message wanted from it.
    fn sizes_in(
        &mut self,
        at: usize,
        wanted: &[Vec<Wanted>; 2],
        found: &mut Found,
    ) -> Result<[Option<(u64, u64)>; 2]> {
        if let Some(held) = found.parts.get(&at) {
            return Ok(*held);
        }
        let mut held = [None::<(u64, u64)>; 2];
        if let Ok(bytes) = self.open(at)? {
            for entry in Entries::new(bytes).filter(|entry| entry.kind == WIRE_SIZES) {
                let sizes = entry.bytes(bytes).as_chunks::<8>().0;
                let first = entry.message;
                let end = first.saturating_add(sizes.len() as u64);
                held[entry.direction] =
                    Some(held[entry.direction].map_or((first, end), |(from, _)| (from, end)));
                let wanted = &wanted[entry.direction];
                let from = wanted.partition_point(|message| message.number < first);
                for message in wanted[from..].iter().take_while(|m| m.number < end) {
                    let size = u64_at(&sizes[(message.number - first) as usize], 0);
                    found.sizes.insert((entry.direction, message.number), size);
                }
            }
        }
        found.parts.insert(at, held);
        Ok(held)
    }
}
