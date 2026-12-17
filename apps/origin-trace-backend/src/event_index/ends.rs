//! The browser's end records and what each stream's stored records add up to,
//! read back from the event index for the session's completeness verdict.
//!
//! A stream can have several end records: a stalled one restated later, or one
//! span after another when a producer reconfigures its queue. Every record is
//! kept and every span is checked on its own; no record replaces another here
//! unless it restates a stalled one (protocol/capture-completeness-v1.md).
use crate::{
    capture_end::{self, StreamEnd},
    error::Result,
    index_db::SqlResult,
};
use rusqlite::{Connection, params};

/// The broker's own stream, which holds refusals and no producer's records.
const BROKER_PROCESS: i64 = 0xffff_ffff;
/// The index keeps sequence numbers as signed integers, so a range that runs
/// past this holds nothing the index could have stored.
const KEY_MAX: u64 = i64::MAX as u64;

/// One end record: a span of a stream, and what the store holds of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// Where the record sits in the event store.
    pub start: u64,
    /// The stream that carries the record and the number it took there.
    pub carrier: u32,
    pub sequence: u64,
    pub end: StreamEnd,
    /// Distinct sequences of the stream, events and gap markers, inside
    /// `[first, last]`.
    pub stored: u64,
    /// A later record of the same stream restated this stalled one, so only
    /// the later one is the span's account.
    pub restated: bool,
}

impl Span {
    /// Stored plus the producer's own account of what is not stored. A u128,
    /// so counts of any size are added and never wrap.
    pub fn accounted(&self) -> u128 {
        u128::from(self.stored) + self.end.explained()
    }

    /// Numbers neither stored nor explained: events issued and not in the
    /// store, and not owned up to by the producer.
    pub fn missing(&self) -> u128 {
        u128::from(self.end.issued()).saturating_sub(self.accounted())
    }

    /// More stored and explained than the span issued: counts that cannot all
    /// be true.
    pub fn overclaimed(&self) -> u128 {
        self.accounted()
            .saturating_sub(u128::from(self.end.issued()))
    }
}

/// How the spans of one stream disagree with each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// A span starts at or before the end of an earlier one, and does not
    /// restate it.
    Overlap {
        first: u64,
        last: u64,
        other_first: u64,
        other_last: u64,
    },
    /// Numbers between two spans that no stored record holds.
    Gap {
        after: u64,
        before: u64,
        unaccounted: u64,
    },
    /// A restated span reports less than the stalled one it restates.
    Regress { first: u64, last: u64 },
}

/// A stream the browser reported the end of, with every span it reported.
#[derive(Debug, PartialEq, Eq)]
pub struct ReportedStream {
    pub session: u64,
    pub process: u32,
    /// Ordered by first sequence, then last, then position in the store.
    pub spans: Vec<Span>,
    pub problems: Vec<Problem>,
    /// Records of the stream in the store that lie outside every span, not
    /// counting the end records themselves.
    pub outside: u64,
}

impl ReportedStream {
    /// The spans that are the stream's account: all but those a later record
    /// restated.
    pub fn effective(&self) -> impl Iterator<Item = &Span> {
        self.spans.iter().filter(|span| !span.restated)
    }
}

