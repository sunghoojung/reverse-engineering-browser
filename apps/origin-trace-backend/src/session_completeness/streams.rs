//! The browser's own account of each event stream against what the store
//! holds of it: for every span of every stream, the exact ledger
//! `issued = stored + queue_drops + burned + refused + unpublished`.
use super::{
    Cause, Certainty, Inputs,
    broker::{BrokerView, Ending},
    listed, plural, plural_wide, text, wide,
};
use crate::event_index::{Problem, ReportedStream, Span};
use serde_json::{Value, json};

/// Spans of one stream a listing shows by name.
const SPANS_LISTED: usize = 8;

fn span_json(span: &Span) -> Value {
    json!({
        "reason": span.end.reason_name(),
        "first_sequence": text(span.end.first), "last_sequence": text(span.end.last),
        "issued": text(span.end.issued()), "stored": text(span.stored),
        "queue_drops": text(span.end.drops), "burned": text(span.end.burned),
        "refused": text(span.end.refused), "unpublished": text(span.end.unpublished),
        "missing": wide(span.missing()), "overclaimed": wide(span.overclaimed()),
        "restated": span.restated,
        "end_record": {"process_id": span.carrier, "sequence": text(span.sequence)},
    })
}

fn stream_json(stream: &ReportedStream) -> Value {
    let spans: Vec<Value> = stream
        .spans
        .iter()
        .take(SPANS_LISTED)
        .map(span_json)
        .collect();
    json!({
        "session_id": text(stream.session), "process_id": stream.process, "reported": true,
        "spans": spans,
        "spans_omitted": text(stream.spans.len().saturating_sub(SPANS_LISTED) as u64),
        "records_outside_spans": text(stream.outside),
    })
}

/// The streams a cause names, each with the count that matters to it.
fn naming<'a>(streams: impl Iterator<Item = (&'a ReportedStream, String)>) -> (Value, u64) {
    listed(
        streams
            .map(|(stream, count)| {
                json!({"session_id": text(stream.session), "process_id": stream.process,
                    "count": count})
            })
            .collect(),
    )
}

/// One stream's total of `value` over its effective spans.
fn per_stream(
    streams: &[ReportedStream],
    value: fn(&Span) -> u128,
) -> impl Iterator<Item = (&ReportedStream, String)> {
    streams.iter().filter_map(move |stream| {
        let total: u128 = stream.effective().map(value).sum();
        (total > 0).then(|| (stream, wide(total)))
    })
}

