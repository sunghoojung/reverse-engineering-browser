//! The WebSocket connections of the session and the WebTransport and WebRTC
//! ones the browser counted. A session whose browser recorded none of them has
//! no numbers here, since "0" would say that something looked.
use super::{Stored, check};
use crate::{count_text::plural, websocket::store::Loss};
use serde_json::{Value, json};

/// The section and its checks. `settled` is false while the index is behind
/// the store, when a record that says what was looked for may still come.
pub(super) fn document(stored: &Stored, loss: Option<Loss>, settled: bool) -> (Value, Vec<Value>) {
    let facts = &stored.sockets;
    let loss = loss.unwrap_or(facts.loss);
    let excluded = |class: u8| stored.exclusions.get(&class).copied().unwrap_or(0);
    let (transport, rtc) = (excluded(73), excluded(74));
    let recorded = facts.recorder.is_some();
    let counted = facts.recorder.is_some_and(|recorder| recorder.others);
    let shown = |known: bool, count: u64| (known || count > 0).then(|| count.to_string());
    let mut section = crate::websocket::document::recorder(facts.recorder);
    for (name, known, count) in [
        ("websockets", recorded, facts.connections),
        ("refused_by_page", recorded, facts.refused_in_page),
        ("open", recorded, facts.open),
        ("messages_sent", recorded, facts.messages[0]),
        ("messages_received", recorded, facts.messages[1]),
        ("messages_lost", recorded, loss.total()),
        ("segments", recorded, facts.segments),
        ("segments_not_stored", recorded, loss.segments),
        ("web_transport", counted, transport),
        ("web_rtc", counted, rtc),
    ] {
        section[name] = json!(shown(known, count));
    }
    let mut checks = Vec::new();
    if !recorded && settled && stored.total > 0 {
        checks.push(check(
            "connections_not_recorded",
            "info",
            "This browser did not record or count WebSocket, WebTransport and WebRTC connections, so nothing here says whether there were any.",
        ));
    } else if recorded && !counted {
        checks.push(check(
            "connections_not_recorded",
            "info",
            "This browser did not count WebTransport and WebRTC connections, so nothing here says whether there were any.",
        ));
    }
    if loss.total() > 0 {
        let mut item = check(
            "websocket_messages_lost",
            "warning",
            format!(
                "{} not stored whole ({} sent, {} received). get_websocket_messages names each place where messages are missing.",
                plural(
                    loss.total(),
                    "WebSocket message is",
                    "WebSocket messages are"
                ),
                loss.messages[0],
                loss.messages[1]
            ),
        );
        item["count"] = json!(loss.total().to_string());
        checks.push(item);
    }
    let others = transport.saturating_add(rtc);
    if others > 0 {
        let mut item = check(
            "connections_counted_only",
            "info",
            format!(
                "{} and {} were counted, not recorded: neither their messages nor their addresses are here. This is a named exclusion, not a gap.",
                plural(transport, "WebTransport session", "WebTransport sessions"),
                plural(rtc, "WebRTC connection", "WebRTC connections")
            ),
        );
        item["count"] = json!(others.to_string());
        checks.push(item);
    }
    (section, checks)
}
