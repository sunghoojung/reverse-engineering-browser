//! What a Console poll took out of the page and nobody was given yet. A poll
//! takes its messages for good, so the ones of a poll that was cancelled come
//! with the next poll of the same document.
use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};

/// The largest count of drops an answer may name (`NativeConsoleRuntime`).
const MOST_DROPPED: u64 = i32::MAX as u64;

/// One document's messages, or its resource completions.
#[derive(Clone, PartialEq)]
pub(super) struct Poll {
    /// The backend the document belongs to.
    backend: String,
    target: String,
    list: &'static str,
}

impl Poll {
    /// The poll a call is, if it is one. `body` is as the backend reads it.
    pub(super) fn of(backend: &str, tool: &str, body: &Value) -> Option<Self> {
        let list = match body["command"]["operation"].as_str() {
            Some("poll") => "messages",
            Some("traffic") => "events",
            _ => return None,
        };
        (tool == "native_console_action" && body["action"] == "runtime").then(|| Self {
            backend: backend.to_owned(),
            target: match &body["target_id"] {
                Value::String(target) => target.clone(),
                target => target.to_string(),
            },
            list,
        })
    }
}

struct Taken {
    poll: Poll,
    rows: Vec<Value>,
    dropped: u64,
    /// Whether the answer of the poll that runs holds them.
    offered: bool,
}

#[derive(Default)]
pub(super) struct Polled(Mutex<Vec<Taken>>);

impl Polled {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Puts what earlier polls took before what this one did, and keeps it all
    /// until `landed` says that the answer went out.
    pub(super) fn join(&self, poll: &Poll, answer: &mut Value) {
        // Looked up without an index, which would write what is not there.
        let Some(runtime) = answer.get_mut("runtime") else {
            return;
        };
        let Some(rows) = runtime.get_mut(poll.list).and_then(Value::as_array_mut) else {
            return;
        };
        let mut polled = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = match polled.iter().position(|taken| taken.poll == *poll) {
            Some(index) => index,
            None => {
                polled.push(Taken {
                    poll: poll.clone(),
                    rows: Vec::new(),
                    dropped: 0,
                    offered: false,
                });
                polled.len() - 1
            }
        };
        let taken = &mut polled[index];
        taken.rows.append(rows);
        rows.clone_from(&taken.rows);
        let dropped = runtime["dropped"].as_u64().unwrap_or(0) + taken.dropped;
        taken.dropped = dropped.min(MOST_DROPPED);
        if taken.dropped > 0 {
            runtime["dropped"] = json!(taken.dropped);
        }
        taken.offered = true;
    }

    /// The call of a poll is over, and its answer was written or not wanted.
    pub(super) fn landed(&self, poll: &Poll, written: bool) {
        let mut polled = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if written {
            polled.retain(|taken| taken.poll != *poll || !taken.offered);
        } else if let Some(taken) = polled.iter_mut().find(|taken| taken.poll == *poll) {
            taken.offered = false;
        }
    }
}
