//! The API calls this backend has not answered yet, which `/api/health`
//! reports beside the free reader slots, so a stuck backend and a busy one can
//! be told apart from outside.

use super::{EXPORT_PLACES, READER_SLOTS};
use crate::validation;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Its lock is private and held only to add, remove or list calls, never
/// while anything is read or waited for, so health answers while every reader
/// slot and every other lock is taken.
#[derive(Default)]
pub(super) struct ApiCalls(Mutex<Calls>);

#[derive(Default)]
struct Calls {
    received: u64,
    answered: u64,
    open: BTreeMap<u64, Call>,
    streams: u64,
    streaming: BTreeMap<u64, Call>,
}
struct Call {
    method: String,
    path: String,
    /// When the call arrived, plus the wait it asked for: a call that waits on
    /// purpose is not late until that wait is over. When its answer started,
    /// for one that is streaming.
    since: Instant,
}

/// One call from its arrival to its answer, or until its client goes away.
/// An answer that streams its body counts once the stream starts; while the
/// stream holds a place that others wait for, `Streaming` lists it.
pub(super) struct OpenCall<'a> {
    calls: &'a ApiCalls,
    id: u64,
    answered: bool,
}
impl OpenCall<'_> {
    pub(super) fn answered(mut self) {
        self.answered = true;
    }
}
impl Drop for OpenCall<'_> {
    fn drop(&mut self) {
        let mut calls = self.calls.lock();
        calls.open.remove(&self.id);
        calls.answered += u64::from(self.answered);
    }
}

/// An answer whose body is being sent and that holds one of the places which
/// limit how many such answers run at once.
pub(super) struct Streaming {
    calls: Arc<ApiCalls>,
    id: u64,
}
impl Streaming {
    pub(super) fn new(calls: &Arc<ApiCalls>, method: &str, path: &str, since: Instant) -> Self {
        let mut open = calls.lock();
        open.streams += 1;
        let id = open.streams;
        let call = Call {
            method: method.to_owned(),
            path: path.to_owned(),
            since,
        };
        open.streaming.insert(id, call);
        drop(open);
        Self {
            calls: calls.clone(),
            id,
        }
    }
}
impl Drop for Streaming {
    fn drop(&mut self) {
        self.calls.lock().streaming.remove(&self.id);
    }
}

impl ApiCalls {
    fn lock(&self) -> MutexGuard<'_, Calls> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(super) fn open(&self, method: &str, path: &str, query: &str) -> OpenCall<'_> {
        let call = Call {
            method: method.to_owned(),
            path: path.to_owned(),
            since: Instant::now() + asked_wait(method, path, query),
        };
        let mut calls = self.lock();
        calls.received += 1;
        let id = calls.received;
        calls.open.insert(id, call);
        OpenCall {
            calls: self,
            id,
            answered: false,
        }
    }
}

/// Whether a call asked to wait on the server, so that it has no work of its
/// own to finish.
pub(super) fn waits(method: &str, path: &str, query: &str) -> bool {
    !asked_wait(method, path, query).is_zero()
}

impl ApiCalls {
    /// The path names the read. Its query can hold captured values, so it is
    /// left out.
    pub(super) fn document(&self, free_reader_slots: usize, free_export_places: usize) -> Value {
        let now = Instant::now();
        let calls = self.lock();
        let oldest = |calls: &BTreeMap<u64, Call>, duration: &str| {
            calls
                .values()
                .filter(|call| call.since <= now)
                .min_by_key(|call| call.since)
                .map(|call| {
                    json!({
                        "method": call.method,
                        "path": call.path,
                        duration: (now - call.since).as_millis() as u64,
                    })
                })
        };
        json!({
            "reader_slots": READER_SLOTS,
            "free_reader_slots": free_reader_slots,
            "answered": calls.answered,
            "unanswered": calls.open.len(),
            "oldest_unanswered": oldest(&calls.open, "waiting_ms"),
            "export_places": EXPORT_PLACES,
            "free_export_places": free_export_places,
            "streaming": calls.streaming.len(),
            "oldest_streaming": oldest(&calls.streaming, "open_ms"),
        })
    }
}

/// The wait on the server that a call asks for with the parameter its
/// operation names in `x-reb-wait-parameter`.
fn asked_wait(method: &str, path: &str, query: &str) -> Duration {
    let operation = &validation::SPEC["paths"][path][method.to_ascii_lowercase()];
    let Some(name) = operation["x-reb-wait-parameter"].as_str() else {
        return Duration::ZERO;
    };
    let asked = url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.parse().ok());
    let default = || {
        operation["parameters"]
            .as_array()?
            .iter()
            .find(|parameter| parameter["name"] == name)?["schema"]["default"]
            .as_u64()
    };
    Duration::from_millis(asked.or_else(default).unwrap_or(0).min(60_000))
}
