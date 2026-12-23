//! The requests a service worker answered whose answer no record holds
//! (protocol/native-network-v3.md "What a service worker answers"): a browser
//! that did not hand the answers over, or one that could not.
use crate::{
    error::Result,
    event_window,
    index_db::{self, SqlResult},
};
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;
use std::collections::HashMap;

/// The renderer's end of the request says a worker's response reached it.
const ANSWERED: i64 = 1;
/// The browser recorded that response.
const RECORDED: i64 = 2;

/// What one fold saw of each such request, by session and the renderer's
/// process and request ID, merged into its stored row in `write`.
#[derive(Default)]
pub(super) struct WorkerAnswers {
    requests: HashMap<[u64; 3], i64>,
}
impl WorkerAnswers {
    pub(super) fn record(&mut self, event: &Value) {
        let number = |key: &str| event_window::unsigned(&event[key]).unwrap_or(0);
        if event["category"] != "network"
            || number("flags") & 4 == 0
            || number("browser_context_id_high") != 0
            || number("browser_context_id_low") != 0
        {
            return;
        }
        let asked = number("initiator_process_id");
        let (process, request, seen) = match event["type"].as_str() {
            Some("response_started") if asked != 0 => {
                (asked, number("initiator_request_id"), RECORDED)
            }
            Some("request_completed") if asked == 0 => {
                (number("process_id"), number("request_id"), ANSWERED)
            }
            // A worker that rejects the request answers nothing.
            Some("request_failed") if asked == 0 && number("status_code") != 0 => {
                (number("process_id"), number("request_id"), ANSWERED)
            }
            _ => return,
        };
        *self
            .requests
            .entry([number("session_id"), process, request])
            .or_default() |= seen;
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for (key, seen) in self.requests.drain() {
            let [session, process, request] = key.map(index_db::key);
            transaction
                .prepare_cached(
                    "INSERT INTO summary_worker_answers(session, process, request, seen)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(session, process, request) DO UPDATE SET seen = seen | excluded.seen",
                )
                .sql()?
                .execute(params![session, process, request, seen])
                .sql()?;
        }
        Ok(())
    }
}

/// How many answers no record holds.
pub(super) fn unrecorded(connection: &Connection) -> Result<u64> {
    Ok(connection
        .prepare_cached("SELECT count(*) FROM summary_worker_answers WHERE seen = 1")
        .sql()?
        .query_row([], |row| row.get::<_, i64>(0))
        .sql()? as u64)
}
