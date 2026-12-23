//! The Wasm executions a sample window refused, by stream: what the overflow
//! records of `br_table` and `call_indirect` add up to over a whole session
//! (protocol/native-wasm-dispatch-v1.md, "Overflow identities").
//!
//! A window's named gaps are markers, one for each reason however many
//! executions it left out. The executions are in other records: up to 32 of a
//! window's one by one, and the rest of it as one running count. Neither says
//! which reason refused an execution, and the running count names no site, so a
//! total is of a stream and never of one reason or one site.
use super::number;
use crate::{count_text::plural, error::Result, index_db::SqlResult, vm_opcode};
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;

/// The streams that keep what a window refused: how their gap reasons begin,
/// their name and the type of their overflow records.
const STREAMS: [(&str, &str, &str); 2] = [
    (
        "native_wasm_dispatch_",
        "br_table",
        "wasm_dispatch_overflow",
    ),
    (
        "native_wasm_indirect_",
        "call_indirect",
        "wasm_indirect_overflow",
    ),
];

/// The executions one stream's windows refused. A lower bound: an execution that
/// raced the end of its window is counted nowhere, nor are those of a renderer
/// that ended before its last window did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefusedExecutions {
    /// Those with a record of their own, by function and offset.
    pub named: u64,
    /// Those that are only counted.
    pub counted: u64,
}

impl RefusedExecutions {
    pub fn total(self) -> u64 {
        self.named.saturating_add(self.counted)
    }
}

/// How many executions the windows of a gap reason's stream refused, for every
/// reason together, when the records say, and the sentence that says it.
pub fn told(refused: &[RefusedExecutions; 2], reason: &str) -> (Option<u64>, String) {
    let stream = STREAMS
        .iter()
        .zip(refused)
        .find(|((begin, ..), refused)| reason.starts_with(begin) && refused.total() > 0);
    let Some(((_, name, records), refused)) = stream else {
        return (
            None,
            "No record says how many executions that is.".to_owned(),
        );
    };
    let sentence = format!(
        "The windows of this {name} stream refused at least {} in all, whichever reason they name: {} by function and offset in {records} records, and {} only counted, without a site.",
        plural(refused.total(), "execution", "executions"),
        refused.named,
        refused.counted,
    );
    (Some(refused.total()), sentence)
}

/// Folds one event the store holds once. All counts of one window carry the time
/// of the execution that opened its account, and the largest is the window's.
pub(super) fn record(
    transaction: &Transaction<'_>,
    event: &Value,
    session: i64,
    process: i64,
) -> Result<()> {
    let stream = i64::from(event["type"] == "wasm_indirect_overflow");
    let Some(overflow) = vm_opcode::overflow(event) else {
        return Ok(());
    };
    // Those with a record of their own share a row, of the time 0 no window has.
    let (time, count) = match overflow["omitted_count"].as_i64() {
        None => (0, 1),
        Some(count) => {
            let time = event["monotonic_time_ns"].as_str().map_or(0, number);
            (time.max(1), count)
        }
    };
    transaction
        .prepare_cached(
            "INSERT INTO refused_executions(stream, session, process, time, count)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(stream, session, process, time) DO UPDATE SET
                 count = CASE time WHEN 0 THEN count + 1 ELSE max(count, excluded.count) END",
        )
        .sql()?
        .execute(params![stream, session, process, time, count])
        .sql()?;
    Ok(())
}

