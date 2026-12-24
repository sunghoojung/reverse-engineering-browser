//! Folding one event into its request row: a new row, its members, its
//! child records and its lifecycle.
use super::{
    BodyChild, Child, Member, Root, Row, UNIDENTIFIED, Watch, WorkerAnswer, lost_headers, number,
    payload_text,
    records::{
        blocked_reason, canonical, context_token, decode_response_body, decode_target,
        extension_link, length, memory_cache, memory_cache_resource, memory_cache_target,
        mime_class, network_target, resource, response_metadata, scoped_target, shields_outcome,
        tab_link, worker_end,
    },
    redirects, text,
};
use crate::{
    event_window::unsigned,
    websocket::{records::LOADER_KIND, store::of_connection},
};
use serde_json::Value;

/// Loader kind of a CORS preflight, which the network service sends itself
/// (protocol/native-network-v3.md "CORS preflights").
pub(super) const CORS_PREFLIGHT_KIND: u8 = 11;

/// `blink::mojom::ResourceType::kScript`.
const SCRIPT_TYPE: i64 = 3;

impl Row {
    pub(super) fn new(id: String, kind: &str, start: u64, end: u64) -> Self {
        Self {
            id,
            path: UNIDENTIFIED.into(),
            method: "EVENT".into(),
            code: 0,
            rank: 0,
            status_rank: 0,
            target_rank: 0,
            target_event: None,
            children: Vec::new(),
            resource: "other".into(),
            tab: 0,
            operation: kind.into(),
            first_ns: u64::MAX,
            last_ns: 0,
            failed: false,
            interrupted: false,
            roots: [None, None, None],
            members: Vec::new(),
            first_offset: start,
            end_offset: end,
            records: 0,
            transfer: None,
            decoded: None,
            cache: false,
            worker_served: false,
            shields: None,
            blocked: None,
            memory_cache: false,
            static_data: false,
            memory_cache_source: None,
            response: None,
            bodies: Vec::new(),
            redirected: false,
            redirects: None,
            scheme_only: false,
            worker_answer: None,
            worker_response: false,
            browser: false,
            end_lost: false,
            mime: None,
            protocol: None,
            response_ns: None,
            error: 0,
            loader: false,
            renderer: false,
            worker_started: false,
            main_frame: false,
            script: false,
            scheme_class: 0,
            stack_state: 0,
            navigation_script: false,
            stack_frame: None,
            stack_thread: 0,
            stack_starter: 0,
            tab_set: None,
            tab_link: (0, 0),
            extension: None,
            watch: None,
            renderer_start: None,
            browser_start: None,
            preflight_of: None,
            later_starts: Vec::new(),
            lifecycle: 0,
            headers: None,
        }
    }
}

fn member(row: &mut Row, event: &Value, start: u64, end: u64) {
    row.first_offset = row.first_offset.min(start);
    row.end_offset = row.end_offset.max(end);
    row.records += 1;
    // A link is no request of its own; tab_link, tab_ids and extension_id carry it.
    if event["type"] == "request_tab_link" || event["type"] == "request_extension_link" {
        return;
    }
    let (session, process, request) = (
        text(&event["session_id"]),
        number(&event["process_id"]) as u32,
        text(&event["request_id"]),
    );
    match row
        .members
        .iter_mut()
        .find(|m| m.session == session && m.process == process && m.request == request)
    {
        Some(member) => member.records += 1,
        None => row.members.push(Member {
            session,
            process,
            request,
            records: 1,
        }),
    }
}

