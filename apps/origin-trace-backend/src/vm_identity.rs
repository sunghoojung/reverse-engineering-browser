//! Event identities as numbers. The store writes every identifier as a
//! canonical decimal, so a number keeps all of it and a record the analysis
//! counts costs bytes where a JSON value of it costs kilobytes. `IdSet` holds
//! the identities the analysis has read in about a bit each, which is what
//! lets it say whether a record repeats one or a sequence has a hole.
use crate::validation;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// (session, process, sequence number) of one record.
pub(crate) type Identity = (u64, u32, u64);
/// (session, navigation, frame) of one record or artifact.
pub(crate) type Place = (u64, u64, u64);

/// A canonical decimal identifier, zero included.
pub(crate) fn id(value: &Value) -> Option<u64> {
    validation::canonical(value, 64, false, "Identifier").ok()
}

/// The identity of a stored record. A caller's dispatch report has process
/// zero and no other record may.
pub(crate) fn identity(event: &Value) -> Option<Identity> {
    let session = id(&event["session_id"]).filter(|id| *id != 0)?;
    let sequence = id(&event["sequence_number"]).filter(|id| *id != 0)?;
    let process = u32::try_from(event["process_id"].as_u64()?).ok()?;
    (process != 0 || event["type"] == "vm_dispatch_report").then_some((session, process, sequence))
}

pub(crate) fn place(value: &Value) -> Option<Place> {
    Some((
        id(&value["session_id"])?,
        id(&value["navigation_id"])?,
        id(&value["frame_id"])?,
    ))
}

/// The JSON reference the documents name a record by.
pub(crate) fn reference((session, process, sequence): Identity) -> Value {
    json!({"session_id": session.to_string(), "process_id": process,
        "sequence_number": sequence.to_string()})
}

/// Sequence numbers in one chunk of 65536: a sorted list while that is the
/// smaller form, a bitmap after.
enum Chunk {
    Few(Vec<u16>),
    Many(Box<[u64; 1024]>),
}

impl Chunk {
    /// As many entries as take the size of a bitmap.
    const FEW: usize = 4096;

    fn insert(&mut self, low: u16) -> bool {
        match self {
            Self::Few(list) => {
                let Err(at) = list.binary_search(&low) else {
                    return false;
                };
                if list.len() < Self::FEW {
                    list.insert(at, low);
                    return true;
                }
                let mut bits = Box::new([0u64; 1024]);
                for low in list.iter().chain([&low]) {
                    bits[usize::from(*low >> 6)] |= 1 << (low & 63);
                }
                *self = Self::Many(bits);
                true
            }
            Self::Many(bits) => {
                let word = &mut bits[usize::from(low >> 6)];
                let bit = 1 << (low & 63);
                let new = *word & bit == 0;
                *word |= bit;
                new
            }
        }
    }

    fn contains(&self, low: u16) -> bool {
        match self {
            Self::Few(list) => list.binary_search(&low).is_ok(),
            Self::Many(bits) => bits[usize::from(low >> 6)] & (1 << (low & 63)) != 0,
        }
    }

    /// How many entries are at least `from` and at most `to`.
    fn count(&self, from: u16, to: u16) -> u64 {
        match self {
            Self::Few(list) => {
                (list.partition_point(|low| *low <= to) - list.partition_point(|low| *low < from))
                    as u64
            }
            Self::Many(bits) => (from >> 6..=to >> 6)
                .map(|word| {
                    let mut kept = bits[usize::from(word)];
                    if word == from >> 6 {
                        kept &= u64::MAX << (from & 63);
                    }
                    if word == to >> 6 {
                        kept &= u64::MAX >> (63 - (to & 63));
                    }
                    u64::from(kept.count_ones())
                })
                .sum(),
        }
    }
}

/// A set of record identities.
#[derive(Default)]
pub(crate) struct IdSet(HashMap<(u64, u32), BTreeMap<u64, Chunk>>);

