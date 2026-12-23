//! A connection that goes on while it is read: whoever reads on from where the
//! last answer says so gets every message whole.
use super::*;
use std::collections::BTreeMap;

/// Five messages in five segments. The first one received runs through three of
/// them, and the one sent from the second to the last.
fn segments() -> Vec<Writer> {
    let entries: [&[(u8, u8, u64, &str)]; 5] = [
        &[(2, 3, 0, "a lo"), (2, 1, 0, "n")],
        &[(1, 3, 0, "se"), (2, 1, 0, "g o")],
        &[(2, 5, 0, "ne")],
        &[(2, 7, 1, "text")],
        &[(2, 7, 2, "text"), (1, 5, 0, "nt"), (2, 7, 3, "text")],
    ];
    let mut first = [0, 0];
    let segments = entries.iter().enumerate().map(|(index, entries)| {
        let mut writer = Writer::new(index as u32, first);
        for (direction, flags, number, held) in *entries {
            writer.entry(log::MESSAGE, *direction, *flags, *number, held.as_bytes());
        }
        first = writer.ranges.map(|range| range.end());
        writer
    });
    segments.collect()
}

/// The lengths of both directions' messages, in order.
const LENGTHS: [&[u64]; 2] = [&[4], &[10, 4, 4, 4]];

/// The list of stored artifacts of a session whose log has these parts, with one
/// that the receiver has not confirmed.
struct Growing {
    session: Session,
    connection: store::Connection,
    parts: Vec<store::Part>,
    manifest: String,
}
impl Growing {
    fn new() -> Self {
        let (session, mut connection, parts) = written(segments());
        connection.closed = None;
        let manifest = std::fs::read_to_string(session.artifacts().join("manifest.jsonl")).unwrap();
        Self {
            session,
            connection,
            parts,
            manifest,
        }
    }

    /// The matches of `filter` or every message from `offset` on, as a page has
    /// them, and where to read on, once the first `written` segments are recorded
    /// and all of them but `late` stored.
    fn read(
        &self,
        written: usize,
        late: Option<usize>,
        filter: Option<&Filter>,
        scans: &Scans,
        offset: u64,
    ) -> (Vec<Item>, u64) {
        let late = late.map(|at| self.parts[at].artifact.to_string());
        let kept = self.manifest.split_inclusive('\n').filter(|line| {
            let artifact: Value = serde_json::from_str(line).unwrap();
            late.as_ref()
                .is_none_or(|id| artifact["artifact_id"] != *id)
        });
        let path = self.session.artifacts().join("manifest.jsonl");
        std::fs::write(path, kept.collect::<String>()).unwrap();
        let (root, never) = (self.session.artifacts(), AtomicBool::new(false));
        let parts = self.parts[..written].to_vec();
        let mut log = Log::new(&root, self.connection.clone(), parts, &never);
        let Some(filter) = filter else {
            let items = log.page(offset, 100, 0).unwrap();
            return (items, log.settled().unwrap());
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        let found = scans
            .find("store", &mut log, filter, deadline, &never)
            .unwrap();
        assert!(found.complete);
        let items = log.at(found.matches.from(offset), 100, 0).unwrap();
        (items, found.settled)
    }
}

/// The place to read on from is before every message that has not ended and
/// before the first segment that is not stored yet, with the ones that run into
/// it, and behind the last message when there is neither.
#[test]
fn a_later_read_goes_on_before_what_can_still_change() {
    let log = Growing::new();
    let received = Filter {
        direction: Some(1),
        ..Filter::default()
    };
    for (written, late, all, only_received) in [
        (0, None, 0, 0),
        (1, None, 0, 0),
        (2, None, 0, 0),
        // The message sent goes on. The one received has ended.
        (3, None, 1, 1),
        (4, None, 1, 2),
        (5, None, 5, 4),
        (5, Some(0), 0, 0),
        (5, Some(1), 0, 0),
        (5, Some(2), 0, 0),
        (5, Some(3), 1, 1),
        (5, Some(4), 1, 2),
    ] {
        for (filter, wanted) in [(None, all), (Some(&received), only_received)] {
            let (_, resume) = log.read(written, late, filter, &Scans::default(), 0);
            assert_eq!(
                resume, wanted,
                "{written} segments, {late:?} late, {filter:?}"
            );
        }
    }
}

/// Reading on as the answers say, while segments come one by one and each is
/// recorded before it is stored, ends with every message whole.
#[test]
fn a_reader_that_goes_on_gets_every_message_whole() {
    let log = Growing::new();
    let text = |text: &str| Filter {
        text: Some(text.into()),
        ..Filter::default()
    };
    let large = Filter {
        min_size: Some(10),
        ..Filter::default()
    };
    let long: &[(usize, u64)] = &[(1, 0)];
    let every = [(0, 0), (1, 0), (1, 1), (1, 2), (1, 3)];
    let texts = [(1, 1), (1, 2), (1, 3)];
    for (filter, wanted) in [
        (None, &every[..]),
        (Some(text("long one")), long),
        (Some(large), long),
        (Some(text("text")), &texts[..]),
    ] {
        let (scans, mut offset, mut seen) = (Scans::default(), 0, BTreeMap::new());
        for written in 1..=5 {
            for late in [Some(written - 1), None] {
                let (items, resume) = log.read(written, late, filter.as_ref(), &scans, offset);
                for item in items {
                    if let Item::Message(message) = item {
                        let whole = message.finished && message.lost.is_none();
                        seen.insert((message.direction, message.number), (whole, message.length));
                    }
                }
                offset = resume;
            }
        }
        let told: Vec<_> = seen.keys().copied().collect();
        assert_eq!(told, wanted, "{filter:?}");
        for ((direction, number), message) in seen {
            let length = LENGTHS[direction][number as usize];
            assert_eq!(message, (true, length), "{filter:?}: {direction} {number}");
        }
    }
}