/// A record that belongs to a row without changing its lifecycle.
pub(super) fn fold_child(row: &mut Row, event: &Value, kind: &str, start: u64, end: u64) {
    member(row, event, start, end);
    lost_headers::fold_part(row, event, kind);
    if of_connection(event) {
        row.resource = "socket".into();
    }
    if kind == "request_initiator_stack" {
        let bytes = hex::decode(event["payload"].as_str().unwrap_or("")).unwrap_or_default();
        row.stack_state = bytes.get(4).copied().unwrap_or(0);
        // Version 3 names the isolate its script IDs belong to, version 4 what
        // asked for a request that no script started.
        let scoped = bytes.len() == 128 && bytes[0] >= 3;
        row.stack_thread = if scoped { bytes[80] } else { 0 };
        row.stack_starter = if scoped && bytes[0] >= 4 {
            bytes[96]
        } else {
            0
        };
        row.stack_frame = (bytes.len() == 128 && matches!(row.stack_state, 1 | 4 | 5)).then(|| {
            (
                text(&event["session_id"]),
                number(&event["process_id"]) as u32,
                if scoped {
                    u64::from_le_bytes(bytes[88..96].try_into().unwrap())
                } else {
                    0
                },
                bytes[64..80].try_into().unwrap(),
            )
        });
    }
    row.navigation_script |= kind == "navigation_initiator_link";
    if kind == "request_tab_link"
        && let Some((set, link)) = tab_link(event)
    {
        (row.tab_set, row.tab_link) = (Some(set), link);
    }
    if kind == "request_extension_link"
        && let Some(id) = extension_link(event)
    {
        row.extension = Some(id);
    }
    if kind == "request_watch_match" && row.watch.is_none() {
        let detail =
            crate::debugger_observation::decode(event).map(|decoded| decoded["detail"].clone());
        row.watch = Some(Watch {
            session: text(&event["session_id"]),
            process: number(&event["process_id"]) as u32,
            sequence: text(&event["sequence_number"]),
            frame: text(&event["frame_id"]),
            rule: detail.as_ref().and_then(|d| d["rule"].as_u64()),
            method_matched: detail.and_then(|d| d["method_matched"].as_bool()),
        });
    }
    let parent = (
        text(&event["session_id"]),
        number(&event["process_id"]) as u32,
        text(&event["parent_event_id"]),
    );
    if kind == "response_body"
        && let (Some(parent_sequence), Some(sequence)) = (
            canonical(&event["parent_event_id"], true),
            canonical(&event["sequence_number"], true),
        )
    {
        let time = unsigned(&event["monotonic_time_ns"]).unwrap_or(0);
        let record = decode_response_body(event);
        let snapshot = record
            .as_ref()
            .filter(|record| record.state == 3 && record.captured != 0)
            .map(|record| (sequence, time, record.clone()));
        let mut child = BodyChild {
            parent: (parent.0.clone(), parent.1, parent_sequence),
            sequence,
            time,
            record,
            snapshot,
        };
        // A later end supersedes partial snapshots of the same response; the
        // newest retained snapshot is kept beside it.
        match row
            .bodies
            .iter_mut()
            .find(|body| body.parent == child.parent)
        {
            Some(held) => {
                let newer_snapshot = match (&held.snapshot, &child.snapshot) {
                    (Some(old), Some(new)) => new.0 > old.0,
                    (None, Some(_)) => true,
                    _ => false,
                };
                // A repeated or older record replaces nothing, so it must not
                // take the held snapshot either.
                if held.sequence < sequence {
                    if !newer_snapshot {
                        child.snapshot = held.snapshot.take();
                    }
                    *held = child;
                } else if newer_snapshot {
                    held.snapshot = child.snapshot;
                }
            }
            None => row.bodies.push(child),
        }
    }
    if kind == "request_target" && !row.children.iter().any(|child| child.parent == parent) {
        row.children.push(Child {
            parent,
            target: decode_target(event),
        });
    }
}