impl IdSet {
    /// Whether the identity is new to the set.
    pub(crate) fn insert(&mut self, (session, process, sequence): Identity) -> bool {
        self.0
            .entry((session, process))
            .or_default()
            .entry(sequence >> 16)
            .or_insert_with(|| Chunk::Few(Vec::new()))
            .insert(sequence as u16)
    }

    pub(crate) fn contains(&self, (session, process, sequence): Identity) -> bool {
        self.0
            .get(&(session, process))
            .and_then(|chunks| chunks.get(&(sequence >> 16)))
            .is_some_and(|chunk| chunk.contains(sequence as u16))
    }

    /// How many sequence numbers of one process lie strictly between two.
    pub(crate) fn between(&self, session: u64, process: u32, after: u64, before: u64) -> u64 {
        let (Some(first), Some(last)) = (after.checked_add(1), before.checked_sub(1)) else {
            return 0;
        };
        let Some(chunks) = self.0.get(&(session, process)).filter(|_| first <= last) else {
            return 0;
        };
        chunks
            .range(first >> 16..=last >> 16)
            .map(|(high, chunk)| {
                let from = if *high == first >> 16 {
                    first as u16
                } else {
                    0
                };
                let to = if *high == last >> 16 {
                    last as u16
                } else {
                    u16::MAX
                };
                chunk.count(from, to)
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_set_answers_as_a_list_of_every_identity_would() {
        let mut set = IdSet::default();
        let mut known = BTreeSet::new();
        // Dense, sparse and far apart, in an order that is not the sequence's,
        // past the size where a chunk becomes a bitmap.
        let sequences = (0..9000u64)
            .map(|n| 1 + (n * 7919) % 9001)
            .chain((0..5000).map(|n| 200_000 + n * 13))
            .chain([65_535, 65_536, 131_071, 131_072, u64::MAX, u64::MAX - 1]);
        for sequence in sequences {
            assert_eq!(
                set.insert((7, 1, sequence)),
                known.insert(sequence),
                "{sequence}"
            );
        }
        assert!(!set.insert((7, 1, 1)) && set.insert((7, 2, 1)) && set.insert((8, 1, 1)));
        for probe in [
            0,
            1,
            63,
            64,
            4095,
            8999,
            9001,
            9002,
            65_535,
            65_536,
            131_071,
            200_013,
            200_014,
            264_987,
            u64::MAX,
        ] {
            assert_eq!(set.contains((7, 1, probe)), known.contains(&probe));
            for other in [0, 1, 2, 64, 5000, 65_536, 131_072, 210_000, u64::MAX] {
                let expected = if other.saturating_add(1) < probe {
                    known.range(other + 1..probe).count() as u64
                } else {
                    0
                };
                assert_eq!(
                    set.between(7, 1, other, probe),
                    expected,
                    "{other}..{probe}"
                );
            }
        }
        assert_eq!(set.between(9, 1, 0, 10), 0);
    }

    #[test]
    fn an_identity_is_the_record_it_was_read_from() {
        let event = json!({"session_id":"18446744073709551615","process_id":4294967295u32,
            "sequence_number":"1","navigation_id":"0","frame_id":"3"});
        let key = identity(&event).unwrap();
        assert_eq!(key, (u64::MAX, u32::MAX, 1));
        assert_eq!(
            reference(key),
            json!({"session_id":"18446744073709551615","process_id":4294967295u32,"sequence_number":"1"})
        );
        assert_eq!(place(&event), Some((u64::MAX, 0, 3)));
        for (field, value) in [
            ("session_id", json!("0")),
            ("session_id", json!("01")),
            ("sequence_number", json!("+1")),
            ("sequence_number", json!(1)),
            ("process_id", json!(0)),
            ("process_id", json!(4294967296u64)),
        ] {
            let mut bad = event.clone();
            bad[field] = value;
            assert!(identity(&bad).is_none(), "{field}");
        }
    }
}
