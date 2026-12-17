//! The browser's own account of each event stream against what the store
//! holds of it: the ledger
//! `issued = stored + queue_drops + burned + refused + unpublished`.
use super::{
    Cause, Certainty, Inputs, LISTED,
    broker::{BrokerView, Ending},
    listed, plural, text,
};
use serde_json::{Value, json};

pub(super) fn assess(inputs: &Inputs<'_>, broker: &BrokerView, causes: &mut Vec<Cause>) -> Value {
    let ends = inputs.ends;
    let live = broker.ending == Ending::Live;
    let reported = ends.reported.len() as u64;
    let unreported = ends.unreported.len() as u64;
    let mut listing = Vec::new();
    for stream in &ends.reported {
        listing.push(json!({
            "session_id": text(stream.session), "process_id": stream.end.process,
            "reported": true, "reason": stream.end.reason_name(),
            "first_sequence": text(stream.end.first), "last_sequence": text(stream.end.last),
            "issued": text(stream.end.issued()), "stored": text(stream.stored),
            "queue_drops": text(stream.end.drops), "burned": text(stream.end.burned),
            "refused": text(stream.end.refused),
            "unpublished": text(stream.end.unpublished), "missing": text(stream.missing()),
        }));
    }
    for stream in &ends.unreported {
        listing.push(json!({
            "session_id": text(stream.session), "process_id": stream.process,
            "reported": false, "sequence_holes": text(stream.holes),
        }));
    }
    let (listed_streams, omitted) = listed(listing);
    let summary = json!({
        "reported": text(reported), "unreported": text(unreported),
        "listed": listed_streams, "omitted": text(omitted),
    });
    // While the capture runs the counts are not final, and capture_running
    // already says nothing can be claimed.
    if live {
        return summary;
    }
    let missing: Vec<_> = ends
        .reported
        .iter()
        .filter(|stream| stream.missing() > 0)
        .collect();
    if !missing.is_empty() {
        let total = missing
            .iter()
            .fold(0u64, |sum, stream| sum.saturating_add(stream.missing()));
        let (streams, omitted) = listed(
            missing
                .iter()
                .map(|stream| {
                    json!({"session_id": text(stream.session), "process_id": stream.end.process,
                        "first_sequence": text(stream.end.first),
                        "last_sequence": text(stream.end.last),
                        "missing": text(stream.missing())})
                })
                .collect(),
        );
        causes.push(
            Cause::new(
                "stream_records_missing",
                Certainty::Loss,
                format!(
                    "{} the browser issued are not in the store, beyond what it counted as dropped, skipped or refused. Each stream's own numbers are listed.",
                    plural(total, "event", "events")
                ),
            )
            .count(total)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }
    let refused: u64 = ends
        .reported
        .iter()
        .fold(0, |sum, stream| sum.saturating_add(stream.end.refused));
    if refused > 0 {
        causes.push(
            Cause::new(
                "events_refused_at_admission",
                Certainty::Loss,
                format!(
                    "The browser turned away {} after they took a sequence number, so they are not in the store.",
                    plural(refused, "event", "events")
                ),
            )
            .count(refused),
        );
    }
    let unpublished: u64 = ends
        .reported
        .iter()
        .fold(0, |sum, stream| sum.saturating_add(stream.end.unpublished));
    if unpublished > 0 {
        causes.push(
            Cause::new(
                "events_unpublished",
                Certainty::Loss,
                format!(
                    "{} took a sequence number and were still being written when their process died, so they are not in the store.",
                    plural(unpublished, "event", "events")
                ),
            )
            .count(unpublished),
        );
    }
    let stalled: Vec<_> = ends
        .reported
        .iter()
        .filter(|stream| !stream.end.is_final())
        .map(|stream| json!({"session_id": text(stream.session), "process_id": stream.end.process}))
        .collect();
    if !stalled.is_empty() {
        let count = stalled.len() as u64;
        let (streams, omitted) = listed(stalled);
        causes.push(
            Cause::new(
                "stream_stalled",
                Certainty::Unproven,
                format!(
                    "{} gave up waiting for room and kept running. Its end record describes that moment, not the end of the stream.",
                    plural(count, "stream", "streams")
                ),
            )
            .count(count)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }
    if unreported > 0 {
        let (processes, omitted) = listed(
            ends.unreported
                .iter()
                .map(|stream| {
                    json!({"session_id": text(stream.session), "process_id": stream.process,
                    "sequence_holes": text(stream.holes)})
                })
                .collect(),
        );
        let why = if broker.browser_connected_at_stop {
            " The browser was still connected when the broker stopped, so it could not send them."
        } else {
            ""
        };
        causes.push(
            Cause::new(
                "browser_end_missing",
                Certainty::Unproven,
                format!(
                    "The browser did not report its final counts for {}, so loss at the start or end of {} cannot be ruled out.{why} Sequence holes inside them are not counted as loss: browsers through v0.6.0 skip one number for each request body they read.",
                    plural(unreported, "stream", "streams"),
                    if unreported == 1 { "it" } else { "them" }
                ),
            )
            .count(unreported)
            .with("streams", processes)
            .with("streams_omitted", json!(text(omitted))),
        );
    }
    if reported == 0 && unreported == 0 {
        causes.push(Cause::new(
            "no_streams",
            Certainty::Unproven,
            "The store holds no browser event stream, so there is nothing a completeness claim can rest on.",
        ));
    }
    let _ = LISTED;
    summary
}