/// A stream the store holds records of and the browser never reported the end of.
#[derive(Debug, PartialEq, Eq)]
pub struct UnreportedStream {
    pub session: u64,
    pub process: u32,
    /// The lowest and the highest sequence number the store holds for it.
    pub low: u64,
    pub high: u64,
    /// Sequence numbers absent inside the stored ones, which a producer that
    /// burns numbers for something other than events also leaves.
    pub holes: u64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ends {
    pub reported: Vec<ReportedStream>,
    pub unreported: Vec<UnreportedStream>,
    /// Valid end records in the store, whatever stream they name.
    pub end_records: u64,
}

/// The spans of one stream read as one account. `count(low, high)` says how
/// many records of the stream the store holds with a sequence in that closed
/// range. The spans must be sorted by first sequence, then last, then start.
pub(crate) fn chain(
    session: u64,
    process: u32,
    mut spans: Vec<Span>,
    count: &mut dyn FnMut(u64, u64) -> u64,
) -> ReportedStream {
    spans.sort_by_key(|span| (span.end.first, span.end.last, span.start));
    let mut problems = Vec::new();
    let mut current: Option<usize> = None;
    for index in 0..spans.len() {
        if let Some(held) = current {
            let (earlier, later) = (&spans[held].end, &spans[index].end);
            if later.first == earlier.first && !earlier.is_final() {
                // A stalled record restated by a later one of the same span.
                let lower = later.last < earlier.last
                    || later.drops < earlier.drops
                    || later.burned < earlier.burned
                    || later.refused < earlier.refused
                    || later.unpublished < earlier.unpublished
                    || later.excluded < earlier.excluded;
                if lower {
                    problems.push(Problem::Regress {
                        first: later.first,
                        last: later.last,
                    });
                }
                spans[held].restated = true;
                current = Some(index);
                continue;
            }
            if later.first <= earlier.last {
                problems.push(Problem::Overlap {
                    first: later.first,
                    last: later.last,
                    other_first: earlier.first,
                    other_last: earlier.last,
                });
                if later.last > earlier.last {
                    current = Some(index);
                }
                continue;
            }
            // `later.first > earlier.last`: the numbers between them must each
            // be held by a stored record, the end record itself included.
            let between = later.first - earlier.last - 1;
            if between > 0 {
                let held_between = count(earlier.last + 1, later.first - 1);
                let unaccounted = between.saturating_sub(held_between);
                if unaccounted > 0 {
                    problems.push(Problem::Gap {
                        after: earlier.last,
                        before: later.first,
                        unaccounted,
                    });
                }
            }
        }
        current = Some(index);
    }
    ReportedStream {
        session,
        process,
        spans,
        problems,
        outside: 0,
    }
}

/// How many events and gap markers of a stream hold a sequence in `[low, high]`.
fn stored_between(
    connection: &Connection,
    session: u64,
    process: i64,
    low: u64,
    high: u64,
) -> Result<u64> {
    if low > high || low > KEY_MAX {
        return Ok(0);
    }
    let range = params![
        session as i64,
        process,
        low as i64,
        high.min(KEY_MAX) as i64
    ];
    let stored: i64 = connection
        .prepare_cached(
            "SELECT (SELECT COUNT(*) FROM events WHERE session = ?1 AND process = ?2
                        AND sequence BETWEEN ?3 AND ?4)
                  + (SELECT COUNT(*) FROM gap_sequences WHERE session = ?1 AND process = ?2
                        AND sequence BETWEEN ?3 AND ?4)",
        )
        .sql()?
        .query_row(range, |row| row.get(0))
        .sql()?;
    Ok(stored as u64)
}

/// The ranges of `spans` with overlapping and touching ones joined.
fn merged(spans: &[Span]) -> Vec<(u64, u64)> {
    let mut ranges: Vec<(u64, u64)> = spans
        .iter()
        .filter(|span| span.end.last >= span.end.first)
        .map(|span| (span.end.first, span.end.last))
        .collect();
    ranges.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::new();
    for (first, last) in ranges {
        match joined.last_mut() {
            Some((_, end)) if first <= end.saturating_add(1) => *end = (*end).max(last),
            _ => joined.push((first, last)),
        }
    }
    joined
}

/// Records of `process` outside every span, not counting end records.
fn outside(connection: &Connection, session: u64, process: i64, spans: &[Span]) -> Result<u64> {
    let ranges = merged(spans);
    let total = stored_between(connection, session, process, 0, KEY_MAX)?;
    let mut inside = 0u64;
    for (first, last) in &ranges {
        inside =
            inside.saturating_add(stored_between(connection, session, process, *first, *last)?);
    }
    let covered = |sequence: u64| {
        ranges
            .iter()
            .any(|(first, last)| *first <= sequence && sequence <= *last)
    };
    // End records this stream carries, for itself or another stream, are
    // accounting and are not part of what a span has to explain.
    let carried: u64 = connection
        .prepare_cached(
            "SELECT sequence FROM capture_end_spans WHERE session = ?1 AND carrier = ?2",
        )
        .sql()?
        .query_map(params![session as i64, process], |row| row.get::<_, i64>(0))
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?
        .into_iter()
        .filter(|sequence| !covered(*sequence as u64))
        .count() as u64;
    Ok(total.saturating_sub(inside).saturating_sub(carried))
}