/// What each of `STREAMS` refused.
pub(super) fn read(connection: &Connection) -> Result<[RefusedExecutions; 2]> {
    let mut refused = [RefusedExecutions::default(); 2];
    let mut statement = connection
        .prepare_cached(
            "SELECT stream, time = 0, sum(count) FROM refused_executions GROUP BY stream, time = 0",
        )
        .sql()?;
    let mut rows = statement.query([]).sql()?;
    while let Some(row) = rows.next().sql()? {
        let stream = &mut refused[usize::from(row.get::<_, bool>(0).sql()?)];
        let count = row.get::<_, i64>(2).sql()? as u64;
        if row.get(1).sql()? {
            stream.named = count;
        } else {
            stream.counted = count;
        }
    }
    Ok(refused)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::event_index::Indexes;
    use serde_json::json;
    use std::{
        io::Write,
        time::{Duration, Instant},
    };

    /// An overflow record: one execution by its place in the window's ring, or
    /// with `count` what the window left out beyond them.
    pub(crate) fn record(sequence: u64, indirect: bool, time: u64, count: u32) -> Value {
        let size = if indirect { 40 } else { 32 };
        let mut payload = vec![0u8; size];
        payload[..2].copy_from_slice(&1u16.to_le_bytes());
        payload[2..4].copy_from_slice(&(size as u16).to_le_bytes());
        payload[4] = if count == 0 { 1 } else { 2 };
        if count == 0 {
            payload[8..12].copy_from_slice(&4u32.to_le_bytes());
            payload[12..16].copy_from_slice(&90u32.to_le_bytes());
        }
        let omitted = if indirect { 28 } else { 24 };
        payload[omitted..omitted + 4].copy_from_slice(&count.to_le_bytes());
        json!({"protocol_version":3,"session_id":"9","sequence_number":sequence.to_string(),
            "monotonic_time_ns":time.to_string(),"navigation_id":"2","frame_id":"5",
            "artifact_id":"0","request_id":"0","parent_event_id":"0","process_id":7,"tab_id":4,
            "thread_id":3,"flags":0,"category":"vm",
            "type":if indirect { "wasm_indirect_overflow" } else { "wasm_dispatch_overflow" },
            "payload_encoding":"hex","payload_truncated":false,"payload":hex::encode(&payload),
            "payload_size":size})
    }

    /// Two closers of one window can each write its count, so the larger of
    /// them is the window's, and windows add up, over folds as within one.
    #[test]
    fn windows_add_up_and_a_repeated_count_of_one_does_not() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("events.jsonl");
        let mut other = record(5, false, 1_000, 11);
        other["process_id"] = json!(8);
        let first = [
            record(1, false, 1_000, 0),
            record(2, false, 1_001, 0),
            record(3, false, 1_000, 500),
            record(4, false, 1_000, 3),
            other,
            record(6, true, 1_000, 40),
        ];
        let write = |rows: &[Value]| {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&store)
                .unwrap();
            for row in rows {
                writeln!(file, "{row}").unwrap();
            }
        };
        write(&first);
        let mut indexes = Indexes::new(
            &store,
            &root.path().join("trace.jsonl"),
            &root.path().join("signals.jsonl"),
        );
        let mut refused = || {
            let far = Instant::now() + Duration::from_secs(60);
            let totals = indexes.event_totals(far).unwrap().unwrap();
            totals
                .refused_executions
                .map(|stream| (stream.named, stream.counted))
        };
        assert_eq!(refused(), [(2, 511), (0, 40)]);
        // The same record twice is damage and counts once; the third count of
        // the first window and the first of a later one are read afterwards.
        write(&[
            first[1].clone(),
            record(7, false, 1_000, 501),
            record(8, false, 9_000, 7),
        ]);
        assert_eq!(refused(), [(2, 519), (0, 40)]);
    }

    #[test]
    fn a_total_is_of_the_stream_and_its_absence_is_said() {
        let refused = [
            RefusedExecutions {
                named: 2,
                counted: 519,
            },
            RefusedExecutions::default(),
        ];
        let (count, sentence) = told(&refused, "native_wasm_dispatch_function_budget_incomplete");
        assert_eq!(count, Some(521));
        assert_eq!(
            sentence,
            "The windows of this br_table stream refused at least 521 executions in all, whichever reason they name: 2 by function and offset in wasm_dispatch_overflow records, and 519 only counted, without a site."
        );
        for reason in [
            "native_wasm_indirect_site_budget_incomplete",
            "native_wasm_execution_budget_incomplete",
        ] {
            assert_eq!(
                told(&refused, reason),
                (None, "No record says how many executions that is.".into()),
                "{reason}"
            );
        }
    }
}