pub(super) fn assess(inputs: &Inputs<'_>, broker: &BrokerView, causes: &mut Vec<Cause>) -> Value {
    let ends = inputs.ends;
    let live = broker.ending == Ending::Live;
    let reported = ends.reported.len() as u64;
    let unreported = ends.unreported.len() as u64;
    let mut listing: Vec<Value> = ends.reported.iter().map(stream_json).collect();
    for stream in &ends.unreported {
        listing.push(json!({
            "session_id": text(stream.session), "process_id": stream.process,
            "reported": false, "sequence_holes": text(stream.holes),
        }));
    }
    let (listed_streams, omitted) = listed(listing);
    let summary = json!({
        "reported": text(reported), "unreported": text(unreported),
        "end_records": text(ends.end_records),
        "listed": listed_streams, "omitted": text(omitted),
    });
    // While the capture runs the counts are not final, and capture_running
    // already says nothing can be claimed.
    if live {
        return summary;
    }
    let sum = |value: fn(&Span) -> u128| -> u128 {
        ends.reported
            .iter()
            .flat_map(ReportedStream::effective)
            .map(value)
            .sum()
    };

    // The broker counts every end record it accepted. The store must hold
    // as many, no more and no fewer: a short store lost a report of final
    // counts, an extra one holds a record the broker never wrote.
    if let Some(accepted) = broker.stream_ends {
        let stored = ends.end_records;
        if stored < accepted {
            causes.push(
                Cause::new(
                    "end_records_lost",
                    Certainty::Loss,
                    format!(
                        "The broker accepted {} but the store holds {}, so {} of a browser's final counts left it.",
                        plural(accepted, "end record", "end records"),
                        text(stored),
                        plural(accepted - stored, "report", "reports")
                    ),
                )
                .count(accepted - stored)
                .with("broker_accepted", json!(text(accepted)))
                .with("stored", json!(text(stored))),
            );
        } else if stored > accepted {
            causes.push(
                Cause::new(
                    "end_records_unexplained",
                    Certainty::Unproven,
                    format!(
                        "The store holds {} end records and the broker accepted {}, so {} of them did not come through the broker.",
                        text(stored),
                        text(accepted),
                        stored - accepted
                    ),
                )
                .count(stored - accepted)
                .with("broker_accepted", json!(text(accepted)))
                .with("stored", json!(text(stored))),
            );
        }
    }

    let missing = sum(Span::missing);
    if missing > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, Span::missing));
        causes.push(
            Cause::new(
                "stream_records_missing",
                Certainty::Loss,
                format!(
                    "{} the browser issued are not in the store, beyond what it counted as dropped, burned, refused or unpublished. Each stream's own numbers are listed.",
                    plural_wide(missing, "event", "events")
                ),
            )
            .count_wide(missing)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    let overclaimed = sum(Span::overclaimed);
    if overclaimed > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, Span::overclaimed));
        causes.push(
            Cause::new(
                "stream_ledger_overclaims",
                Certainty::Unproven,
                format!(
                    "The browser's end records account for {} more than their spans issued, counting what the store holds and what the producer says it dropped, burned, refused or left unpublished. Counts that cannot all be true prove nothing, so the stream cannot be shown complete.",
                    plural_wide(overclaimed, "number", "numbers")
                ),
            )
            .count_wide(overclaimed)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    let burned = sum(|span| u128::from(span.end.burned));
    if burned > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, |span| {
            u128::from(span.end.burned)
        }));
        causes.push(
            Cause::new(
                "burned_numbers_unverified",
                Certainty::Unproven,
                format!(
                    "The browser says {} were used for something that is not an event. The store cannot show that none of them was an event, so the ledger cannot prove the stream complete. Browsers through v0.6.0 burn one number for each request body they read.",
                    plural_wide(burned, "sequence number", "sequence numbers")
                ),
            )
            .count_wide(burned)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    let refused = sum(|span| u128::from(span.end.refused));
    if refused > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, |span| {
            u128::from(span.end.refused)
        }));
        causes.push(
            Cause::new(
                "events_refused_at_admission",
                Certainty::Loss,
                format!(
                    "The browser turned away {} after they took a sequence number, so they are not in the store.",
                    plural_wide(refused, "event", "events")
                ),
            )
            .count_wide(refused)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    let unpublished = sum(|span| u128::from(span.end.unpublished));
    if unpublished > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, |span| {
            u128::from(span.end.unpublished)
        }));
        causes.push(
            Cause::new(
                "events_unpublished",
                Certainty::Loss,
                format!(
                    "{} took a sequence number and were still being written when their process died, so they are not in the store.",
                    plural_wide(unpublished, "event", "events")
                ),
            )
            .count_wide(unpublished)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    let stalled: Vec<_> = ends
        .reported
        .iter()
        .filter(|stream| stream.effective().any(|span| !span.end.is_final()))
        .map(|stream| json!({"session_id": text(stream.session), "process_id": stream.process}))
        .collect();
    if !stalled.is_empty() {
        let count = stalled.len() as u64;
        let (streams, omitted) = listed(stalled);
        causes.push(
            Cause::new(
                "stream_stalled",
                Certainty::Unproven,
                format!(
                    "{} gave up waiting for room and kept running, and no later record restated it. Its end record describes that moment, not the end of the stream.",
                    plural(count, "stream", "streams")
                ),
            )
            .count(count)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    problems(ends.reported.as_slice(), causes);

    let outside: u64 = ends
        .reported
        .iter()
        .fold(0, |sum, stream| sum.saturating_add(stream.outside));
    if outside > 0 {
        let (streams, omitted) = naming(
            ends.reported
                .iter()
                .filter(|stream| stream.outside > 0)
                .map(|stream| (stream, text(stream.outside))),
        );
        causes.push(
            Cause::new(
                "records_outside_spans",
                Certainty::Unproven,
                format!(
                    "{} are stored outside every span the browser's end records declare, so no ledger covers them and the end records do not describe the stream.",
                    plural(outside, "record", "records")
                ),
            )
            .count(outside)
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
    summary
}

/// Spans of one stream that contradict each other.
fn problems(streams: &[ReportedStream], causes: &mut Vec<Cause>) {
    let mut overlaps = Vec::new();
    let mut gaps = Vec::new();
    let mut regressions = Vec::new();
    let mut unaccounted: u128 = 0;
    for stream in streams {
        let named = |detail: Value| {
            let mut value =
                json!({"session_id": text(stream.session), "process_id": stream.process});
            if let (Some(target), Some(extra)) = (value.as_object_mut(), detail.as_object()) {
                target.extend(extra.clone());
            }
            value
        };
        for problem in &stream.problems {
            match problem {
                Problem::Overlap {
                    first,
                    last,
                    other_first,
                    other_last,
                } => overlaps.push(named(json!({
                    "span": {"first_sequence": text(*first), "last_sequence": text(*last)},
                    "overlaps": {"first_sequence": text(*other_first),
                        "last_sequence": text(*other_last)},
                }))),
                Problem::Gap {
                    after,
                    before,
                    unaccounted: count,
                } => {
                    unaccounted += u128::from(*count);
                    gaps.push(named(json!({
                        "after_sequence": text(*after), "before_sequence": text(*before),
                        "count": text(*count),
                    })));
                }
                Problem::Regress { first, last } => regressions.push(named(json!({
                    "span": {"first_sequence": text(*first), "last_sequence": text(*last)},
                }))),
            }
        }
    }
    if !overlaps.is_empty() {
        let count = overlaps.len() as u64;
        let (spans, omitted) = listed(overlaps);
        causes.push(
            Cause::new(
                "span_overlap",
                Certainty::Unproven,
                format!(
                    "{} of a stream overlap another span of it without restating a stalled one, so two end records both claim the same numbers and neither can be trusted alone.",
                    plural(count, "span", "spans")
                ),
            )
            .count(count)
            .with("spans", spans)
            .with("spans_omitted", json!(text(omitted))),
        );
    }
    if !gaps.is_empty() {
        let (spans, omitted) = listed(gaps);
        causes.push(
            Cause::new(
                "span_gap",
                Certainty::Loss,
                format!(
                    "{} between the spans of a stream are held by no stored record and by no span, so they were issued and never accounted for.",
                    plural_wide(unaccounted, "number", "numbers")
                ),
            )
            .count_wide(unaccounted)
            .with("gaps", spans)
            .with("gaps_omitted", json!(text(omitted))),
        );
    }
    if !regressions.is_empty() {
        let count = regressions.len() as u64;
        let (spans, omitted) = listed(regressions);
        causes.push(
            Cause::new(
                "span_counters_regress",
                Certainty::Unproven,
                format!(
                    "{} restating a stalled record report less than it did, and counters only grow, so one of the two records is wrong.",
                    plural(count, "span", "spans")
                ),
            )
            .count(count)
            .with("spans", spans)
            .with("spans_omitted", json!(text(omitted))),
        );
    }
}