/// Every stream's end records and every stream with none, in identity order.
pub fn ends(connection: &Connection) -> Result<Ends> {
    type Row = (u64, i64, u32, u64, [u64; 7], i64, u64);
    let rows: Vec<Row> = connection
        .prepare_cached(
            "SELECT session, process, carrier, sequence, first, last, drops, burned, refused,
                    unpublished, excluded, reason, start
             FROM capture_end_spans ORDER BY session, process, first, last, start",
        )
        .sql()?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)? as u32,
                row.get::<_, i64>(3)? as u64,
                [4, 5, 6, 7, 8, 9, 10].map(|at| row.get::<_, i64>(at).unwrap_or(0) as u64),
                row.get::<_, i64>(11)?,
                row.get::<_, i64>(12)? as u64,
            ))
        })
        .sql()?
        .collect::<rusqlite::Result<_>>()
        .sql()?;
    let end_records = rows.len() as u64;
    let mut reported: Vec<ReportedStream> = Vec::new();
    let mut at = 0;
    while at < rows.len() {
        let (session, process) = (rows[at].0, rows[at].1);
        let mut spans = Vec::new();
        while at < rows.len() && rows[at].0 == session && rows[at].1 == process {
            let (
                _,
                _,
                carrier,
                sequence,
                [first, last, drops, burned, refused, unpublished, excluded],
                reason,
                start,
            ) = rows[at];
            let end = StreamEnd {
                process: process as u32,
                first,
                last,
                drops,
                burned,
                refused,
                unpublished,
                excluded,
                reason: (reason as usize)
                    .checked_sub(1)
                    .filter(|place| *place < capture_end::REASONS.len())
                    .unwrap_or(0),
            };
            spans.push(Span {
                start,
                carrier,
                sequence,
                stored: stored_between(connection, session, process, first, last)?,
                end,
                restated: false,
            });
            at += 1;
        }
        let mut failure = None;
        let mut stream = chain(session, process as u32, spans, &mut |low, high| {
            stored_between(connection, session, process, low, high).unwrap_or_else(|error| {
                failure.get_or_insert(error);
                0
            })
        });
        if let Some(error) = failure {
            return Err(error);
        }
        stream.outside = outside(connection, session, process, &stream.spans)?;
        reported.push(stream);
    }
    let unreported = connection
        .prepare_cached(
            "SELECT s.session, s.process, s.low, s.high, s.seen FROM streams s
             WHERE s.process != ?1 AND NOT EXISTS
                 (SELECT 1 FROM capture_end_spans e WHERE e.session = s.session AND e.process = s.process)
             ORDER BY s.session, s.process",
        )
        .sql()?
        .query_map([BROKER_PROCESS], |row| {
            let (low, high, seen) = (
                row.get::<_, i64>(2)? as u64,
                row.get::<_, i64>(3)? as u64,
                row.get::<_, i64>(4)? as u64,
            );
            Ok(UnreportedStream {
                session: row.get::<_, i64>(0)? as u64,
                process: row.get::<_, i64>(1)? as u32,
                low,
                high,
                // `seen` distinct sequences lie in [low, high].
                holes: high.saturating_sub(low).saturating_sub(seen.saturating_sub(1)),
            })
        })
        .sql()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .sql()?;
    Ok(Ends {
        reported,
        unreported,
        end_records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64, first: u64, last: u64, reason: usize, counts: [u64; 4]) -> Span {
        Span {
            start,
            carrier: 10,
            sequence: last + 1,
            end: StreamEnd {
                process: 10,
                first,
                last,
                drops: counts[0],
                burned: counts[1],
                refused: counts[2],
                unpublished: counts[3],
                excluded: 0,
                reason,
            },
            stored: 0,
            restated: false,
        }
    }

    const CLEAN: usize = 0;
    const STALLED: usize = 4;
    const RECONFIGURED: usize = 5;

    #[test]
    fn a_stalled_record_is_restated_by_a_later_one_of_the_same_span() {
        let stream = chain(
            1,
            10,
            vec![
                span(300, 1, 50, CLEAN, [1, 0, 0, 0]),
                span(100, 1, 10, STALLED, [0; 4]),
                span(200, 1, 30, STALLED, [1, 0, 0, 0]),
            ],
            &mut |_, _| 0,
        );
        assert!(stream.problems.is_empty(), "{:?}", stream.problems);
        let restated: Vec<_> = stream.spans.iter().map(|span| span.restated).collect();
        assert_eq!(restated, [true, true, false]);
        assert_eq!(stream.effective().count(), 1);
    }

    #[test]
    fn a_restatement_that_reports_less_is_a_problem() {
        let stream = chain(
            1,
            10,
            vec![
                span(100, 1, 20, STALLED, [5, 0, 0, 0]),
                span(200, 1, 30, CLEAN, [4, 0, 0, 0]),
            ],
            &mut |_, _| 0,
        );
        assert_eq!(stream.problems, [Problem::Regress { first: 1, last: 30 }]);
    }

    #[test]
    fn a_restatement_that_excludes_less_is_a_problem() {
        let mut earlier = span(100, 1, 20, STALLED, [0; 4]);
        earlier.end.excluded = 5;
        let mut later = span(200, 1, 30, CLEAN, [0; 4]);
        later.end.excluded = 4;
        let stream = chain(1, 10, vec![earlier, later], &mut |_, _| 0);
        assert_eq!(stream.problems, [Problem::Regress { first: 1, last: 30 }]);
    }

    #[test]
    fn spans_that_overlap_are_a_problem_even_when_identical() {
        for later in [(1, 10), (5, 20), (10, 12)] {
            let stream = chain(
                1,
                10,
                vec![
                    span(100, 1, 10, CLEAN, [0; 4]),
                    span(200, later.0, later.1, CLEAN, [0; 4]),
                ],
                &mut |_, _| 0,
            );
            assert!(
                stream
                    .problems
                    .iter()
                    .any(|problem| matches!(problem, Problem::Overlap { .. })),
                "{later:?}: {:?}",
                stream.problems
            );
        }
    }

    #[test]
    fn numbers_between_spans_must_be_held_by_a_stored_record() {
        // The end record of the first span took number 11; the next span
        // starts at 12.
        let mut held = 1;
        let contiguous = chain(
            1,
            10,
            vec![
                span(100, 1, 10, RECONFIGURED, [0; 4]),
                span(200, 12, 20, CLEAN, [0; 4]),
            ],
            &mut |_, _| held,
        );
        assert!(contiguous.problems.is_empty());
        // Nothing holds 11, so a number is unaccounted for.
        held = 0;
        let hole = chain(
            1,
            10,
            vec![
                span(100, 1, 10, RECONFIGURED, [0; 4]),
                span(200, 12, 20, CLEAN, [0; 4]),
            ],
            &mut |_, _| held,
        );
        assert_eq!(
            hole.problems,
            [Problem::Gap {
                after: 10,
                before: 12,
                unaccounted: 1
            }]
        );
        // A wider hole counts each number nothing holds.
        let wide = chain(
            1,
            10,
            vec![
                span(100, 1, 10, RECONFIGURED, [0; 4]),
                span(200, 30, 40, CLEAN, [0; 4]),
            ],
            &mut |_, _| 1,
        );
        assert_eq!(
            wide.problems,
            [Problem::Gap {
                after: 10,
                before: 30,
                unaccounted: 18
            }]
        );
    }

    #[test]
    fn an_empty_span_followed_by_one_from_the_same_number_is_not_a_problem() {
        let stream = chain(
            1,
            10,
            vec![
                span(100, 5, 4, RECONFIGURED, [0; 4]),
                span(200, 5, 9, CLEAN, [0; 4]),
            ],
            &mut |_, _| 0,
        );
        assert!(stream.problems.is_empty(), "{:?}", stream.problems);
    }

    #[test]
    fn counts_that_cannot_all_be_true_do_not_wrap() {
        let mut huge = span(100, 1, 10, CLEAN, [u64::MAX; 4]);
        huge.stored = 7;
        assert_eq!(huge.missing(), 0);
        assert_eq!(huge.overclaimed(), 7 + 4 * u128::from(u64::MAX) - 10);
        let mut short = span(100, 1, 10, CLEAN, [0, 3, 0, 0]);
        short.stored = 7;
        assert_eq!((short.missing(), short.overclaimed()), (0, 0));
        short.end.burned = 2;
        assert_eq!(short.missing(), 1);
    }
}
