//! The browser's own account of each event stream against what the store
//! holds of it: for every span of every stream, the exact ledger
//! `issued = stored + queue_drops + burned + refused + unpublished + excluded`.
use super::{
    Cause, Certainty, ExclusionCount, Inputs,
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
        "excluded": text(span.end.excluded),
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

/// Numbers the browser left out on purpose, by a session rule, after a page
/// process had numbered them (the requests of extension workers, and of
/// service workers no page used). The browser counts them and the page never
/// does. They close the ledger either way; what they are is another matter:
/// an exclusion only where the session also holds an exclusion record
/// (`capture_exclusion`) written by the stream that carries the end record,
/// which is the browser's, for that process. A stream end alone could call any
/// loss an exclusion, and a record in the page's own stream is the page's word
/// about itself, so neither backs it. The count comes from the browser process
/// and is as trusted as its other counts: it is not bounded by a guess of how
/// many records one request leaves, because a WebSocket or a stream of
/// requests has no such bound. The records count requests and the field counts
/// numbers, so the two are not compared, only that the carrier wrote one; the
/// classes it names are the cause's, so a count can be read against them.
fn excluded(inputs: &Inputs<'_>, causes: &mut Vec<Cause>) {
    let (mut backed, mut unbacked) = (Vec::new(), Vec::new());
    for stream in &inputs.ends.reported {
        let (mut held, mut unheld) = (0u128, 0u128);
        let mut classes: Vec<ExclusionCount> = Vec::new();
        for span in stream.effective() {
            let count = u128::from(span.end.excluded);
            if count == 0 {
                continue;
            }
            let key = (
                stream.session,
                u64::from(span.carrier),
                u64::from(stream.process),
            );
            match inputs.exclusion_records.get(&key) {
                Some(records) => {
                    held += count;
                    for record in records {
                        match classes.iter_mut().find(|known| known.class == record.class) {
                            Some(known) => known.count = known.count.max(record.count),
                            None => classes.push(*record),
                        }
                    }
                }
                None => unheld += count,
            }
        }
        if held > 0 {
            backed.push((stream, held, classes));
        }
        if unheld > 0 {
            unbacked.push((stream, unheld, Vec::new()));
        }
    }
    for (code, certainty, group) in [
        ("events_excluded", Certainty::Exclusion, backed),
        ("events_excluded_unbacked", Certainty::Unproven, unbacked),
    ] {
        if group.is_empty() {
            continue;
        }
        let total: u128 = group.iter().map(|(_, count, _)| count).sum();
        let (streams, omitted) = listed(
            group
                .iter()
                .map(|(stream, count, classes)| {
                    json!({"session_id": text(stream.session), "process_id": stream.process,
                        "count": wide(*count),
                        "classes": classes.iter().map(|class| json!({
                            "class": class.class, "unit": class.unit,
                            "browser_count": text(class.count),
                        })).collect::<Vec<_>>()})
                })
                .collect(),
        );
        let named: Vec<&str> = {
            let mut names: Vec<&str> = group
                .iter()
                .flat_map(|(_, _, classes)| classes.iter().map(|class| class.class))
                .collect();
            names.sort_unstable();
            names.dedup();
            names
        };
        let message = if certainty == Certainty::Exclusion {
            format!(
                "{} left out of the store on purpose, by a session rule ({}), after taking a sequence number. The browser counted each and wrote an exclusion record for each of these processes in its own stream. This is a named exclusion, not a loss.",
                plural_wide(total, "event was", "events were"),
                named.join(", ")
            )
        } else {
            format!(
                "The browser says {} left out by a session rule, but the stream that carries its end record holds no exclusion record (capture_exclusion) for these processes, so this cannot be told from a loss.",
                plural_wide(total, "event was", "events were")
            )
        };
        causes.push(
            Cause::new(code, certainty, message)
                .count_wide(total)
                .with("streams", streams)
                .with("streams_omitted", json!(text(omitted)))
                .with("classes", json!(named)),
        );
    }
}

pub(super) fn assess(inputs: &Inputs<'_>, broker: &BrokerView, causes: &mut Vec<Cause>) -> Value {
    // The end records are in the events, and the events are not all indexed.
    if inputs.index.behind() {
        return json!({"state": "index_behind", "listed": [], "omitted": "0"});
    }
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

    // The broker's category mask turned records away after the browser had
    // numbered them, so they show here as numbers not stored. They are the
    // named category_mask exclusion, and counting them again as a loss would
    // read a session that left them out on purpose as one that lost them.
    // They are not tied to a stream, so the allowance is taken off the total.
    let missing_total = sum(Span::missing);
    let masked = u128::from(broker.category_rejected).min(missing_total);
    let missing = missing_total - masked;
    if missing > 0 {
        let (streams, omitted) = naming(per_stream(&ends.reported, Span::missing));
        causes.push(
            Cause::new(
                "stream_records_missing",
                Certainty::Loss,
                format!(
                    "{} not in the store, beyond what it counted as dropped, burned, refused, unpublished or excluded{}. Each stream's own numbers are listed.",
                    plural_wide(
                        missing,
                        "event the browser issued is",
                        "events the browser issued are"
                    ),
                    if masked > 0 {
                        format!(" and what the category mask turned away ({masked})")
                    } else {
                        String::new()
                    }
                ),
            )
            .count_wide(missing)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted)))
            .with("explained_by_category_mask", json!(wide(masked))),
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
                    "The browser's end records account for {} more than their spans issued, counting what the store holds and what the producer says it dropped, burned, refused, left unpublished or excluded. Counts that cannot all be true prove nothing, so the stream cannot be shown complete.",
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
                    "The browser says {} used for something that is not an event. The store cannot show that none was an event, so the ledger cannot prove the stream complete. Browsers through v0.6.0 burn one number for each request body they read.",
                    plural_wide(burned, "sequence number was", "sequence numbers were")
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
                    "{} not in the store: the process died while writing {} and had already given {} a sequence number.",
                    plural_wide(unpublished, "event is", "events are"),
                    if unpublished == 1 { "it" } else { "them" },
                    if unpublished == 1 { "it" } else { "each" }
                ),
            )
            .count_wide(unpublished)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    excluded(inputs, causes);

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
                    "{} gave up waiting for room and kept running, and no later record restated that. An end record written then describes that moment, not the end of the stream.",
                    plural(count, "stream", "streams")
                ),
            )
            .count(count)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    // A reconfigured span has final counters, but the stream went on after it.
    // The stream is closed only by a later end record, so a last span that
    // still continues means the stream's real end was never reported.
    let open: Vec<_> = ends
        .reported
        .iter()
        .filter(|stream| {
            stream
                .effective()
                .last()
                .is_some_and(|span| span.end.continues())
        })
        .map(|stream| json!({"session_id": text(stream.session), "process_id": stream.process}))
        .collect();
    if !open.is_empty() {
        let count = open.len() as u64;
        let (streams, omitted) = listed(open);
        causes.push(
            Cause::new(
                "stream_not_closed",
                Certainty::Unproven,
                format!(
                    "{} last reported being reconfigured and going on, and no later end record closes that span, so what was recorded after it is not accounted for.",
                    plural(count, "stream", "streams")
                ),
            )
            .count(count)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    // An end record takes the number after the last one its span counts, in
    // the stream it ends. Another number means records were numbered after the
    // count was read, and the store cannot say whether they were stored.
    let off: Vec<_> = ends
        .reported
        .iter()
        .flat_map(|stream| {
            stream
                .spans
                .iter()
                .filter(|span| {
                    span.carrier == span.end.process
                        && span.sequence != span.end.last.saturating_add(1)
                })
                .map(move |span| {
                    json!({"session_id": text(stream.session), "process_id": stream.process,
                        "last_sequence": text(span.end.last),
                        "end_record_sequence": text(span.sequence)})
                })
        })
        .collect();
    if !off.is_empty() {
        let count = off.len() as u64;
        let (records, omitted) = listed(off);
        causes.push(
            Cause::new(
                "end_record_number_off",
                Certainty::Unproven,
                format!(
                    "{} did not take the number after the last one counted in it, so numbers were issued after the count was read (or the count is wrong), and events lost in between would not show in any ledger.",
                    plural(count, "end record", "end records")
                ),
            )
            .count(count)
            .with("records", records)
            .with("records_omitted", json!(text(omitted))),
        );
    }

    // Every stream numbers its records from 1, so the first span of a stream
    // that starts higher leaves the numbers before it in no span at all: the
    // first records of the stream were issued and nothing accounts for them.
    let late: Vec<_> = ends
        .reported
        .iter()
        .filter_map(|stream| {
            stream
                .effective()
                .next()
                .filter(|span| span.end.first > 1)
                .map(|span| {
                    json!({"session_id": text(stream.session), "process_id": stream.process,
                        "first_sequence": text(span.end.first)})
                })
        })
        .collect();
    if !late.is_empty() {
        let count = late.len() as u64;
        let (streams, omitted) = listed(late);
        causes.push(
            Cause::new(
                "stream_starts_late",
                Certainty::Unproven,
                format!(
                    "{} reported a first span that starts above number 1, so the numbers before it are in no span and the store cannot show that nothing was issued there.",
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
                    "{} stored outside every span the browser's end records declare, so no ledger covers what is there and the end records do not describe the stream.",
                    plural(outside, "record is", "records are")
                ),
            )
            .count(outside)
            .with("streams", streams)
            .with("streams_omitted", json!(text(omitted))),
        );
    }

    if unreported > 0 {
        // Without an end record, a stream is proven whole only up to its
        // highest stored number, and only when it starts at 1 and has no hole:
        // then every number from the first to the highest is a stored record.
        // A stream with a hole or a later start may have lost records, and the
        // store cannot say. Only a stop made on purpose under a running
        // browser, as it was asked to, can name the whole ones an exclusion.
        let (whole, unknown): (Vec<_>, Vec<_>) = ends
            .unreported
            .iter()
            .partition(|stream| broker.left_running && stream.low == 1 && stream.holes == 0);
        if !whole.is_empty() {
            let count = whole.len() as u64;
            let up_to = (count == 1).then(|| whole[0].high);
            let (processes, omitted) = listed(
                whole
                    .iter()
                    .map(|stream| {
                        json!({"session_id": text(stream.session), "process_id": stream.process,
                            "recorded_whole_up_to": text(stream.high)})
                    })
                    .collect(),
            );
            causes.push(
                Cause::new(
                    "streams_open_at_stop",
                    Certainty::Exclusion,
                    format!(
                        "{} recorded whole from number 1 up to {} (no sequence number is missing), and capture was stopped while the browser kept running, so what the browser sent after that is not here. This is a named exclusion, not a loss.",
                        plural(count, "stream", "streams"),
                        up_to.map_or_else(
                            || "its highest stored number (listed for each)".to_owned(),
                            |high| format!("number {high}")
                        )
                    ),
                )
                .count(count)
                .with("streams", processes)
                .with("streams_omitted", json!(text(omitted))),
            );
        }
        if !unknown.is_empty() {
            let count = unknown.len() as u64;
            let (processes, omitted) = listed(
                unknown
                    .iter()
                    .map(|stream| {
                        json!({"session_id": text(stream.session), "process_id": stream.process,
                            "sequence_holes": text(stream.holes),
                            "lowest_sequence": text(stream.low), "highest_sequence": text(stream.high)})
                    })
                    .collect(),
            );
            let why = if broker.left_running {
                " Capture was stopped while the browser kept running, but a stream that has a missing sequence number or does not start at 1 cannot be shown whole, so this is not named an exclusion."
            } else if broker.browser_connected_at_stop {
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
                        plural(count, "stream", "streams"),
                        if count == 1 { "it" } else { "them" }
                    ),
                )
                .count(count)
                .with("streams", processes)
                .with("streams_omitted", json!(text(omitted))),
            );
        }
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
                    "{} another span of the same stream without restating a stalled one, so two end records both claim the same numbers and neither can be trusted alone.",
                    plural(count, "span overlaps", "spans overlap")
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
                    "{} held by no stored record and by no span, so {} issued and never accounted for.",
                    plural_wide(
                        unaccounted,
                        "number between the spans of a stream is",
                        "numbers between the spans of a stream are"
                    ),
                    if unaccounted == 1 { "it was" } else { "they were" }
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
                    "{} less than the stalled record it restates did, and counters only grow, so one of the two records is wrong.",
                    plural(count, "span reports", "spans each report")
                ),
            )
            .count(count)
            .with("spans", spans)
            .with("spans_omitted", json!(text(omitted))),
        );
    }
}
