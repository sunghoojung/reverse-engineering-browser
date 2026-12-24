//! What the WebSocket reads answer with.
use super::{
    read::{Ending, Hole, Item, Message},
    records::{DIRECTIONS, Recorder},
    store::{Connection, Loss, Part, RECORD_MISSING},
};
use serde_json::{Value, json};

/// Segments a connection's document names of those that are not stored; the
/// count beside them is exact and the messages read names every one.
const LISTED: usize = 100;

fn state(connection: &Connection) -> &'static str {
    match &connection.closed {
        _ if connection.refused.is_some() => "refused",
        // The capture ended first, before or after the server answered.
        Some(closed) if closed.still_open() && closed.opened => "still_open",
        Some(closed) if closed.still_open() => "connecting",
        Some(closed) if closed.opened => "closed",
        Some(_) => "failed",
        None if connection.opened.is_some() => "open",
        None => "connecting",
    }
}

/// Whether the log keeps what the messages held.
pub(crate) fn contents(connection: &Connection) -> Option<&'static str> {
    connection
        .payloads
        .map(|kept| if kept { "kept" } else { "sizes_only" })
}

/// A connection as a row of Traffic shows it.
pub(crate) fn connection(connection: &Connection, loss: &Loss) -> Value {
    let closed = connection.closed.as_ref();
    let deflate = connection.opened.as_ref().map(|opened| opened.deflate);
    let direction = |d: usize| {
        let wire = match (closed, deflate) {
            (Some(closed), _) if closed.wire_complete => Some(closed.totals[d].wire_bytes),
            // Without compression the two sizes are the same.
            (_, Some(false)) if !connection.sent_past_the_end(d) => Some(connection.bytes[d]),
            _ => None,
        };
        json!({"messages": connection.messages[d], "bytes": connection.bytes[d],
            "wire_bytes": wire, "lost": loss.messages[d]})
    };
    json!({
        "state": state(connection),
        "closer": match closed {
            _ if connection.refused.is_some() => Some("page_policy"),
            Some(closed) => Some(closed.closer_name()),
            None => None,
        },
        "refusal": connection.refused,
        "clean": closed.map(|closed| closed.clean),
        "code": closed.and_then(|closed| closed.code),
        "net_error": closed.map(|closed| closed.net_error).filter(|error| *error != 0),
        "handshake_status": connection.opened.as_ref().map(|opened| opened.status)
            .or(closed.map(|closed| closed.status))
            .filter(|status| *status != 0),
        "sent": direction(0),
        "received": direction(1),
        "segments": connection.expected,
        "segments_not_stored": loss.segments,
        "contents": contents(connection),
    })
}

/// The document of one connection beside its row.
pub(crate) fn detail(
    connection: &Connection,
    parts: &[Part],
    endings: &[Ending],
    all_found: bool,
) -> Value {
    let closed = connection.closed.as_ref();
    let missing = parts.iter().filter(|part| part.lost.is_some());
    let (listed, count) = (missing.clone().take(LISTED), missing.count());
    json!({
        "handshake": connection.opened.as_ref().map(|opened| json!({
            "status": opened.status,
            "extensions": opened.extensions,
            "extensions_cut": opened.extensions_cut,
            "compressed": opened.deflate,
            "wire_sizes_observed": opened.wire_observed,
            "subprotocols_asked": opened.subprotocols_asked,
            "subprotocol_length": opened.subprotocol_length,
        })),
        "ending": {
            "entries": endings.iter().map(ending).collect::<Vec<_>>(),
            "complete": all_found,
            "reason_length": closed.map(|closed| closed.reason_length),
            "reason_stored": closed.map(|closed| closed.reason_stored),
        },
        "control_frames": closed.map(|closed| closed.control_frames),
        "log": {
            "segments": connection.expected,
            "first_time_ns": parts.iter().find_map(|part| part.first_ns).map(|time| time.to_string()),
            "missing_count": count,
            "missing": listed.map(|part| {
                let range = |d: usize| json!({"first": part.ranges[d].first, "count": part.ranges[d].started});
                json!({
                    "segment": part.index,
                    // A record that is missing names no size.
                    "bytes": (part.lost.as_deref() != Some(RECORD_MISSING))
                        .then(|| part.ranges[0].bytes.saturating_add(part.ranges[1].bytes)),
                    "sent": range(0), "received": range(1),
                    "reason": part.lost,
                })
            }).collect::<Vec<_>>(),
        },
    })
}

fn ending(ending: &Ending) -> Value {
    json!({
        "kind": ending.kind,
        "time_ns": ending.time_ns.to_string(),
        "code": ending.code,
        "net_error": ending.net_error,
        "clean": ending.clean,
        "reason": ending.reason,
    })
}

/// The start of what a message held, as the lists show it: text, or hex for
/// a binary one.
fn preview(message: &Message) -> Value {
    if message.stored == 0 && !message.kept {
        return Value::Null;
    }
    let whole = message.preview.len() as u64 >= message.stored;
    if message.opcode != 1 {
        return json!({"encoding": "hex", "text": hex::encode(&message.preview), "whole": whole});
    }
    let mut end = message.preview.len();
    if !whole
        && let Err(error) = std::str::from_utf8(&message.preview)
        && error.error_len().is_none()
    {
        // The character the preview ends in goes on after it.
        end = error.valid_up_to();
    }
    json!({"encoding": "utf-8", "text": String::from_utf8_lossy(&message.preview[..end]), "whole": whole})
}

pub(crate) fn message(message: &Message) -> Value {
    // A session without content has the size and nothing of what it was.
    let not_kept = (!message.kept && message.length > 0).then_some("not_kept");
    let missing = message.lost.as_deref().or(not_kept);
    json!({
        "position": message.position,
        "direction": DIRECTIONS[message.direction],
        "number": message.number,
        "opcode": if message.opcode == 1 { "text" } else { "binary" },
        "time_ns": message.time_ns.to_string(),
        "end_time_ns": message.end_ns.to_string(),
        "length": message.length,
        "stored_length": message.stored,
        "wire_length": message.wire,
        "complete": message.finished && missing.is_none(),
        "missing": missing,
    })
}

pub(crate) fn item(item: &Item) -> Value {
    match item {
        Item::Message(held) => {
            let mut document = message(held);
            document["preview"] = preview(held);
            document
        }
        Item::Lost {
            position,
            ranges,
            reason,
        } => {
            let range = |(first, count): (u64, u64)| json!({"first": first, "count": count});
            json!({
                "position": position,
                "not_stored": {"sent": range(ranges[0]), "received": range(ranges[1])},
                "missing": reason,
            })
        }
    }
}

pub(crate) fn holes(holes: &[Hole]) -> Vec<Value> {
    holes
        .iter()
        .map(|hole| json!({"offset": hole.offset, "length": hole.length, "reason": hole.reason}))
        .collect()
}

/// What a session's answers say of its connections, so that none reads "no
/// WebSocket" where nothing looked.
pub(crate) fn recorder(recorder: Option<Recorder>) -> Value {
    json!({
        "recorded": recorder.is_some(),
        "contents": recorder.map(|recorder| match recorder {
            recorder if !recorder.logs => "totals_only",
            recorder if recorder.payloads => "kept",
            _ => "sizes_only",
        }),
        "others_counted": recorder.is_some_and(|recorder| recorder.others),
    })
}
