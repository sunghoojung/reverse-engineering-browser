//! Native debugger observations and the Console's document-start output.

use super::{App, Query};
use crate::{
    error::{Error, Result},
    validation,
};
use serde_json::{Value, json};

impl App {
    pub(super) async fn native_debugger_route(&self, q: Query) -> Result<Value> {
        let query = native_debugger_query(&q)?;
        let console = self.native_console.state().await;
        let watch = self.native_console.watch();
        let (store, indexes) = (self.options.store.clone(), self.indexes.clone());
        // The peer exchange blocks, like the live Wasm read.
        let pause = self.native_debugger_pause.clone();
        tokio::task::spawn_blocking(move || {
            crate::native_debugger::state(&store, &indexes, &console, watch, &query, &pause)
        })
        .await
        .map_err(|_| Error::new(500, "Native debugger state read failed"))?
    }
    pub(super) async fn document_start_route(&self, q: Query) -> Result<Value> {
        if q.0.keys().any(|key| key != "after_sequence") {
            return Err(Error::bad(
                "Document-start reads take only an optional after_sequence cursor",
            ));
        }
        // A misspelled cursor must fail rather than silently replay the
        // whole retained page as if it were new output.
        let after = match q.one("after_sequence")? {
            Some(value) => {
                validation::canonical(&json!(value), 64, false, "Document-start output cursor")?
            }
            None => 0,
        };
        self.native_console.document_start(after).await
    }
}

/// `get_native_debugger` filters: one observation type, one native frame
/// named by all three identities, and a backward byte cursor.
fn native_debugger_query(q: &Query) -> Result<crate::debugger_observation::Query> {
    use crate::debugger_observation::{PAGE, Query as Observations, RECENT, TYPES, Thread};
    q.only(
        &[
            "type",
            "session_id",
            "process_id",
            "frame_id",
            "before",
            "limit",
        ],
        &[],
    )?;
    let kind = match q.one("type")? {
        Some(kind) => Some(
            *TYPES
                .iter()
                .find(|known| **known == kind)
                .ok_or_else(|| Error::bad(format!("type must be one of {}", TYPES.join(", "))))?,
        ),
        None => None,
    };
    let thread = match ["session_id", "process_id", "frame_id"].map(|key| q.0.contains_key(key)) {
        [false, false, false] => None,
        [true, true, true] => Some(Thread {
            session: q.number("session_id", None, 64, true)?,
            process: q.number("process_id", None, 32, true)?,
            frame: q.number("frame_id", None, 64, true)?,
        }),
        _ => {
            return Err(Error::bad(
                "A thread scope names session_id, process_id and frame_id together",
            ));
        }
    };
    let before = match q.one("before")? {
        Some(_) => Some(q.number("before", None, 64, false)?),
        None => None,
    };
    Ok(Observations {
        kind,
        thread,
        before,
        limit: q.limit(RECENT, PAGE)?,
    })
}
