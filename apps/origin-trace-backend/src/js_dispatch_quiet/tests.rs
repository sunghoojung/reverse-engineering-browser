//! Stored records of armed scripts, as the overlay and the launcher write
//! them, and what the stored bytes say about their digests.
use super::*;
use crate::{
    compiled_script::tests as compiled_records, vm_opcode::native_js::tests as dispatches,
};
use serde_json::json;

/// The session every record below belongs to.
pub(crate) const SESSION: &str = "9";

/// A record's place: the context that ran, and its thread.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    pub context: u64,
    pub thread: u32,
    /// The payload's realm byte: 1 document, 2 dedicated, 3 shared, 4 service.
    pub realm: u8,
}

pub(crate) const fn place(context: u64, thread: u32, realm: u8) -> Place {
    Place {
        context,
        thread,
        realm,
    }
}

fn placed(mut event: Value, sequence: u64, at: Place) -> Value {
    event["session_id"] = json!(SESSION);
    event["sequence_number"] = json!(sequence.to_string());
    event["thread_id"] = json!(at.thread);
    event
}

/// A `script_compiled` record of `source`, which made a script.
pub(crate) fn compiled(sequence: u64, source: &str, at: Place) -> Value {
    let mut payload = compiled_records::payload(0);
    payload[24..32].copy_from_slice(&at.context.to_le_bytes());
    payload[32..40].copy_from_slice(&(source.len() as u64).to_le_bytes());
    payload[40..72].copy_from_slice(&Sha256::digest(source));
    let mut event = placed(compiled_records::event(sequence, &payload), sequence, at);
    let frame = if at.realm == 1 { at.context } else { 0 };
    event["frame_id"] = json!(frame.to_string());
    event
}

/// A version 4 dispatch record of the `switch` at `anchor` of `source`.
pub(crate) fn dispatched(sequence: u64, source: &str, anchor: u32, at: Place) -> Value {
    let mut payload = dispatches::record(source, anchor, 1);
    (payload[0], payload[88]) = (4, at.realm);
    if at.realm == 2 {
        payload[80] = 1;
    }
    let mut event = placed(dispatches::event(sequence, &payload), sequence, at);
    event["frame_id"] = json!(at.context.to_string());
    event["process_id"] = json!(4);
    event
}

/// The renderer's gap for a site compiled before it was armed. It names a
/// thread and no context.
pub(crate) fn unarmed(sequence: u64, slot: usize, at: Place) -> Value {
    let reason = format!("native_js_dispatch_site_{slot}_compiled_before_arming");
    let mut event = compiled(sequence, "", at);
    event["category"] = json!("vm");
    event["type"] = json!("gap");
    event["frame_id"] = json!("0");
    event["payload_size"] = json!(reason.len());
    event["payload"] = json!(hex::encode(reason));
    event
}

/// Writes the launcher's site file beside `store`: one `switch` site for each
/// anchor, naming the artifact bytes it came from.
pub(crate) fn arm(store: &Path, sites: &[(&str, &[u8], u32)]) {
    let rows = sites
        .iter()
        .map(|(source, artifact, anchor)| {
            let key = native_js::source_key(source.as_bytes()).unwrap();
            json!({"anchor_offset":anchor,"artifact_id":"1",
                "artifact_sha256":hex::encode(Sha256::digest(artifact)),"byte_offset":anchor,
                "shape":"switch","source_length":key.length,
                "source_sha256":hex::encode(key.sha256)})
        })
        .collect::<Vec<_>>();
    std::fs::write(
        store.with_file_name(SITES_FILE),
        json!({"sites":rows,"version":1}).to_string(),
    )
    .unwrap();
}

pub(crate) fn keep_blob(artifacts: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let name = hex::encode(Sha256::digest(bytes));
    std::fs::write(artifacts.join(format!("blobs/{name}.bin")), bytes).unwrap();
}

const SOURCE: &str = "switch (a) {} switch (b) {}";

fn quiet(armed: &Armed, events: &[Value]) -> Vec<(u64, Vec<usize>)> {
    let mut seen = Seen::default();
    events
        .iter()
        .filter_map(fact)
        .for_each(|fact| seen.add(fact));
    report(armed, &seen)
        .contexts
        .into_iter()
        .map(|quiet| (quiet.context, quiet.slots.into_iter().collect()))
        .collect()
}

#[test]
fn a_context_is_quiet_for_each_site_with_neither_a_record_nor_a_gap_of_its_thread() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    arm(
        &store,
        &[
            (SOURCE, SOURCE.as_bytes(), 0),
            (SOURCE, SOURCE.as_bytes(), 14),
        ],
    );
    let armed = Armed::load(&store, root.path()).unwrap().unwrap();
    let document = place(10, 5, 1);
    // Two frames on one main thread: the thread's gap stands for both.
    let frame = place(11, 5, 1);
    let dedicated = place(20, 6, 2);
    let events = [
        compiled(1, SOURCE, document),
        compiled(2, SOURCE, frame),
        compiled(3, SOURCE, dedicated),
        dispatched(4, SOURCE, 0, document),
        unarmed(5, 1, document),
        // The same thread number in another process says nothing about it.
        {
            let mut other = unarmed(6, 0, dedicated);
            other["process_id"] = json!(5);
            other
        },
        dispatched(7, SOURCE, 14, dedicated),
    ];
    assert_eq!(quiet(&armed, &events), [(11, vec![0]), (20, vec![0])]);
}

#[test]
fn a_byte_order_mark_in_the_analyzed_artifact_does_not_hide_the_compile() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    let marked = format!("\u{feff}{SOURCE}");
    keep_blob(root.path(), marked.as_bytes());
    arm(&store, &[(SOURCE, marked.as_bytes(), 0)]);
    let armed = Armed::load(&store, root.path()).unwrap().unwrap();
    // Blink strips the mark, so V8 compiled the text without it.
    assert_eq!(
        quiet(&armed, &[compiled(1, SOURCE, place(10, 5, 1))]),
        [(10, vec![0])]
    );
}

#[test]
fn a_site_file_that_cannot_be_read_is_said_and_none_is_nothing() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("events.jsonl");
    assert!(Armed::load(&store, root.path()).unwrap().is_none());
    std::fs::write(store.with_file_name(SITES_FILE), "{").unwrap();
    assert!(Armed::load(&store, root.path()).is_err());
    std::fs::write(store.with_file_name(SITES_FILE), r#"{"sites":[{}]}"#).unwrap();
    assert!(Armed::load(&store, root.path()).is_err());
}
