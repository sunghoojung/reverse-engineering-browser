//! A page whose process went away while its own code ran
//! (protocol/capture-completeness-v1.md, "A page that ended in its own code").
//! Two records say it together: the verifier's report, that the last thing in
//! the thread's stream is an entry into page code which never came back, and
//! the browser's end record of the process, that it exited before the session
//! stopped.
use super::{Cause, Certainty, Inputs, listed, plural, recording, text};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The end record's reason for a process that exited or crashed.
const EXITED: &str = "process_exit";
/// Streams kept from a report.
const KEPT: usize = 64;

/// A stream that ends inside page code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedInside {
    pub stream: u64,
    pub process_id: u64,
    pub thread_kind: u64,
}

/// Adds the stream the report's `entry` describes, when its process went away
/// inside page code. Reports of an earlier verifier do not say.
pub(super) fn note(entry: &Value, found: &mut Vec<EndedInside>, problems: &mut Vec<String>) {
    let number = |name: &str| entry[name].as_u64().unwrap_or_default();
    match &entry["ended_in_page_code"] {
        Value::Null | Value::Bool(false) => {}
        Value::Bool(true) if found.len() < KEPT => found.push(EndedInside {
            stream: number("stream"),
            process_id: number("process_id"),
            thread_kind: number("thread_kind"),
        }),
        Value::Bool(true) => {}
        _ => problems.push("ended_in_page_code is not true or false".to_owned()),
    }
}

/// The cause that names the pages which ended so. A process that was still
/// there when the session stopped is none of them: stopping a session ends its
/// pages wherever they are.
pub(super) fn cause(inputs: &Inputs<'_>, streams: &[EndedInside]) -> Option<Cause> {
    let exited: BTreeSet<u64> = inputs
        .ends
        .reported
        .iter()
        .filter(|stream| {
            stream
                .effective()
                .any(|span| span.end.reason_name() == EXITED)
        })
        .map(|stream| u64::from(stream.process))
        .collect();
    let ended: Vec<&EndedInside> = streams
        .iter()
        .filter(|stream| exited.contains(&stream.process_id))
        .collect();
    let first = ended.first()?;
    let processes = ended
        .iter()
        .map(|stream| stream.process_id)
        .collect::<BTreeSet<_>>()
        .len() as u64;
    let (listing, omitted) = listed(
        ended
            .iter()
            .map(|stream| {
                json!({"stream": text(stream.stream), "process_id": text(stream.process_id),
                    "thread_kind": recording::thread_kind(stream.thread_kind)})
            })
            .collect(),
    );
    Some(
        Cause::new(
            "rest_of_crashed_or_closed_page",
            Certainty::Exclusion,
            format!(
                "{} went away while the code of a page ran (first: process {}, {}, stream {}): the page crashed, or it was closed in the middle of a task. The recording holds what happened up to there and nothing after it. The browser recorded only that the process exited, so which of the two it was is not in the session.",
                plural(processes, "process", "processes"),
                first.process_id,
                recording::thread_kind(first.thread_kind),
                first.stream
            ),
        )
        .count(processes)
        .with("streams", listing)
        .with("streams_omitted", json!(text(omitted))),
    )
}