/// Whether the record that starts or ends a row is of a WebSocket: the browser's
/// start names its loader kind, one the page's own security refused has only the
/// renderer's, whose scheme says it, and one whose start was lost has those only
/// a connection has.
fn websocket(row: &Row, event: &Value, kind: &str) -> bool {
    match kind {
        "request_started" => event["loader_kind"].as_i64() == Some(LOADER_KIND),
        "request_initiated" | "request_failed" => {
            row.browser_start.is_none()
                && number(&event["initiator_process_id"]) == 0
                && matches!(number(&event["scheme_class"]), 3 | 4)
        }
        _ => of_connection(event),
    }
}

/// A lifecycle record of `incoming` rank, or the record of a connection that
/// makes a row without one, of rank 0.
pub(super) fn fold_lifecycle(
    row: &mut Row,
    event: &Value,
    kind: &str,
    incoming: u8,
    start: u64,
    end: u64,
) {
    let payload =
        payload_text(&hex::decode(event["payload"].as_str().unwrap_or("")).unwrap_or_default());
    let (payload, not_followed) = redirects::ending(kind, &payload);
    let reuse = memory_cache(event);
    let (target, scheme_only) = match &reuse {
        Some(reuse) => memory_cache_target(event, &reuse.host),
        None => scoped_target(network_target(payload, kind), payload, event),
    };
    let version = event["protocol_version"].as_u64().unwrap_or(0);
    let time = unsigned(&event["monotonic_time_ns"]).unwrap_or(0);
    row.first_ns = row.first_ns.min(time);
    row.last_ns = row.last_ns.max(time);
    let interruption = version >= 3
        && kind == "request_failed"
        && number(&event["error_code"]) == -3
        && ["proxy_destroyed", "redirect_handoff"].contains(&payload);
    row.failed |= !interruption && (kind == "request_failed" || number(&event["error_code"]) != 0);
    row.interrupted |= interruption;
    let code = number(&event["status_code"]);
    if code > 0 && incoming >= row.status_rank {
        row.code = code;
        row.status_rank = incoming;
    }
    row.browser |= context_token(event).is_some();
    lost_headers::fold_lifecycle(row, event);
    if worker_end(event) {
        row.worker_answer = Some(WorkerAnswer {
            failed: kind == "request_failed",
            code,
            error: number(&event["error_code"]),
            redirected: not_followed,
        });
    }
    redirects::advance(row, kind);
    if let Some((method, value)) = target.filter(|_| incoming >= row.target_rank) {
        row.target_rank = incoming;
        row.path = value;
        row.scheme_only = scheme_only;
        if let Some(method) = method {
            row.method = method;
        }
        row.target_event = Some((
            text(&event["session_id"]),
            number(&event["process_id"]) as u32,
            text(&event["sequence_number"]),
        ));
    }
    // A loader that hands its redirect over has not followed it. The worker's
    // end is not of the browser's own chain.
    if (not_followed && !worker_end(event)) || (interruption && payload == "redirect_handoff") {
        redirects::stop(row);
    }
    let flags = number(&event["flags"]);
    if let Some(class) = event["scheme_class"]
        .as_u64()
        .filter(|class| (1..=255).contains(class))
    {
        row.scheme_class = class as u8;
    }
    // A memory-cache reuse is the renderer's own row; no loader made it.
    let renderer_row = kind == "request_initiated" || kind == "memory_cache_reuse";
    row.loader |= !renderer_row;
    row.renderer |= renderer_row || number(&event["initiator_process_id"]) > 0;
    let loader_kind = u8::try_from(number(&event["loader_kind"])).unwrap_or(0);
    // A memory-cache reuse names its owner as request_initiated does.
    if renderer_row && row.renderer_start.is_none() {
        let frame = text(&event["frame_id"]);
        row.renderer_start = Some((loader_kind, !frame.is_empty() && frame != "0"));
    }
    if kind == "request_started" {
        row.worker_started |= flags & 4 != 0;
        row.script = number(&event["resource_type"]) == SCRIPT_TYPE;
        // Kind 2 is a download, which carries the main frame's type.
        row.main_frame |=
            number(&event["resource_type"]) == 0 && !matches!(loader_kind, 2 | CORS_PREFLIGHT_KIND);
        if loader_kind == CORS_PREFLIGHT_KIND {
            row.preflight_of = Some((
                text(&event["session_id"]),
                number(&event["process_id"]) as u32,
                text(&event["parent_event_id"]),
            ));
        }
        row.browser_start = Some(if loader_kind == 0 {
            row.browser_start.unwrap_or(0)
        } else {
            loader_kind
        });
    }
    let response = (kind == "response_started").then(|| response_metadata(payload));
    if let Some(shields) = shields_outcome(kind, version, payload, event) {
        row.shields = Some(shields.into());
    }
    if let Some(reason) = blocked_reason(kind, version, payload) {
        row.blocked = Some(reason.into());
    }
    row.redirected |= kind == "request_redirected";
    // What a service worker answered with is what the page received, whatever
    // a network attempt that raced it also got.
    let by_worker = kind == "response_started" && flags & 4 != 0 && context_token(event).is_none();
    let shown = response.is_some() && (by_worker || !row.worker_response);
    if shown
        && let Some(sequence) = canonical(&event["sequence_number"], true)
        && (by_worker && !row.worker_response
            || row
                .response
                .as_ref()
                .is_none_or(|(_, _, newest)| *newest < sequence))
    {
        row.response = Some((
            text(&event["session_id"]),
            number(&event["process_id"]) as u32,
            sequence,
        ));
    }
    row.worker_response |= by_worker;
    // A renderer completion carries the response's cache and service-worker
    // flags, and a service worker's end without a response its own.
    if response.is_some() || matches!(kind, "request_completed" | "request_failed") {
        row.cache |= flags & 2 != 0;
        row.worker_served |= flags & 4 != 0;
    }
    if let Some(reuse) = &reuse {
        row.memory_cache = true;
        row.static_data = reuse.static_data;
        row.resource = memory_cache_resource(reuse.blink_type).into();
        if reuse.source.is_some() {
            row.memory_cache_source.clone_from(&reuse.source);
        }
    }
    if let Some((mime, protocol)) = &response {
        if shown {
            row.mime = mime.clone();
            row.protocol = protocol.clone();
        }
        row.response_ns.get_or_insert(time);
    }
    if incoming == 5 {
        row.transfer = length(&event["encoded_data_length"]);
        row.decoded = length(&event["decoded_body_length"]);
    }
    if number(&event["error_code"]) != 0 {
        row.error = number(&event["error_code"]);
    }
    let lower = payload.to_ascii_lowercase();
    if row.resource == "socket" || websocket(row, event, kind) {
        row.resource = "socket".into();
    } else if lower
        .strip_prefix("application/wasm")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(';'))
    {
        row.resource = "wasm".into();
    } else if kind == "request_started" {
        row.resource = resource(number(&event["resource_type"])).into();
    } else if let Some((Some(mime), _)) = &response
        && row.resource == "other"
    {
        row.resource = mime_class(mime).into();
    }
    if incoming >= row.rank {
        row.operation = kind.into();
    }
    row.rank = row.rank.max(incoming);
    if version == 3 && number(&event["tab_id"]) > 0 {
        row.tab = number(&event["tab_id"]) as u64;
    }
    let request = text(&event["request_id"]);
    if request != "0" {
        let root = Root {
            session: text(&event["session_id"]),
            process: number(&event["process_id"]) as u32,
            sequence: text(&event["sequence_number"]),
            request,
        };
        let slot = match kind {
            "request_started" => Some(0),
            "request_initiated" => Some(1),
            _ => None,
        };
        if let Some(slot) = slot {
            let first = row.roots[slot].get_or_insert_with(|| root.clone());
            if slot == 0 && *first != root {
                row.later_starts.push(root.clone());
            }
        }
        row.roots[2].get_or_insert(root);
    }
    member(row, event, start, end);
}
