//! Native JavaScript dispatch observations: one record per admitted dispatch
//! at an armed `switch`, `t[k](...)` or if ladder, or per keyed read `t[k]`
//! that picks the handler an aliased or self call runs. A record names its site by the
//! script text V8 compiled, never by artifact ID or URL, so it joins the
//! workspace artifact only when that artifact decodes to the same text.
use crate::{
    lone_surrogates,
    vm::dispatch_shape::{Role, Roles},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Sites one site file can arm, as in `protocol/native-js-dispatch-v1.md`:
/// every one-byte record slot.
pub(crate) const SITE_LIMIT: usize = 256;
/// What payload version 1, from earlier builds, armed and recorded.
const V1_SITE_LIMIT: u8 = 8;
const V1_SITE_SAMPLES: u32 = 64;
const V1_SAMPLES: u32 = 256;

/// The text V8 compiles for an artifact: UTF-8, each lone surrogate its own
/// three-byte form, without one leading U+FEFF (Blink's decoder strips it).
/// Offsets into it are UTF-16 code units; artifact offsets add back the mark.
pub(crate) struct SourceKey {
    pub bom: usize,
    pub length: u32,
    pub sha256: [u8; 32],
}

pub(crate) fn source_key(bytes: &[u8]) -> Option<SourceKey> {
    // A lone surrogate is its own unit here, not the U+FFFD readers show.
    let mut units = lone_surrogates::utf16_units(bytes)?;
    let bom = 3 * usize::from(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    if bom > 0 {
        units.next();
    }
    let mut hasher = Sha256::new();
    let mut length = 0u64;
    let mut buffer = [0u8; 1024];
    let mut used = 0;
    for unit in units {
        buffer[used..used + 2].copy_from_slice(&unit.to_le_bytes());
        used += 2;
        length += 1;
        if used == buffer.len() {
            hasher.update(&buffer[..used]);
            used = 0;
        }
    }
    hasher.update(&buffer[..used]);
    Some(SourceKey {
        bom,
        length: u32::try_from(length).ok()?,
        sha256: hasher.finalize().into(),
    })
}

/// Artifact byte offsets of UTF-16 positions in the compiled text. A
/// position inside a surrogate pair, or past the end, has no byte offset.
fn utf8_offsets(text: &str, bom: usize, positions: &[u32]) -> Vec<Option<usize>> {
    let mut order = (0..positions.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| positions[index]);
    let mut output = vec![None; positions.len()];
    let mut next = order.into_iter().peekable();
    let mut unit = 0u64;
    for (byte, character) in text[bom..].char_indices() {
        while let Some(&index) = next.peek() {
            let position = u64::from(positions[index]);
            if position > unit {
                break;
            }
            if position == unit {
                output[index] = Some(bom + byte);
            }
            next.next();
        }
        unit += character.len_utf16() as u64;
    }
    for index in next {
        if u64::from(positions[index]) == unit {
            output[index] = Some(text.len());
        }
    }
    output
}

/// UTF-16 positions in the compiled text of artifact byte offsets at
/// character boundaries after the byte-order mark.
fn utf16_offsets(text: &str, bom: usize, offsets: &[usize]) -> Vec<Option<u32>> {
    let mut order = (0..offsets.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| offsets[index]);
    let mut output = vec![None; offsets.len()];
    let mut next = order.into_iter().peekable();
    let mut unit = 0u64;
    for (byte, character) in text[bom..].char_indices() {
        while let Some(&index) = next.peek() {
            let offset = offsets[index];
            if offset > bom + byte {
                break;
            }
            if offset == bom + byte {
                output[index] = u32::try_from(unit).ok();
            }
            next.next();
        }
        unit += character.len_utf16() as u64;
    }
    output
}

pub(crate) const SELECTOR_KINDS: [&str; 9] = [
    "integer",
    "number",
    "string",
    "symbol",
    "undefined",
    "null",
    "boolean",
    "bigint",
    "object",
];

/// Where a dispatch ran, by the payload's realm byte. Versions 1 to 3 were
/// written for documents only.
const REALMS: [&str; 6] = [
    "document",
    "dedicated-worker",
    "shared-worker",
    "service-worker",
    "worklet",
    "audio-worklet",
];

/// One decoded payload, before its offsets are mapped to artifact bytes.
struct Payload {
    shape: &'static str,
    kind: &'static str,
    slot: u8,
    flags: u8,
    script: u32,
    anchor: u32,
    length: u32,
    selector: u32,
    handler: Option<(u32, u32, u32)>,
    activation: u32,
    parent: u32,
    /// The record's ordinal among its site's records in the configuration, of
    /// its own thread since version 4. Version 1: its per-site sample index.
    site_sample: u32,
    /// The version 1 per-configuration sample index; later versions have none.
    sample: Option<u32>,
    sha256: [u8; 32],
    realm: &'static str,
    /// The context that created this one, if it has one.
    owner: Option<u64>,
}

const NEW_ACTIVATION: u8 = 1;
const PARENT_UNKNOWN: u8 = 2;
const PARENT_TRUNCATED: u8 = 4;
const HANDLER_SPAN: u8 = 8;

/// The payload table of `protocol/native-js-dispatch-v1.md`, rule by rule.
/// Version 3 added the read and if ladder shapes; earlier versions keep the
/// two shapes their builds could observe. Version 4 added the realm and owner.
fn payload(bytes: &[u8]) -> Option<Payload> {
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("fixed"));
    if bytes.len() != 128
        || !matches!(u16_at(0), 1..=4)
        || u16_at(2) != 128
        || bytes[89..].iter().any(|byte| *byte != 0)
    {
        return None;
    }
    let shape = match bytes[4] {
        1 => "switch",
        2 => "indexed-call",
        3 if u16_at(0) >= 3 => "indexed-read",
        4 if u16_at(0) >= 3 => "compare-chain",
        _ => return None,
    };
    let owner = u64::from_le_bytes(bytes[80..88].try_into().expect("fixed"));
    let realm = if u16_at(0) >= 4 {
        *REALMS.get(usize::from(bytes[88]).checked_sub(1)?)?
    } else if bytes[88] == 0 {
        "document"
    } else {
        return None;
    };
    // Only a worklet may go either way.
    if match realm {
        "dedicated-worker" => owner == 0,
        "worklet" | "audio-worklet" => false,
        _ => owner != 0,
    } {
        return None;
    }
    let kind = *SELECTOR_KINDS.get(usize::from(bytes[5]).checked_sub(1)?)?;
    let (slot, flags) = (bytes[6], bytes[7]);
    let (script, anchor, length, selector) = (u32_at(8), u32_at(12), u32_at(16), u32_at(20));
    let (handler_script, start, end) = (u32_at(24), u32_at(28), u32_at(32));
    let (activation, parent) = (u32_at(36), u32_at(40));
    let version_1 = u16_at(0) == 1;
    let (site_sample, sample) = if version_1 {
        (u32::from(u16_at(44)), Some(u32::from(u16_at(46))))
    } else {
        (u32_at(44), None)
    };
    let handler = if flags & HANDLER_SPAN != 0 {
        if !matches!(shape, "indexed-call" | "indexed-read") || handler_script == 0 || start >= end
        {
            return None;
        }
        Some((handler_script, start, end))
    } else if handler_script != 0 || start != 0 || end != 0 {
        return None;
    } else {
        None
    };
    if (version_1
        && (slot >= V1_SITE_LIMIT
            || site_sample >= V1_SITE_SAMPLES
            || sample.is_some_and(|sample| sample >= V1_SAMPLES)))
        || flags & !0x0f != 0
        || script == 0
        || length == 0
        || anchor >= length
        || activation == 0
        || (kind == "boolean" && selector > 1)
        || (!matches!(kind, "integer" | "boolean") && selector != 0)
        || (parent != 0
            && (parent >= activation || flags & (PARENT_UNKNOWN | PARENT_TRUNCATED) != 0))
    {
        return None;
    }
    Some(Payload {
        shape,
        kind,
        slot,
        flags,
        script,
        anchor,
        length,
        selector,
        handler,
        activation,
        parent,
        site_sample,
        sample,
        sha256: bytes[48..80].try_into().expect("fixed"),
        realm,
        owner: (owner != 0).then_some(owner),
    })
}

/// The envelope rules: a renderer record with full identity and no
/// artifact, navigation, request or parent event.
fn envelope(event: &Value) -> bool {
    let canonical = |key: &str| crate::evidence::canonical(&event[key], 64, true);
    let zero = |key: &str| event.get(key).is_none_or(|value| value == "0");
    event["category"] == "vm"
        && event["type"] == "js_dispatch_observation"
        && event["protocol_version"] == 3
        && event["payload_size"] == 128
        && event["payload_encoding"] == "hex"
        && event["payload_truncated"] == false
        && event["flags"] == 0
        && [
            "session_id",
            "sequence_number",
            "monotonic_time_ns",
            "frame_id",
        ]
        .iter()
        .all(|key| canonical(key))
        && ["process_id", "thread_id"].iter().all(|key| {
            event[*key]
                .as_u64()
                .is_some_and(|value| value != 0 && value <= u64::from(u32::MAX))
        })
        && [
            "artifact_id",
            "navigation_id",
            "parent_event_id",
            "request_id",
        ]
        .iter()
        .all(|key| zero(key))
}

fn decode(event: &Value) -> Option<Payload> {
    if !envelope(event) {
        return None;
    }
    payload(&hex::decode(event["payload"].as_str().filter(|text| text.len() == 256)?).ok()?)
}

/// The script text and anchor a valid record names.
pub(crate) fn observed(event: &Value) -> Option<([u8; 32], u32)> {
    decode(event).map(|payload| (payload.sha256, payload.anchor))
}

/// The site slot of a `compiled_before_arming` gap.
pub(crate) fn compiled_before_arming(event: &Value) -> Option<usize> {
    gap(event)?
        .reason
        .strip_prefix("native_js_dispatch_site_")?
        .strip_suffix("_compiled_before_arming")?
        .parse()
        .ok()
}

/// The probe key of a valid record, for counting records whose script text
/// no analyzed artifact has. Scoped like the workspace join: a document's
/// record to its frame, a worker's to its session, with an empty frame.
pub(crate) fn event_key(event: &Value) -> Option<(String, String, [u8; 32], u32)> {
    let payload = decode(event)?;
    Some((
        event["session_id"].as_str()?.to_owned(),
        if payload.realm == "document" {
            event["frame_id"].as_str()?.to_owned()
        } else {
            String::new()
        },
        payload.sha256,
        payload.length,
    ))
}

#[derive(Default)]
pub(super) struct Observations {
    pub rows: Vec<Value>,
    pub count: u64,
    /// Malformed records, and records of this text whose positions do not
    /// fall on its UTF-16 boundaries.
    pub invalid: u64,
    /// Every context the accepted records ran in, first seen first.
    pub contexts: Vec<Context>,
}

/// One document's, worker's or worklet's accepted records of this text.
pub(super) struct Context {
    pub realm: &'static str,
    pub id: String,
    pub owner: Option<u64>,
    pub accepted: u64,
    pub retained: usize,
}

impl Observations {
    pub(super) fn contexts_json(&self) -> Value {
        self.contexts
            .iter()
            .map(|context| {
                json!({"realm": context.realm, "context_id": context.id,
                    "owner_context_id": context.owner.map(|owner| owner.to_string()),
                    "accepted_count": context.accepted, "retained_count": context.retained})
            })
            .collect()
    }

    /// The omission for accepted records that have no row, naming contexts
    /// while they fit.
    pub(super) fn limit_omission(&self) -> Option<Value> {
        if self.count == self.rows.len() as u64 {
            return None;
        }
        let mut detail = format!(
            "Kept {} of {} native JavaScript dispatch records, shared evenly between contexts",
            self.rows.len(),
            self.count
        );
        // The shorted contexts come first: they are what is missing.
        let mut shown = self.contexts.iter().collect::<Vec<_>>();
        shown.sort_by_key(|context| context.accepted == context.retained as u64);
        for (index, context) in shown.iter().enumerate() {
            let next = format!(
                "{} {} {}: {} of {}",
                if index == 0 { ":" } else { "," },
                context.realm,
                context.id,
                context.retained,
                context.accepted
            );
            // 240 is the omission's length limit; the rest is the tail below.
            if detail.len() + next.len() > 200 {
                detail.push_str(&format!(" and {} more", shown.len() - index));
                break;
            }
            detail.push_str(&next);
        }
        Some(json!({"reason":"native-js-observation-limit","detail":detail}))
    }
}

/// How many rows each context keeps: every context gets an equal share of
/// `limit`, and what a small one leaves goes to the larger ones, so a busy
/// document cannot take a worker's rows and no kept row is given up.
fn shares(accepted: &[u64], limit: usize) -> Vec<usize> {
    let mut order = (0..accepted.len()).collect::<Vec<_>>();
    order.sort_by_key(|&index| accepted[index]);
    let mut shares = vec![0; accepted.len()];
    let mut left = limit;
    for (done, index) in order.into_iter().enumerate() {
        let share = left / (accepted.len() - done);
        shares[index] = usize::try_from(accepted[index]).map_or(share, |count| count.min(share));
        left -= shares[index];
    }
    shares
}

/// Records of this artifact's text in its session: a document's only in the
/// artifact's frame, a worker's or worklet's wherever the text was captured.
/// The artifact of a worker's text can carry the page's frame, the worker's
/// context or no frame, so its frame cannot be asked for. Records of other text belong to
/// other artifacts and are not counted here.
pub(super) fn collect(artifact: &Value, bytes: &[u8], events: &[Value]) -> Observations {
    let mut output = Observations::default();
    if artifact["kind"] != "javascript"
        || !events
            .iter()
            .any(|event| event["type"] == "js_dispatch_observation")
    {
        return output;
    }
    let Some(key) = source_key(bytes) else {
        return output;
    };
    let text = lone_surrogates::text(bytes).expect("source_key checked").0;
    let mut decoded = Vec::new();
    for event in events
        .iter()
        .filter(|event| event["type"] == "js_dispatch_observation")
    {
        if event["session_id"] != artifact["session_id"] {
            continue;
        }
        let same_frame = event["frame_id"] == artifact["frame_id"];
        let Some(payload) = decode(event) else {
            // A malformed record is counted where its key names this text. As
            // for a valid one, a worker's or worklet's need not have this
            // frame: version 4 says which realm wrote it.
            let bytes = hex::decode(event["payload"].as_str().unwrap_or("")).unwrap_or_default();
            let worker = bytes.get(..2) == Some(&[4, 0]) && bytes.get(88).is_some_and(|&b| b != 1);
            output.invalid +=
                u64::from((same_frame || worker) && bytes.get(48..80) == Some(&key.sha256[..]));
            continue;
        };
        if payload.sha256 != key.sha256
            || payload.length != key.length
            || (payload.realm == "document" && !same_frame)
        {
            continue;
        }
        decoded.push((event, payload));
    }
    let mut positions = Vec::with_capacity(decoded.len() * 3);
    for (_, payload) in &decoded {
        positions.push(payload.anchor);
        let (start, end) = payload
            .handler
            .filter(|handler| handler.0 == payload.script)
            .map_or((0, 0), |handler| (handler.1, handler.2));
        positions.extend([start, end]);
    }
    let offsets = utf8_offsets(&text, key.bom, &positions);
    let mut accepted = Vec::with_capacity(decoded.len());
    let mut known = HashMap::new();
    for (index, (event, payload)) in decoded.into_iter().enumerate() {
        let (Some(anchor), start, end) = (
            offsets[index * 3],
            offsets[index * 3 + 1],
            offsets[index * 3 + 2],
        ) else {
            output.invalid += 1;
            continue;
        };
        let handler = match payload.handler {
            None => Value::Null,
            Some((script, from, to)) if script == payload.script => match (start, end) {
                (Some(start), Some(end)) => json!({"script_id":script,"start":from,"end":to,
                    "byte_offset":start,"byte_size":end - start}),
                _ => {
                    output.invalid += 1;
                    continue;
                }
            },
            Some((script, from, to)) => {
                json!({"script_id":script,"start":from,"end":to,"byte_offset":null,"byte_size":null})
            }
        };
        output.count += 1;
        let id = event["frame_id"].as_str().unwrap_or("");
        let context = *known.entry((payload.realm, id)).or_insert_with(|| {
            output.contexts.push(Context {
                realm: payload.realm,
                id: id.to_owned(),
                owner: payload.owner,
                accepted: 0,
                retained: 0,
            });
            output.contexts.len() - 1
        });
        output.contexts[context].accepted += 1;
        accepted.push((event, payload, anchor, handler, context));
    }
    let counts = output.contexts.iter().map(|context| context.accepted);
    let shares = shares(&counts.collect::<Vec<_>>(), super::MAX_SAMPLES);
    for (event, payload, anchor, handler, context) in accepted {
        if output.contexts[context].retained == shares[context] {
            continue;
        }
        output.contexts[context].retained += 1;
        output.rows.push(json!({
            "event": super::event_reference(event),
            "monotonic_time_ns": event["monotonic_time_ns"],
            "thread_id": event["thread_id"],
            "realm": payload.realm,
            "context_id": event["frame_id"],
            "owner_context_id": payload.owner.map(|owner| owner.to_string()),
            "shape": payload.shape,
            "site_slot": payload.slot,
            "script_id": payload.script,
            "anchor_offset": anchor,
            "selector_kind": payload.kind,
            "selector": (payload.kind == "integer").then_some(payload.selector),
            "selector_bits": payload.selector,
            "handler": handler,
            "activation_id": payload.activation,
            "parent_activation_id": (payload.parent != 0).then_some(payload.parent),
            "new_activation": payload.flags & NEW_ACTIVATION != 0,
            "parent_unknown": payload.flags & PARENT_UNKNOWN != 0,
            "parent_search_truncated": payload.flags & PARENT_TRUNCATED != 0,
            "site_sample_index": payload.site_sample,
            "sample_index": payload.sample,
        }));
    }
    output
}

/// Renderer losses named by `native_js_dispatch_*` gaps in one session.
#[derive(Clone)]
pub(crate) struct Gap {
    pub session_id: String,
    pub reason: String,
}

/// A vm gap whose payload text is a native JavaScript dispatch loss reason.
pub(crate) fn gap(event: &Value) -> Option<Gap> {
    if event["category"] != "vm" || event["type"] != "gap" {
        return None;
    }
    let payload = hex::decode(event["payload"].as_str()?).ok()?;
    let reason = std::str::from_utf8(&payload).ok()?;
    let known = matches!(
        reason,
        "native_js_dispatch_budget_incomplete"
            | "native_js_dispatch_site_budget_incomplete"
            | "native_js_dispatch_transport_unavailable"
            | "native_js_dispatch_input_unavailable"
            | "native_js_dispatch_ids_exhausted"
    ) || reason
        .strip_prefix("native_js_dispatch_site_")
        .and_then(|rest| rest.strip_suffix("_compiled_before_arming"))
        .is_some_and(|slot| {
            slot.parse::<usize>()
                .is_ok_and(|value| value < SITE_LIMIT && value.to_string() == slot)
        });
    known.then(|| Gap {
        session_id: event["session_id"].as_str().unwrap_or("").to_owned(),
        reason: reason.to_owned(),
    })
}

/// The workspace omission for this session's native JavaScript losses.
pub(super) fn gap_omission(artifact: &Value, gaps: &[Gap]) -> Option<Value> {
    let mut reasons = std::collections::BTreeMap::<&str, u64>::new();
    for gap in gaps
        .iter()
        .filter(|gap| artifact["session_id"].as_str() == Some(gap.session_id.as_str()))
    {
        *reasons.entry(&gap.reason).or_default() += 1;
    }
    if reasons.is_empty() {
        return None;
    }
    let mut detail = reasons
        .iter()
        .map(|(reason, count)| format!("{reason} x{count}"))
        .collect::<Vec<_>>()
        .join(", ");
    detail.insert_str(0, "Native JavaScript dispatch capture reported losses: ");
    if detail.len() > 240 {
        let mut end = 236;
        while !detail.is_char_boundary(end) {
            end -= 1;
        }
        detail.truncate(end);
        detail.push_str(" ...");
    }
    Some(json!({"reason":"native-js-dispatch-incomplete","detail":detail}))
}

/// The site file for this artifact's interpreter candidates, with every
/// refused candidate and its reason. A self call takes one entry for every
/// read that feeds it, all of them or none.
pub(super) fn arming(artifact: &Value, bytes: &[u8], roles: &Roles) -> Option<Value> {
    use crate::vm::dispatch_shape::javascript::{ANCHOR_UNOBSERVABLE, ANCHOR_UNRESOLVED};
    let candidates = roles
        .js_sites()
        .iter()
        .filter(|site| site.role == Role::InterpreterCandidate)
        .collect::<Vec<_>>();
    let left_out = roles
        .js_sites()
        .iter()
        .filter_map(|site| Some((site, site.ladder_left_out.as_deref()?)))
        .collect::<Vec<_>>();
    if candidates.is_empty() && left_out.is_empty() {
        return None;
    }
    let key = source_key(bytes);
    let offsets = candidates
        .iter()
        .flat_map(|site| site.anchors.iter().copied())
        .collect::<Vec<_>>();
    let positions = match (&key, lone_surrogates::text(bytes)) {
        (Some(key), Some((text, _))) => utf16_offsets(&text, key.bom, &offsets),
        _ => vec![None; offsets.len()],
    };
    let mut positions = positions.into_iter();
    let mut sites = Vec::new();
    let mut refused = Vec::new();
    for site in candidates {
        let entry = |anchor: u32, shape: &str, key: &SourceKey| {
            json!({
                "anchor_offset": anchor,
                "artifact_id": artifact["artifact_id"],
                "artifact_sha256": artifact["sha256"],
                "byte_offset": site.byte_offset,
                "shape": shape,
                "source_length": key.length,
                "source_sha256": hex::encode(key.sha256),
            })
        };
        let anchors = positions
            .by_ref()
            .take(site.anchors.len())
            .collect::<Option<Vec<_>>>();
        let reason = match (&key, site.shape(), anchors) {
            (None, ..) => "js-dispatch-source-not-utf8",
            (_, None, _) => ANCHOR_UNOBSERVABLE,
            (_, _, None) => ANCHOR_UNRESOLVED,
            (_, _, Some(anchors)) if anchors.is_empty() => {
                site.refusal.as_deref().unwrap_or(ANCHOR_UNRESOLVED)
            }
            (Some(key), Some(shape), Some(anchors)) if site.arming_withheld.is_some() => {
                // Not armed by itself. The entry is listed so that a reader
                // who knows this is an interpreter can arm it by hand.
                refused.push(json!({
                    "byte_offset": site.byte_offset,
                    "instruction": site.instruction,
                    "reason": site.arming_withheld,
                    "site": entry(anchors[0], shape, key),
                }));
                continue;
            }
            (_, _, Some(anchors)) if sites.len() + anchors.len() > SITE_LIMIT => {
                "js-dispatch-site-limit"
            }
            (Some(key), Some(shape), Some(anchors)) => {
                sites.extend(anchors.into_iter().map(|anchor| entry(anchor, shape, key)));
                continue;
            }
        };
        refused.push(json!({
            "byte_offset": site.byte_offset,
            "instruction": site.instruction,
            "reason": reason,
        }));
    }
    // A ladder that may be ordinary code is never armed, and says so.
    refused.extend(left_out.into_iter().map(|(site, reason)| {
        json!({
            "byte_offset": site.byte_offset,
            "instruction": site.instruction,
            "reason": reason,
        })
    }));
    // base::JSONWriter writes sorted keys without whitespace; serde_json
    // maps are sorted, so the compact rendering is the canonical file.
    let file = (!sites.is_empty())
        .then(|| serde_json::to_string(&json!({"sites":sites,"version":1})).expect("JSON"));
    Some(json!({
        "version": 1,
        "source_sha256": key.as_ref().map(|key| hex::encode(key.sha256)),
        "source_length": key.as_ref().map(|key| key.length),
        "sites": sites,
        "refused": refused,
        // Every refused site is listed; earlier revisions listed 64.
        "omitted_refused_count": 0,
        "file": file,
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn source_key_strips_one_mark_and_hashes_utf16() {
        let text = "\u{feff}a\u{3a9}\u{1d535}";
        let key = source_key(text.as_bytes()).unwrap();
        assert_eq!((key.bom, key.length), (3, 4));
        let mut units = Vec::new();
        for unit in "a\u{3a9}\u{1d535}".encode_utf16() {
            units.extend(unit.to_le_bytes());
        }
        assert_eq!(key.sha256.as_slice(), Sha256::digest(&units).as_slice());
        // Only the first mark is the byte-order mark.
        assert_eq!(source_key("\u{feff}\u{feff}".as_bytes()).unwrap().length, 1);
        assert!(source_key(&[0xff, 0xfe]).is_none());
        // A large text crosses the hashing buffer exactly.
        let long = "x".repeat(1537);
        let mut units = Vec::new();
        for unit in long.encode_utf16() {
            units.extend(unit.to_le_bytes());
        }
        assert_eq!(
            source_key(long.as_bytes()).unwrap().sha256.as_slice(),
            Sha256::digest(&units).as_slice()
        );
    }

    #[test]
    fn utf16_positions_map_to_artifact_bytes_and_back() {
        let text = "\u{feff}a\u{3a9}\u{1d535}b";
        // a=0, Omega=1, the astral letter covers 2 and 3, b=4, end=5.
        let mapped = utf8_offsets(text, 3, &[4, 0, 1, 2, 3, 5, 6]);
        assert_eq!(
            mapped,
            vec![Some(10), Some(3), Some(4), Some(6), None, Some(11), None]
        );
        assert_eq!(
            utf16_offsets(text, 3, &[10, 3, 4, 6, 7, 0]),
            vec![Some(4), Some(0), Some(1), Some(2), None, None]
        );
    }

    fn put(bytes: &mut [u8], at: usize, value: u32, width: usize) {
        bytes[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
    }

    /// A valid `switch` record at `anchor` of `source`.
    pub(crate) fn record(source: &str, anchor: u32, selector: u32) -> [u8; 128] {
        let key = source_key(source.as_bytes()).unwrap();
        let mut bytes = [0u8; 128];
        bytes[..4].copy_from_slice(&[2, 0, 128, 0]);
        bytes[4] = 1;
        bytes[5] = 1;
        put(&mut bytes, 8, 9, 4);
        put(&mut bytes, 12, anchor, 4);
        put(&mut bytes, 16, key.length, 4);
        put(&mut bytes, 20, selector, 4);
        put(&mut bytes, 36, 1, 4);
        bytes[48..80].copy_from_slice(&key.sha256);
        bytes
    }

    pub(crate) fn event(sequence: u64, payload: &[u8; 128]) -> Value {
        json!({"protocol_version":3,"session_id":"1","sequence_number":sequence.to_string(),
            "process_id":1,"thread_id":1,"monotonic_time_ns":sequence.to_string(),"tab_id":0,
            "navigation_id":"0","frame_id":"1","artifact_id":"0","parent_event_id":"0",
            "request_id":"0","flags":0,"payload_size":128,"payload_encoding":"hex",
            "payload_truncated":false,"category":"vm","type":"js_dispatch_observation",
            "payload":hex::encode(payload)})
    }

    #[test]
    fn payload_rules_match_the_contract_table() {
        let source = "switch (x) {}";
        let base = record(source, 0, 7);
        assert!(payload(&base).is_some());
        let mutate = |change: &dyn Fn(&mut [u8; 128])| {
            let mut bytes = base;
            change(&mut bytes);
            payload(&bytes).is_some()
        };
        type Mutation<'a> = (&'a str, &'a dyn Fn(&mut [u8; 128]));
        let version_1 = |b: &mut [u8; 128], slot: u8, site_sample: u32, sample: u32| {
            b[0] = 1;
            b[6] = slot;
            put(b, 44, site_sample, 2);
            put(b, 46, sample, 2);
        };
        let rejected: [Mutation<'_>; 26] = [
            ("version", &|b| b[0] = 5),
            ("realm before version 4", &|b| b[88] = 1),
            ("owner before version 4", &|b| b[87] = 1),
            ("no realm", &|b| b[0] = 4),
            ("realm", &|b| (b[0], b[88]) = (4, 7)),
            ("document owner", &|b| (b[0], b[88], b[87]) = (4, 1, 1)),
            ("service worker owner", &|b| {
                (b[0], b[88], b[80]) = (4, 4, 1)
            }),
            ("dedicated worker without owner", &|b| {
                (b[0], b[88]) = (4, 2)
            }),
            ("version zero", &|b| b[0] = 0),
            ("size", &|b| b[2] = 127),
            ("shape", &|b| {
                b[0] = 3;
                b[4] = 5;
            }),
            ("read shape before version 3", &|b| b[4] = 3),
            ("ladder shape before version 3", &|b| b[4] = 4),
            ("kind", &|b| b[5] = 10),
            ("flags", &|b| b[7] = 16),
            ("script", &|b| put(b, 8, 0, 4)),
            ("anchor", &|b| put(b, 12, 13, 4)),
            ("non-integer bits", &|b| b[5] = 3),
            ("boolean bits", &|b| {
                b[5] = 7;
                put(b, 20, 2, 4);
            }),
            ("switch handler", &|b| {
                b[7] = HANDLER_SPAN;
                put(b, 24, 9, 4);
                put(b, 28, 1, 4);
                put(b, 32, 2, 4);
            }),
            ("handler without flag", &|b| put(b, 24, 9, 4)),
            ("parent order", &|b| put(b, 40, 1, 4)),
            ("version 1 slot", &|b| version_1(b, 8, 0, 0)),
            ("version 1 site sample", &|b| version_1(b, 0, 64, 0)),
            ("version 1 sample", &|b| version_1(b, 0, 0, 256)),
            ("reserved", &|b| b[127] = 1),
        ];
        for (name, change) in rejected {
            assert!(!mutate(change), "{name}");
        }
        for (realm, name) in REALMS.iter().enumerate() {
            for owner in [0, 1 << 63] {
                let mut bytes = base;
                (bytes[0], bytes[88]) = (4, realm as u8 + 1);
                bytes[80..88].copy_from_slice(&u64::to_le_bytes(owner));
                let valid = match *name {
                    "dedicated-worker" => owner != 0,
                    "worklet" | "audio-worklet" => true,
                    _ => owner == 0,
                };
                assert_eq!(payload(&bytes).is_some(), valid, "{name} {owner}");
                if let Some(row) = payload(&bytes) {
                    assert_eq!((row.realm, row.owner.unwrap_or(0)), (*name, owner));
                }
            }
        }
        // Version 2 takes every slot and ordinal; version 1 stays readable.
        let last = {
            let mut bytes = base;
            bytes[6] = 255;
            put(&mut bytes, 44, u32::MAX, 4);
            payload(&bytes).expect("last slot")
        };
        assert_eq!(
            (last.slot, last.site_sample, last.sample),
            (255, u32::MAX, None)
        );
        let old = {
            let mut bytes = base;
            version_1(&mut bytes, 7, 63, 255);
            payload(&bytes).expect("version 1")
        };
        assert_eq!((old.slot, old.site_sample, old.sample), (7, 63, Some(255)));
        assert!(mutate(&|b| {
            b[5] = 7;
            put(b, 20, 1, 4);
        }));
        assert!(mutate(&|b| {
            put(b, 36, 2, 4);
            put(b, 40, 1, 4);
        }));
        assert!(!mutate(&|b| {
            put(b, 36, 2, 4);
            put(b, 40, 1, 4);
            b[7] = PARENT_UNKNOWN;
        }));
        let spanned = |shape: u8, start: u32, end: u32, script: u32| {
            let mut bytes = base;
            bytes[0] = 3;
            bytes[4] = shape;
            bytes[7] = HANDLER_SPAN;
            put(&mut bytes, 24, script, 4);
            put(&mut bytes, 28, start, 4);
            put(&mut bytes, 32, end, 4);
            payload(&bytes).is_some()
        };
        // A read carries the function it picked, as a call the one it ran.
        for shape in [2, 3] {
            assert!(spanned(shape, 1, 2, 9), "{shape}");
            assert!(!spanned(shape, 2, 2, 9) && !spanned(shape, 1, 2, 0));
        }
        assert!(!spanned(1, 1, 2, 9) && !spanned(4, 1, 2, 9));
        for shape in 1..=4 {
            assert!(mutate(&|b| {
                b[0] = 3;
                b[4] = shape;
            }));
        }
    }

    #[test]
    fn records_join_only_this_text_in_its_session_and_frame() {
        let source = "\u{feff}// \u{3a9}\nswitch (x) {}";
        let artifact = json!({"kind":"javascript","artifact_id":"5","sha256":"00","session_id":"1","frame_id":"1"});
        let anchor = "// \u{3a9}\n".encode_utf16().count() as u32;
        let good = event(1, &record(source, anchor, 7));
        let output = collect(&artifact, source.as_bytes(), std::slice::from_ref(&good));
        assert_eq!((output.count, output.invalid), (1, 0));
        let row = &output.rows[0];
        assert_eq!(row["anchor_offset"], source.find("switch").unwrap());
        assert_eq!(row["selector"], 7);
        assert_eq!(row["handler"], Value::Null);
        assert_eq!(row["parent_activation_id"], Value::Null);
        // Another session or frame is another capture, and other text is
        // another artifact's record: neither is counted here.
        for (key, value) in [("session_id", "2"), ("frame_id", "2")] {
            let mut other = good.clone();
            other[key] = json!(value);
            let output = collect(&artifact, source.as_bytes(), &[other]);
            assert_eq!((output.count, output.invalid), (0, 0), "{key}");
        }
        let other = event(2, &record("switch (y) {}", 0, 7));
        assert_eq!(collect(&artifact, source.as_bytes(), &[other]).count, 0);
        // A malformed record of this text is counted as invalid.
        for (key, value) in [
            ("artifact_id", json!("3")),
            ("navigation_id", json!("3")),
            ("parent_event_id", json!("3")),
            ("flags", json!(1)),
            ("payload_truncated", json!(true)),
            ("thread_id", json!(0)),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            let output = collect(&artifact, source.as_bytes(), &[bad]);
            assert_eq!((output.count, output.invalid), (0, 1), "{key}");
        }
        let mut reserved = record(source, anchor, 7);
        reserved[100] = 1;
        let output = collect(&artifact, source.as_bytes(), &[event(3, &reserved)]);
        assert_eq!((output.count, output.invalid), (0, 1));
        // A position inside a surrogate pair is not a site of this text.
        let astral = "\u{1d535}switch (x) {}";
        let output = collect(
            &artifact,
            astral.as_bytes(),
            &[event(4, &record(astral, 1, 0))],
        );
        assert_eq!((output.count, output.invalid), (0, 1));
    }

    #[test]
    fn a_busy_document_cannot_take_a_workers_rows() {
        let source = "switch (x) {}";
        let limit = crate::vm_opcode::MAX_SAMPLES;
        let artifact = json!({"kind":"javascript","session_id":"1","frame_id":"1"});
        let mut events = (1..=limit as u64 + 10)
            .map(|sequence| event(sequence, &record(source, 0, 7)))
            .collect::<Vec<_>>();
        let output = collect(&artifact, source.as_bytes(), &events[..limit]);
        assert!(output.rows.len() == limit && output.limit_omission().is_none());
        let mut bytes = record(source, 0, 7);
        (bytes[0], bytes[88], bytes[80]) = (4, 2, 1);
        for (offset, context) in ["77", "78", "77"].iter().enumerate() {
            let mut worker = event(limit as u64 + 11 + offset as u64, &bytes);
            worker["frame_id"] = json!(context);
            events.push(worker);
        }
        let output = collect(&artifact, source.as_bytes(), &events);
        assert_eq!(
            (output.count, output.rows.len()),
            (limit as u64 + 13, limit)
        );
        let contexts = output
            .contexts
            .iter()
            .map(|context| {
                (
                    context.realm,
                    &*context.id,
                    context.accepted,
                    context.retained,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            contexts,
            [
                ("document", "1", limit as u64 + 10, limit - 3),
                ("dedicated-worker", "77", 2, 2),
                ("dedicated-worker", "78", 1, 1),
            ]
        );
        for context in &output.contexts {
            let rows = output.rows.iter().filter(|row| {
                row["realm"] == context.realm && row["context_id"] == context.id.as_str()
            });
            assert_eq!(rows.count(), context.retained, "{}", context.id);
        }
        let omission = output.limit_omission().unwrap();
        assert_eq!(
            omission["detail"],
            "Kept 4096 of 4109 native JavaScript dispatch records, shared evenly between \
             contexts: document 1: 4093 of 4106, dedicated-worker 77: 2 of 2, \
             dedicated-worker 78: 1 of 1"
        );
    }

    #[test]
    fn row_shares_fill_the_limit_and_differ_only_where_a_context_is_small() {
        for (accepted, limit, expected) in [
            (&[][..], 4, &[][..]),
            (&[2, 1], 4, &[2, 1]),
            (&[9, 1, 9], 9, &[4, 1, 4]),
            (&[9, 9, 9], 10, &[3, 3, 4]),
            (&[1, 100, 3], 8, &[1, 4, 3]),
            (&[1, 1, 1], 2, &[0, 1, 1]),
        ] {
            assert_eq!(shares(accepted, limit), expected, "{accepted:?} {limit}");
        }
        // More contexts than names fit still make a bounded sentence.
        let many = Observations {
            count: 5000,
            contexts: (0..5000u64)
                .map(|index| Context {
                    realm: "dedicated-worker",
                    id: (u64::MAX - index).to_string(),
                    owner: Some(1),
                    accepted: 1,
                    retained: usize::from(index > 903),
                })
                .collect(),
            ..Default::default()
        };
        let detail = many.limit_omission().unwrap()["detail"].clone();
        let detail = detail.as_str().unwrap();
        assert!(detail.len() <= 240 && detail.ends_with(" more"), "{detail}");
        assert!(detail.contains(": 0 of 1"), "{detail}");
    }

    #[test]
    fn a_malformed_worker_record_of_this_text_is_counted_in_any_frame() {
        let source = "switch (x) {}";
        let mut bytes = record(source, 0, 7);
        // A dedicated worker's record must name its owner.
        (bytes[0], bytes[88]) = (4, 2);
        let mut worker = event(1, &bytes);
        worker["frame_id"] = json!("77");
        // A malformed document record of another frame is another frame's.
        bytes[88] = 1;
        bytes[127] = 1;
        let mut document = event(2, &bytes);
        document["frame_id"] = json!("77");
        for frame in ["1", "77"] {
            let artifact = json!({"kind":"javascript","session_id":"1","frame_id":frame});
            let events = [worker.clone(), document.clone()];
            let output = collect(&artifact, source.as_bytes(), &events);
            let expected = if frame == "77" { 2 } else { 1 };
            assert_eq!((output.count, output.invalid), (0, expected), "{frame}");
            assert!(event_key(&worker).is_none());
        }
        let other = json!({"kind":"javascript","session_id":"1","frame_id":"1"});
        assert_eq!(collect(&other, b"switch (y) {}", &[worker]).invalid, 0);
    }

    #[test]
    fn a_worker_record_joins_its_text_in_any_frame_of_the_session() {
        let source = "switch (x) {}";
        let mut bytes = record(source, 0, 7);
        (bytes[0], bytes[88], bytes[80]) = (4, 2, 1);
        let mut worker = event(1, &bytes);
        worker["frame_id"] = json!("77");
        // The text a worker compiled is an artifact of no frame, or one of a
        // page that ran the same text first.
        for frame in ["0", "1", "9"] {
            let artifact = json!({"kind":"javascript","session_id":"1","frame_id":frame});
            let output = collect(&artifact, source.as_bytes(), std::slice::from_ref(&worker));
            assert_eq!((output.count, output.invalid), (1, 0), "{frame}");
            let row = &output.rows[0];
            assert_eq!(
                (&row["realm"], &row["context_id"], &row["owner_context_id"]),
                (&json!("dedicated-worker"), &json!("77"), &json!("1"))
            );
            let other = json!({"kind":"javascript","session_id":"2","frame_id":frame});
            assert_eq!(
                collect(&other, source.as_bytes(), std::slice::from_ref(&worker)).count,
                0
            );
        }
        assert_eq!(event_key(&worker).unwrap().1, "");
        let document = event(2, &record(source, 0, 7));
        assert_eq!(event_key(&document).unwrap().1, "1");
        let artifact = json!({"kind":"javascript","session_id":"1","frame_id":"0"});
        let output = collect(&artifact, source.as_bytes(), &[document]);
        assert_eq!(output.count, 0, "a document's record needs its frame");
    }

    fn exported(source: &str) -> Option<Value> {
        let roles = crate::vm::dispatch_roles("javascript", source.as_bytes()).unwrap();
        let artifact =
            json!({"artifact_id":"7","sha256":hex::encode(Sha256::digest(source.as_bytes()))});
        arming(&artifact, source.as_bytes(), &roles)
    }

    fn export(source: &str) -> Value {
        exported(source).unwrap_or_else(|| panic!("no interpreter candidate: {source}"))
    }

    #[test]
    fn arming_export_writes_the_canonical_site_file() {
        // 257 owned switch interpreters: 256 are armed, the last is the limit.
        let loops = (0..=SITE_LIMIT)
            .map(|n| format!("function r{n}(c){{var p=0;while(p<c.length){{switch(c[p++]){{case 0:p+=1;break;case 1:p+=2;break;}}}}}}\n"))
            .collect::<String>();
        let source = format!("\u{feff}// \u{3a9}\n{loops}");
        let arming = export(&source);
        let sites = arming["sites"].as_array().unwrap();
        assert_eq!(sites.len(), SITE_LIMIT);
        let key = source_key(source.as_bytes()).unwrap();
        for (n, site) in sites.iter().enumerate() {
            let byte = source.match_indices("switch").nth(n).unwrap().0;
            assert_eq!(site["byte_offset"], byte);
            // The anchor is a UTF-16 position after the byte-order mark.
            assert_eq!(
                site["anchor_offset"],
                source[3..byte].encode_utf16().count()
            );
            assert_eq!(site["shape"], "switch");
            assert_eq!(site["source_length"], key.length);
            assert_eq!(site["source_sha256"], hex::encode(key.sha256));
            assert_eq!(site["artifact_id"], "7");
        }
        assert_eq!(
            arming["refused"],
            json!([{"byte_offset":source.match_indices("switch").nth(SITE_LIMIT).unwrap().0,"instruction":"switch","reason":"js-dispatch-site-limit"}])
        );
        // Exact compact JSON with sorted keys, as base::JSONWriter writes it.
        let file = arming["file"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(file).unwrap();
        assert_eq!(parsed, json!({"sites":sites,"version":1}));
        assert_eq!(serde_json::to_string(&parsed).unwrap(), file);
        assert!(file.starts_with("{\"sites\":[{\"anchor_offset\":"));
        assert!(file.ends_with("}],\"version\":1}"));

        // A comment holding `[` before the real bracket is skipped.
        let commented = "function k(c,t){var p=0;while(p<c.length){t /* [ */ [c[p++]](p);}}";
        let arming = export(commented);
        assert_eq!(
            armed(&arming),
            [(commented.find("[c[p++]](p)").unwrap(), "indexed-call")]
        );
    }

    /// (anchor, shape) of every armed entry. The sources below are ASCII, so
    /// an anchor is also a byte offset.
    fn armed(arming: &Value) -> Vec<(usize, &str)> {
        let rows = arming["sites"].as_array().unwrap();
        rows.iter()
            .map(|row| {
                (
                    row["anchor_offset"].as_u64().unwrap() as usize,
                    row["shape"].as_str().unwrap(),
                )
            })
            .collect()
    }

    fn refused(arming: &Value) -> Vec<(&str, &str)> {
        let rows = arming["refused"].as_array().unwrap();
        rows.iter()
            .map(|row| {
                (
                    row["instruction"].as_str().unwrap(),
                    row["reason"].as_str().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn an_aliased_call_is_armed_at_the_read_its_temporary_holds() {
        let source =
            "function a(c,t){var p=0;while(p<c.length){const h=(t) /* [ */ [c[p++]];h(p);}}";
        let arming = export(source);
        assert_eq!(
            armed(&arming),
            [(source.find("[c[p++]]").unwrap(), "indexed-read")]
        );
        // The entry names the call as its static site.
        assert_eq!(
            arming["sites"][0]["byte_offset"],
            source.find("h(p)").unwrap()
        );
        assert_eq!(refused(&arming), []);

        // Called twice, one read picks the handler of both calls: the first
        // call keeps it and the second says so.
        let twice = "function a(c,t){var p=0;while(p<c.length){const h=t[c[p++]];h(p);h(p);}}";
        let arming = export(twice);
        assert_eq!(armed(&arming).len(), 1);
        assert_eq!(
            arming["sites"][0]["byte_offset"],
            twice.find("h(p)").unwrap()
        );
        assert_eq!(
            refused(&arming),
            [("aliased call", "js-dispatch-read-shared")]
        );

        // An optional read is no candidate, and an optional call is refused.
        let optional = "function o(c,t){var p=0;while(p<c.length){t[c[p++]]?.(p);}}";
        assert_eq!(
            refused(&export(optional)),
            [("indexed call", "js-dispatch-shape-unobservable")]
        );
    }

    #[test]
    fn a_self_call_is_armed_at_every_read_that_feeds_it_or_at_none() {
        let machine = |table: &str, rest: &str| {
            format!(
                "function run(c,s,use){{let p=0;const ops=[{table}];{rest}let h=ops[c[p++]];while(h){{h=h(s);}}return s;}}"
            )
        };
        let add = "function(s){s.a+=1;return ops[c[p++]];}";
        let halt = "function(s){return null;}";
        let source = machine(&format!("{add},(s)=>ops[c[p++]],{halt}"), "");
        let arming = export(&source);
        let reads = source
            .match_indices("ops[c[p++]]")
            .map(|(at, _)| (at + 3, "indexed-read"))
            .collect::<Vec<_>>();
        assert_eq!(reads.len(), 3);
        assert_eq!(armed(&arming), reads);
        for site in arming["sites"].as_array().unwrap() {
            assert_eq!(site["byte_offset"], source.find("h=h(s)").unwrap());
        }
        assert_eq!(refused(&arming), []);

        // One unknown source of the next handler refuses every read: a chain
        // seen at some of its reads would look complete.
        for (name, source) in [
            (
                "a handler returns something else",
                machine(&format!("{add},function(s){{return s.next;}}"), ""),
            ),
            (
                "an entry is not written in the table",
                machine(&format!("{add},use"), ""),
            ),
            (
                "the table is passed on",
                machine(&format!("{add},{halt}"), "use(ops);"),
            ),
            (
                "an alias of the table is passed on",
                machine(&format!("{add},{halt}"), "const t=ops;use(t);"),
            ),
            (
                "a method can change the table",
                machine(&format!("{add},{halt}"), "ops.push(use);"),
            ),
            (
                "an entry is replaced",
                machine(&format!("{add},{halt}"), "ops[1]=use;"),
            ),
            (
                "an entry is replaced through an alias",
                machine(&format!("{add},{halt}"), "const t=ops;t[1]=use;"),
            ),
        ] {
            let arming = export(&source);
            assert_eq!(armed(&arming), [], "{name}");
            assert_eq!(
                refused(&arming),
                [("self call", "js-dispatch-shape-unobservable")],
                "{name}"
            );
        }

        // Two entries are left; the chain needs three, so it takes none.
        let loops = (0..SITE_LIMIT - 2)
            .map(|n| format!("function r{n}(c){{var p=0;while(p<c.length){{switch(c[p++]){{case 0:p+=1;break;case 1:p+=2;break;}}}}}}\n"))
            .collect::<String>();
        let full = format!("{loops}{source}");
        let arming = export(&full);
        assert_eq!(armed(&arming).len(), SITE_LIMIT - 2);
        assert_eq!(refused(&arming), [("self call", "js-dispatch-site-limit")]);
    }

    #[test]
    fn an_if_ladder_is_armed_only_when_its_first_test_stands_for_the_chain() {
        let machine =
            |body: &str| format!("function l(c,f){{var p=0,o;while(p<c.length){{{body}}}}}");
        let anchor = |source: &str, test: &str| source.find(test).unwrap();
        for (name, body, test, offset) in [
            (
                "else if",
                "o=c[p++];if(o===0){p+=1}else if(o===1){p+=2}else if(o===2){p+=3}",
                "o===0",
                0,
            ),
            (
                "separate ifs",
                "o=c[p++];if(o==0){p+=1}if(o==1){p+=2}if(o==2){p+=3}",
                "o==0",
                0,
            ),
            (
                "constant first",
                "o=c[p++];if(0===o){p+=1}else if(1===o){p+=2}else if(2===o){p+=3}",
                "0===o",
                4,
            ),
            (
                "either of two",
                "o=c[p++];if((o===0||o===1)&&p){p+=1}else if(o===2){p+=3}",
                "o===0",
                0,
            ),
            (
                "after another test",
                "o=c[p++];if(p>9){p+=1}else if(o===0){p+=1}else if(o===1){p+=2}else if(o===2){p+=3}",
                "o===0",
                0,
            ),
        ] {
            let source = machine(body);
            let arming = export(&source);
            assert_eq!(
                armed(&arming),
                [(anchor(&source, test) + offset, "compare-chain")],
                "{name}"
            );
        }
        for (name, body) in [
            (
                "written between tests",
                "o=c[p++];if(o===0){o=c[p++]}if(o===1){p+=2}if(o===2){p+=3}",
            ),
            (
                "a later test runs alone",
                "o=c[p++];if(p>9){if(o===0){p+=1}}if(o===1){p+=2}if(o===2){p+=3}",
            ),
            (
                "first test may be skipped",
                "o=c[p++];if(p>9&&o===0){p+=1}if(o===1){p+=2}if(o===2){p+=3}",
            ),
            ("no if", "o=c[p++];p+=o===0?1:o===1?2:o===2?3:4"),
            (
                "another function writes it",
                "o=c[p++];const g=()=>{o=1};if(o===0){g()}if(o===1){p+=2}if(o===2){p+=3}",
            ),
        ] {
            let arming = export(&machine(body));
            assert_eq!(armed(&arming), [], "{name}");
            assert_eq!(
                refused(&arming),
                [("if ladder", "js-dispatch-shape-unobservable")],
                "{name}"
            );
        }
    }

    #[test]
    fn every_form_that_writes_the_ladder_variable_between_its_tests_refuses_it() {
        let ladder = |body: &str| {
            format!("function l(c,f,x){{var p=0;while(p<c.length){{var o=c[p++];{body}}}}}")
        };
        let rest = "if(o===1){p+=2}if(o===2){p+=3}";
        let writers = [
            ("initializer", "var o=c[p++];"),
            ("array pattern", "var [o]=f;"),
            ("object pattern", "var {a:{o}}=f;"),
            ("pattern with rest", "var [...o]=f;"),
            ("for of", "for(var o of f){}"),
            ("for in", "for(var o in f){}"),
            ("for of pattern", "for(var [o] of f){}"),
            ("assignment pattern", "[o]=f;"),
            ("assignment in a head", "for(o of f){}"),
            ("block function", "{function o(){}}"),
            ("switch function", "switch(p){case 1:function o(){}}"),
            ("direct eval", "eval(x);"),
        ];
        for (name, write) in writers {
            for body in [
                format!("if(o===0){{p+=1}}{write}{rest}"),
                format!("if(o===0){{{write}}}{rest}"),
            ] {
                let arming = export(&ladder(&body));
                assert_eq!(armed(&arming), [], "{name}: {body}");
                assert_eq!(
                    refused(&arming),
                    [("if ladder", "js-dispatch-shape-unobservable")],
                    "{name}: {body}"
                );
            }
        }
        let tests = format!("if(o===0){{p+=1}}{rest}");
        for (name, source) in [
            (
                "another script can write a global",
                format!("var c=[],p=0;while(p<c.length){{var o=c[p++];{tests}}}"),
            ),
            (
                "arguments writes a parameter",
                format!(
                    "function l(o,c){{var p=0;while(p<c.length){{o=c[p++];if(o===0){{arguments[0]=1}}{rest}}}}}"
                ),
            ),
            (
                "a var writes the catch parameter it shadows",
                format!(
                    "function l(c){{var p=0;while(p<c.length){{try{{f()}}catch(o){{o=c[p++];if(o===0){{var o=1}}{rest}}}}}}}"
                ),
            ),
            (
                "a with object can hold the variable",
                format!(
                    "function l(c,w){{var p=0,o;while(p<c.length){{o=c[p++];with(w){{{tests}}}}}}}"
                ),
            ),
        ] {
            let arming = export(&source);
            assert_eq!(armed(&arming), [], "{name}");
            assert_eq!(arming["refused"].as_array().unwrap().len(), 1, "{name}");
        }
        // The same writes before the first test or after the last change nothing.
        for source in [
            ladder(&format!("var [o]=f;{tests}")),
            ladder(&format!("{tests}var {{o}}=f;for(var o of f){{}}")),
            format!("const c=[];let p=0;while(p<c.length){{const o=c[p++];{tests}}}export{{p}}"),
        ] {
            assert_eq!(armed(&export(&source)).len(), 1, "{source}");
        }
    }

    #[test]
    fn a_self_call_with_another_supplier_or_a_reachable_table_is_refused() {
        let add = "function(s){s.a+=1;return ops[c[p++]];}";
        let halt = "function(s){return null;}";
        let machine = |table: &str, rest: &str, after: &str| {
            format!(
                "function run(c,s,use){{var p=0;const ops={table};{rest}var h=ops[c[p++]];{after}while(h){{h=h(s);}}return s;}}"
            )
        };
        let list = format!("[{add},{halt}]");
        assert_eq!(armed(&export(&machine(&list, "", ""))).len(), 2);
        for (table, rest, after) in [
            // A computed method changes the table as a named one does.
            (list.as_str(), "ops[\"push\"](use);", ""),
            (&list, "ops[\"fill\"](use);", ""),
            (&list, "ops[s.m](use);", ""),
            (&list, "ops[s.m]?.(use);", ""),
            (&list, "(ops[s.m])(use);", ""),
            (&list, "ops[s.m]`x`;", ""),
            (&list, "const t=ops;t[\"push\"](use);", ""),
            (&list, "delete (ops[1]);", ""),
            (&list, "[ops[1]]=[use];", ""),
            // Called in place, a handler is given the table as `this`.
            (&list, "ops[0](s);", ""),
            (
                "[function(s){this[1]=s;return ops[c[p++]];}]",
                "ops[0](s);",
                "",
            ),
            // An accessor is not an entry: it returns one.
            (
                "{get 0(){return ops[c[p++]];},1:function(s){return null;}}",
                "",
                "",
            ),
        ] {
            let source = machine(table, rest, after);
            let arming = export(&source);
            assert_eq!(
                armed(&arming)
                    .iter()
                    .filter(|(_, shape)| *shape == "indexed-read")
                    .count(),
                0,
                "{source}"
            );
            assert!(
                refused(&arming).contains(&("self call", "js-dispatch-shape-unobservable")),
                "{source}"
            );
        }
        // Any other form that writes the variable leaves the call tied to no
        // table, so it is no interpreter candidate and there is no site.
        for (rest, after) in [
            ("", "var {h}=use;"),
            ("", "var [h]=use;"),
            ("", "for(var h of use){}"),
            ("", "for(var h in use){}"),
            ("", "if(s){function h(){}}"),
            ("", "{function h(){}}"),
            ("function h(){}", ""),
        ] {
            let source = machine(&list, rest, after);
            assert!(exported(&source).is_none(), "{source}");
        }
        let source = machine(&list, "", "eval(s);");
        assert_eq!(armed(&export(&source)), [], "{source}");
        // Tables and variables of a script are global; a module's are its own
        // unless it exports them.
        let body = |ops: &str, h: &str, end: &str| {
            format!(
                "let p=0;const c=[],s={{}};{ops} ops={list};{h} h=ops[c[p++]];while(h){{h=h(s);}}{end}"
            )
        };
        for (ops, h, end, count) in [
            ("const", "let", "export{s};", 2),
            ("const", "export let", "", 2),
            ("export const", "let", "", 0),
            ("const", "let", "export{ops};", 0),
            ("const", "let", "export default ops;", 0),
            ("const", "let", "export const t=ops;", 0),
            ("var", "var", "", 0),
            ("const", "let", "", 0),
        ] {
            let source = body(ops, h, end);
            assert_eq!(armed(&export(&source)).len(), count, "{source}");
        }
        for source in [
            format!(
                "var c,p=0,ops={list};function run(s){{let h=ops[c[p++]];while(h){{h=h(s);}}}}"
            ),
            format!(
                "var h;function run(c,s){{var p=0;const ops={list};h=ops[c[p++]];while(h){{h=h(s);}}}}"
            ),
        ] {
            assert_eq!(armed(&export(&source)), [], "{source}");
        }
    }

    #[test]
    fn a_temporary_with_another_writer_or_read_inside_its_call_is_not_armed() {
        let machine =
            |body: &str| format!("function a(c,t,u){{var p=0;while(p<c.length){{{body}}}}}");
        assert_eq!(armed(&export(&machine("var h=t[c[p++]];h(p);"))).len(), 1);
        // Every write of the temporary counts, so none of these calls is tied
        // to the read at all.
        for write in [
            "var [h]=u;",
            "var {h}=u;",
            "for(var h of u){}",
            "for(var h in u){}",
            "{function h(){}}",
        ] {
            let source = machine(&format!(
                "var h=t[c[p++]];{write}h(p);switch(c[p++]){{case 0:p+=1;break;case 1:p+=2;}}"
            ));
            let arming = export(&source);
            assert!(
                armed(&arming).iter().all(|(_, shape)| *shape == "switch"),
                "{source}"
            );
        }
        // The call reads its temporary before its arguments run: this read
        // picks the handler of the next call.
        for body in ["var h;h(p,h=t[c[p++]]);", "var h=t[c[p++]];eval(u);h(p);"] {
            let arming = export(&machine(body));
            assert_eq!(armed(&arming), [], "{body}");
            assert_eq!(
                refused(&arming),
                [("aliased call", "js-dispatch-shape-unobservable")],
                "{body}"
            );
        }
        let global = "var c=[],t=[],p=0;while(p<c.length){var h=t[c[p++]];h(p);}";
        assert_eq!(armed(&export(global)), []);
    }

    #[test]
    fn member_bracket_skips_only_trivia_between_object_and_key() {
        use crate::vm::dispatch_shape::javascript::member_bracket;
        let at = |text: &str| member_bracket(text, 1, text.len());
        assert_eq!(at("t[k]"), Some(1));
        assert_eq!(at("t /* [ */ \n // x\n [k"), Some(18));
        assert_eq!(at("t) ?.[k"), Some(5));
        assert_eq!(at("t\u{a0}\u{feff}[k"), Some(6));
        assert_eq!(at("t . [k"), None);
        assert_eq!(at("t /* open"), None);
        assert_eq!(at("t\n"), None);
    }

    const FIXTURE: &[u8] =
        include_bytes!("../../../tools/fixtures/native-js-dispatch/two-level-vm.js");
    const GOLDEN_VALID: [&str; 15] = [
        "default",
        "indexed",
        "nested",
        "string-selector",
        "parent-unknown",
        "wide-identities",
        "last-slot",
        "version-1",
        "version-2",
        "indexed-read",
        "compare-chain",
        "version-3",
        "dedicated-worker",
        "service-worker",
        "worklet-without-owner",
    ];

    fn golden(exe: &str, case: &str) -> Value {
        let process = std::process::Command::new(exe)
            .args(["--case", case])
            .output()
            .expect("run C++ producer");
        assert!(
            process.status.success(),
            "C++ case {case}: {}",
            String::from_utf8_lossy(&process.stderr)
        );
        serde_json::from_slice(&process.stdout).expect("EventToJson output")
    }

    fn golden_artifact(root: &std::path::Path, event: &Value) -> Value {
        let hash = hex::encode(Sha256::digest(FIXTURE));
        std::fs::create_dir_all(root.join("blobs")).unwrap();
        std::fs::write(root.join(format!("blobs/{hash}.bin")), FIXTURE).unwrap();
        json!({"protocol_version":1,"artifact_id":"5","parent_artifact_id":"0","creator_event_id":"0",
            "execution_context_id":"1","capture_origin":"unknown","kind":"javascript",
            "url":"fixture://native-js-dispatch/two-level-vm.js","mime_type":"text/javascript",
            "byte_size":FIXTURE.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin"),
            "session_id":event["session_id"],"navigation_id":"0","frame_id":event["frame_id"]})
    }

    #[test]
    #[ignore = "requires actual C++ producer; make check supplies REB_NATIVE_JS_GOLDEN"]
    fn native_js_cpp_golden() {
        let exe = std::env::var("REB_NATIVE_JS_GOLDEN").expect("actual C++ producer required");
        let key = source_key(FIXTURE).unwrap();
        for case in GOLDEN_VALID.iter().chain(&[
            "reserved",
            "version",
            "size",
            "truncated",
            "shape",
            "version-2-shape",
            "worker-without-owner",
            "document-owner",
            "shared-worker-owner",
            "realm-zero",
            "realm",
            "version-3-realm",
            "version-3-owner",
            "compare-chain-handler",
            "kind",
            "version-1-slot",
            "flags",
            "parent-order",
            "handler-without-flag",
            "switch-handler",
            "non-integer-bits",
            "version-1-sample-index",
            "version-1-site-sample-index",
            "anchor",
            "boolean-bits",
            "activation",
            "script",
            "source-length",
            "parent-flags",
            "handler-order",
            "handler-script",
            "envelope-version",
            "envelope-flags",
            "identity",
            "artifact",
            "parent-event",
            "navigation",
            "request",
            "big-endian",
        ]) {
            let event = golden(&exe, case);
            let artifact = json!({"kind":"javascript","session_id":event["session_id"],"frame_id":event["frame_id"]});
            let output = collect(&artifact, FIXTURE, std::slice::from_ref(&event));
            let valid = GOLDEN_VALID.contains(case);
            assert_eq!(output.count, u64::from(valid), "C++ case {case}");
            assert_eq!(event_key(&event).is_some(), valid, "C++ case {case}");
            if valid {
                assert_eq!(
                    event_key(&event).unwrap().2,
                    key.sha256,
                    "fixture key {case}"
                );
            }
        }
        // The product path: the owned fixture, every valid record but the
        // wide-identity one, and a worker of its document, through the store,
        // workspace and schema.
        let root = tempfile::tempdir().unwrap();
        let events = GOLDEN_VALID[..5]
            .iter()
            .chain(&["dedicated-worker"])
            .map(|case| golden(&exe, case))
            .collect::<Vec<_>>();
        let manifest = golden_artifact(root.path(), &events[0]);
        std::fs::write(root.path().join("manifest.jsonl"), format!("{manifest}\n")).unwrap();
        let path = root.path().join("events.jsonl");
        std::fs::write(
            &path,
            events
                .iter()
                .map(|event| format!("{event}\n"))
                .collect::<String>(),
        )
        .unwrap();
        crate::vm::store(root.path(), &path).unwrap();
        let document: Value = serde_json::from_slice(
            &std::fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
        )
        .unwrap();
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["runtime"], "javascript", "{document:#}");
        assert_eq!(workspace["native_js_observation_count"], 6);
        let rows = workspace["native_js_observations"].as_array().unwrap();
        let worker = rows
            .iter()
            .find(|row| row["realm"] == "dedicated-worker")
            .unwrap();
        assert_eq!(worker["owner_context_id"], rows[0]["context_id"]);
        assert_ne!(worker["context_id"], rows[0]["context_id"]);
        let claims = workspace["observed_claims"].as_array().unwrap();
        assert!(claims.iter().all(|claim| claim["stream"] == "native-js"));
        assert_eq!(claims.len(), 4, "{claims:#?}");
        let nested = workspace["nested_guests"].as_array().unwrap();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0]["outer"]["activation_id"], 1);
        assert_eq!(nested[0]["inner"]["activation_id"], 2);
        let schema: Value = serde_json::from_str(include_str!(
            "../../../protocol/vm-opcode-workspace-v2.schema.json"
        ))
        .unwrap();
        jsonschema::validator_for(&schema)
            .unwrap()
            .validate(&document)
            .unwrap();
        if let Ok(path) = std::env::var("REB_NATIVE_JS_WORKSPACE_OUTPUT") {
            std::fs::write(path, serde_json::to_vec(&document).unwrap()).unwrap();
        }
        super::super::export_golden_evidence(root.path(), "REB_NATIVE_JS_EVIDENCE_OUTPUT");
    }

    #[test]
    fn loss_gaps_are_recognized_by_exact_reason() {
        let gap_event = |reason: &str| json!({"category":"vm","type":"gap","session_id":"1","payload":hex::encode(reason)});
        for reason in [
            "native_js_dispatch_budget_incomplete",
            "native_js_dispatch_site_budget_incomplete",
            "native_js_dispatch_transport_unavailable",
            "native_js_dispatch_input_unavailable",
            "native_js_dispatch_ids_exhausted",
            "native_js_dispatch_site_7_compiled_before_arming",
            "native_js_dispatch_site_255_compiled_before_arming",
        ] {
            assert_eq!(gap(&gap_event(reason)).unwrap().reason, reason);
        }
        for reason in [
            "native_js_dispatch_site_256_compiled_before_arming",
            "native_js_dispatch_site_07_compiled_before_arming",
            "native_js_dispatch_other",
            "native_wasm_dispatch_budget_incomplete",
        ] {
            assert!(gap(&gap_event(reason)).is_none(), "{reason}");
        }
        let artifact = json!({"session_id":"1"});
        let gaps = [
            gap(&gap_event("native_js_dispatch_budget_incomplete")).unwrap(),
            gap(&gap_event("native_js_dispatch_budget_incomplete")).unwrap(),
        ];
        let omission = gap_omission(&artifact, &gaps).unwrap();
        assert_eq!(omission["reason"], "native-js-dispatch-incomplete");
        assert!(
            omission["detail"]
                .as_str()
                .unwrap()
                .contains("native_js_dispatch_budget_incomplete x2")
        );
        assert!(gap_omission(&json!({"session_id":"2"}), &gaps).is_none());
    }
}
