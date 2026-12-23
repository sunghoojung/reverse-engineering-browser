//! The backward walk from a request: identity edges first, then an exact
//! value-flow link where identity ends, and a bounded time-adjacent row
//! reported beside a gap, never in place of it.
use super::{
    Evidence, RELATIONS, Reference, RequestBodies, RetainedBody, SOURCES, gap, reference, step,
};
use crate::{count_text::plural, error::Result, evidence, validation};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

// `monotonic_time_ns` proximity is a declared correlation input in its own
// right, and a weaker one than the identity keys the edge index joins on. It is
// consulted only where the identity chain has already ended, and only for a
// cross-process record of the same retained request: the renderer-to-browser
// hop that initiator resolution failed to close. One millisecond bounds that
// hop with room to spare while staying far below navigation scale.
const ADJACENCY_WINDOW_NS: u64 = 1_000_000;
// Canonical decimal only, as the step projection requires, so a sibling the
// projection would refuse never counts toward the uniqueness test.
fn monotonic(value: &Value) -> Option<u64> {
    validation::canonical(&value["monotonic_time_ns"], 64, false, "monotonic_time_ns").ok()
}
// Exactly one surviving candidate, or none. Two adjacent records are a tie this
// function must not break; reporting the nearer one would present a choice
// between guesses as evidence. A candidate must also sit at or before the
// current event, so cross-process clock skew can drop a real pair but can never
// invent an order. `siblings` are the events that carry the current event's
// request ID.
fn adjacent_candidate(
    siblings: &[Value],
    visited: &BTreeSet<Reference>,
    current: &Value,
) -> Option<Value> {
    let now = monotonic(current)?;
    // Scoped to the network lifecycle record this class was measured on. An
    // artifact, VM or Wasm head keeps the bare gap rather than a claim no lane
    // has characterised.
    if current["category"] != "network" || current["request_id"].as_str()? == "0" {
        return None;
    }
    let mut found = None;
    for event in siblings {
        if reference(event).is_ok_and(|key| visited.contains(&key))
            || event["type"] == "gap"
            || event["type"] == crate::broker_refusal::TYPE
            || event["session_id"] != current["session_id"]
            || event["category"] != "network"
            || event["request_id"] != current["request_id"]
            || event["process_id"] == current["process_id"]
        {
            continue;
        }
        let Some(then) = monotonic(event) else {
            continue;
        };
        if then > now || now - then > ADJACENCY_WINDOW_NS {
            continue;
        }
        if found.replace(event).is_some() {
            return None;
        }
    }
    found.cloned()
}

