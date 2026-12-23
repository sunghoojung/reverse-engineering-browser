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

/// The renderer's end of the request says a worker's response reached it, or
/// the network's in a race with the worker.
const ANSWERED: i64 = 1;
/// The browser recorded the worker's response.
const RECORDED: i64 = 2;
/// The network answered the request too, in a race with the worker.
const RACED: i64 = 4;
/// In the row of a session's request 0: its browser hands workers' answers
/// over, so a race with none was won by the network.
const HANDED_OVER: i64 = 8;
/// The first payload version of the request stacks of such a browser: the
/// change that hands the answers over made it.
const STACK_VERSION: u8 = 4;

/// What one fold saw of each such request, by session and the renderer's
/// process and request ID, merged into its stored row in `write`.
#[derive(Default)]
pub(super) struct WorkerAnswers {
    requests: HashMap<[u64; 3], i64>,
}
impl WorkerAnswers {
    pub(super) fn record(&mut self, event: &Value) {
        let kind = event["type"].as_str().unwrap_or("");
        if event["category"] != "network"
            || !matches!(
                kind,
                "response_started"
                    | "request_completed"
                    | "request_failed"
                    | "request_initiator_stack"
            )
        {
            return;
        }
        let number = |key: &str| event_window::unsigned(&event[key]).unwrap_or(0);
        let mut see = |process: u64, request: u64, seen: i64| {
            let key = [number("session_id"), process, request];
            *self.requests.entry(key).or_default() |= seen;
        };
        let asked = number("initiator_process_id");
        let from_worker = number("flags") & 4 != 0;
        let network =
            number("browser_context_id_high") != 0 || number("browser_context_id_low") != 0;
        match kind {
            "request_initiator_stack" => {
                if event["payload"]
                    .as_str()
                    .and_then(|payload| u8::from_str_radix(payload.get(..2)?, 16).ok())
                    .is_some_and(|version| version >= STACK_VERSION)
                {
                    see(0, 0, HANDED_OVER);
                }
            }
            "response_started" if asked != 0 && network => {
                see(asked, number("initiator_request_id"), RACED);
            }
            "response_started" if asked != 0 && from_worker => {
                see(asked, number("initiator_request_id"), RECORDED);
                see(0, 0, HANDED_OVER);
            }
            "response_started" => {}
            // A worker that rejects the request answers nothing.
            "request_failed" if number("status_code") == 0 => {}
            _ if asked == 0 && from_worker && !network => {
                see(number("process_id"), number("request_id"), ANSWERED);
            }
            _ => {}
        }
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

/// What no record says of the workers' answers.
#[derive(Clone, Copy, Default)]
pub(super) struct Unrecorded {
    /// Answers the page received that no record holds.
    pub(super) answers: u64,
    /// Requests that raced a worker against the network, which answered them
    /// too, in a session that does not say which side the page heard.
    pub(super) races: u64,
}

pub(super) fn unrecorded(connection: &Connection) -> Result<Unrecorded> {
    let mut statement = connection
        .prepare_cached(
            "SELECT seen, count(*), EXISTS (SELECT 1 FROM summary_worker_answers AS browser
                WHERE browser.session = answered.session AND process = 0 AND request = 0)
             FROM summary_worker_answers AS answered WHERE seen IN (1, 5) GROUP BY session, seen",
        )
        .sql()?;
    let mut rows = statement.query([]).sql()?;
    let mut found = Unrecorded::default();
    while let Some(row) = rows.next().sql()? {
        let count = row.get::<_, i64>(1).sql()? as u64;
        if row.get::<_, i64>(0).sql()? == ANSWERED {
            found.answers += count;
        } else if !row.get::<_, bool>(2).sql()? {
            found.races += count;
        }
    }
    Ok(found)
}