/// The single settle record whose exact digested value occurs in `body`.
/// Candidates share the session and the renderer process of `request`, and
/// precede it in that process's sequence: causal order inside one stream, not
/// a time window. `settles` are that stream's `js_invocation_settle` records.
/// Every candidate's digest is searched in one pass per value length. The
/// inner `Err` names why no link is drawn when more than one matches; the
/// outer one is a cancelled request.
fn value_flow(
    settles: &[Value],
    visited: &BTreeSet<Reference>,
    request: &Value,
    body: &[u8],
    cancelled: &AtomicBool,
) -> Result<std::result::Result<Option<Value>, (&'static str, String)>> {
    let Some(limit) = request["sequence_number"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return Ok(Ok(None));
    };
    let mut candidates: Vec<&Value> = Vec::new();
    let mut digests = Vec::new();
    for event in settles {
        let Ok(key) = reference(event) else {
            continue;
        };
        if visited.contains(&key)
            || event["type"] != "js_invocation_settle"
            || event["session_id"] != request["session_id"]
            || event["process_id"] != request["process_id"]
            || key.2.parse::<u64>().is_ok_and(|n| n >= limit)
        {
            continue;
        }
        let Some(digest) = crate::js_invocation::settle(event).and_then(|s| s.digest) else {
            continue;
        };
        candidates.push(event);
        digests.push(digest);
    }
    let found = crate::js_invocation::find_values(body, &digests, cancelled)?;
    let matched: Vec<&Value> = candidates
        .into_iter()
        .zip(found)
        .filter_map(|(event, found)| found.then_some(event))
        .collect();
    Ok(match matched.len() {
        0 => Ok(None),
        1 => Ok(Some(matched[0].clone())),
        count => Err((
            "value_flow_ambiguous",
            format!(
                "{count} returned values with retained digests occur in this request body. None is chosen."
            ),
        )),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn trace(
    evidence: &mut impl Evidence,
    bodies: &RequestBodies,
    request_id: &str,
    session_id: Option<&str>,
    root_process: Option<u32>,
    root_sequence: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Value> {
    let request_events = evidence.request_events(request_id)?;
    let candidates: Vec<&Value> = request_events
        .iter()
        .filter(|e| {
            // Neither a gap marker nor a broker refusal is an observation of
            // the request, though a refusal keeps the refused record's ID.
            e["type"] != "gap"
                && e["type"] != crate::broker_refusal::TYPE
                && e["category"] == "network"
                && e["request_id"] == request_id
                && session_id.is_none_or(|session| e["session_id"] == session)
                && root_process.is_none_or(|pid| e["process_id"] == pid)
                && root_sequence.is_none_or(|sequence| e["sequence_number"] == sequence)
        })
        .collect();
    // Operation preference only selects a lifecycle event within one session.
    // A reused request ID must not silently prefer another session's start.
    let ambiguous_session = candidates
        .iter()
        .map(|event| event["session_id"].as_str().unwrap())
        .collect::<BTreeSet<_>>()
        .len()
        > 1;
    let preferred = if root_process.is_some() {
        candidates
    } else {
        let mut selected = Vec::new();
        for operation in ["request_started", "request_initiated", ""] {
            selected = candidates
                .iter()
                .copied()
                .filter(|e| operation.is_empty() || e["type"] == operation)
                .collect();
            if !selected.is_empty() {
                break;
            }
        }
        selected
    };
    let mut steps = Vec::new();
    let mut gaps = Vec::new();
    for lines in evidence.unreadable() {
        gaps.push(gap(
            "capture_gap",
            0,
            &format!(
                "{lines}. A record this trace is missing may be one of them; they do not identify a predecessor or prove value flow."
            ),
        ));
    }
    let mut observed = 0;
    let mut correlated = 0;
    let mut time_adjacent_links = 0;
    let status = if ambiguous_session || preferred.len() > 1 {
        gaps.push(gap(
            "ambiguous_request",
            0,
            "More than one retained request matches these selectors. Supply session_id and a concrete root process/sequence pair.",
        ));
        "ambiguous"
    } else if preferred.len() != 1 {
        "empty"
    } else {
        let mut current = preferred[0].clone();
        let mut visited = BTreeSet::from([reference(&current)?]);
        steps.push(step(&current, "trace_target", "observed")?);
        while steps.len() < 32 {
            let mut candidates = evidence.edges_from(&reference(&current)?)?;
            candidates.sort_by(|a, b| {
                RELATIONS
                    .iter()
                    .position(|r| a["relation"].as_str() == Some(*r))
                    .cmp(
                        &RELATIONS
                            .iter()
                            .position(|r| b["relation"].as_str() == Some(*r)),
                    )
                    .then_with(|| {
                        b["to_sequence_number"]
                            .as_str()
                            .unwrap()
                            .parse::<u64>()
                            .unwrap()
                            .cmp(
                                &a["to_sequence_number"]
                                    .as_str()
                                    .unwrap()
                                    .parse::<u64>()
                                    .unwrap(),
                            )
                    })
            });
            let Some(edge) = candidates.first() else {
                // Where identity ends at the renderer's own request record, an
                // exact returned value found in a retained body of this request
                // is a correlated link. It is never a time window.
                if current["category"] == "network" && current["type"] == "request_initiated" {
                    let body = steps.iter().rev().find_map(|row| {
                        let event = &row["event"];
                        bodies.get(&(
                            event["session_id"].as_str()?.to_owned(),
                            event["process_id"].as_u64()? as u32,
                            event["sequence_number"].as_str()?.to_owned(),
                        ))
                    });
                    match body {
                        Some(RetainedBody::Read(body)) => {
                            let (session, process, _) = reference(&current)?;
                            let settles = evidence.settles(&session, process)?;
                            match value_flow(&settles, &visited, &current, body, cancelled)? {
                                Ok(Some(settle)) => {
                                    visited.insert(reference(&settle)?);
                                    steps.push(step(
                                        &settle,
                                        "invocation_value_flow",
                                        "correlated",
                                    )?);
                                    correlated += 1;
                                    current = settle;
                                    continue;
                                }
                                Ok(None) => {}
                                Err((reason, detail)) => {
                                    gaps.push(gap(reason, steps.len() - 1, &detail));
                                    break;
                                }
                            }
                        }
                        Some(RetainedBody::Unread(reason)) => {
                            // A body exists but could not be read whole: the
                            // search did not run, and the trace says so.
                            gaps.push(gap(
                                "value_flow_unsearched",
                                steps.len() - 1,
                                &format!(
                                    "This request's retained body could not be read, so no returned value was searched in it and no value-flow link is reported: {reason}"
                                ),
                            ));
                            break;
                        }
                        None => {}
                    }
                }
                if !SOURCES.contains(&current["category"].as_str().unwrap_or("")) {
                    // Proximity never closes the gap. The identity chain really
                    // did end here, so the gap stays and the adjacency row is
                    // reported beside it rather than in place of it.
                    let siblings = match current["request_id"].as_str() {
                        Some(request) if request != "0" => evidence.request_events(request)?,
                        _ => Vec::new(),
                    };
                    let adjacent = adjacent_candidate(&siblings, &visited, &current)
                        .and_then(|event| step(&event, "temporal_adjacency", "time_adjacent").ok());
                    // With no store of relationships there is nothing to say
                    // about them, which is not that there was none.
                    let mut detail = match evidence.missing_edge_store() {
                        Some(name) => format!(
                            "The store of observed relationships ({name}) is not in this session, so none can be read. An earlier relationship may have been recorded."
                        ),
                        None => "No earlier observed relationship reaches this event.".to_owned(),
                    };
                    if adjacent.is_some() {
                        detail.push_str(" The next row is time-adjacent only: it shares this request identity in another process within a bounded timestamp window, which is not a predecessor and not value flow.");
                    }
                    gaps.push(gap("no_predecessor", steps.len() - 1, &detail));
                    // Adjacency is terminal. Walking on from a timestamp match
                    // would hang identity edges off a guess and count them as
                    // correlated links, so traversal always stops here.
                    if let Some(row) = adjacent {
                        steps.push(row);
                        time_adjacent_links += 1;
                    }
                }
                break;
            };
            let target = (
                edge["session_id"].as_str().unwrap().into(),
                edge["to_process_id"].as_u64().unwrap() as u32,
                edge["to_sequence_number"].as_str().unwrap().into(),
            );
            let Some(event) = evidence.event(&target)? else {
                gaps.push(gap(
                    "missing_event",
                    steps.len() - 1,
                    "The highest-priority predecessor is not in the stored evidence.",
                ));
                break;
            };
            if !visited.insert(target) {
                gaps.push(gap(
                    "cycle",
                    steps.len() - 1,
                    "The correlation index contains a cycle, so traversal stopped safely.",
                ));
                break;
            }
            steps.push(step(
                &event,
                edge["relation"].as_str().unwrap(),
                edge["confidence"].as_str().unwrap(),
            )?);
            if edge["confidence"] == "observed" {
                observed += 1;
            } else {
                correlated += 1;
            }
            current = event;
        }
        // A time-adjacent row is only ever pushed where traversal broke, so it
        // can fill the step budget without the limit being the reason the walk
        // stopped. Only the identity steps decide whether the limit was hit.
        if steps.len() - time_adjacent_links == 32 {
            gaps.push(gap(
                "step_limit",
                31,
                "The bounded trace step limit was reached.",
            ));
        }
        let streams = steps
            .iter()
            .filter_map(|s| {
                Some((
                    s["event"]["session_id"].as_str()?.to_owned(),
                    s["event"]["process_id"].as_u64()? as u32,
                ))
            })
            .collect::<BTreeSet<_>>();
        let mut marker_count = 0;
        for (session, process) in &streams {
            marker_count += evidence.drop_markers(session, *process)?;
        }
        if marker_count > 0 {
            gaps.push(gap(
                "capture_gap",
                0,
                &format!(
                    "The stored evidence contains {} in this trace's session/process streams. Counts may overlap; these markers do not identify a missing predecessor or prove value flow.",
                    plural(marker_count, "native queue-drop marker", "native queue-drop markers")
                ),
            ));
        }
        if gaps.is_empty() {
            "complete"
        } else {
            "partial"
        }
    };
    // Coverage stays an identity measure. A time-adjacent row is a step but not
    // a link, so it moves neither the denominator nor the reported percentage.
    let linked = steps.len().saturating_sub(1 + time_adjacent_links);
    let denominator = linked + gaps.len();
    let percent = if denominator == 0 {
        0
    } else {
        ((linked * 100) as f64 / denominator as f64).round_ties_even() as usize
    };
    let named = steps
        .iter()
        .filter_map(|s| s["artifact_id"].as_str())
        .filter(|id| *id != "0")
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    let mut selected = Vec::new();
    for id in named {
        if let Some(artifact) = evidence.artifact(&id)? {
            let mut public = evidence::public_artifact(&artifact);
            public.as_object_mut().unwrap().retain(|key, _| {
                [
                    "artifact_id",
                    "kind",
                    "url",
                    "sha256",
                    "byte_size",
                    "creator_event_id",
                    "parent_artifact_id",
                ]
                .contains(&key.as_str())
            });
            selected.push(public);
        }
    }
    // Manifest order is ascending artifact ID.
    selected.sort_by_key(|artifact| {
        artifact["artifact_id"]
            .as_str()
            .and_then(|id| id.parse::<u64>().ok())
            .unwrap_or(0)
    });
    Ok(
        json!({"contract_version":1,"document_kind":"origin-trace","request_id":request_id,"status":status,"steps":steps,"gaps":gaps,"coverage":{"linked_steps":linked,"observed_links":observed,"correlated_links":correlated,"time_adjacent_links":time_adjacent_links,"gap_count":gaps.len(),"percent":percent},"artifacts":selected}),
    )
}
