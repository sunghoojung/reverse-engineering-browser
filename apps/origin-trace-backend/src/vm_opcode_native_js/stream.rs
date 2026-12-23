//! The native JavaScript dispatch records of the store, by the script text
//! they name, and the rows one artifact of that text lists. Each context of a
//! text keeps its first records and a count per site and handler: whether a
//! record belongs to the text rests on its offsets alone, so a count is
//! accepted or rejected whole and memory follows the sites and the contexts,
//! not how often a site ran.
use super::super::{MAX_SAMPLES, facts::Again};
use super::{NEW_ACTIVATION, PARENT_TRUNCATED, PARENT_UNKNOWN, Payload, decode, source_key};
use crate::{
    error::Result,
    lone_surrogates,
    vm::identity::{IdSet, Identity, id, identity, reference},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) const KIND: &str = "js_dispatch_observation";

/// (session, SHA-256 of the text as UTF-16LE, its length) of one script text.
type Text = (u64, [u8; 32], u32);

/// The part of a record that decides whether it is one of a text, with the
/// context's creator, which the first accepted record names.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    anchor: u32,
    /// The handler's span, when it is a function of the same script.
    handler: Option<(u32, u32)>,
    owner: Option<u64>,
}

impl Place {
    fn of(payload: &Payload) -> Self {
        Self {
            anchor: payload.anchor,
            handler: payload
                .handler
                .filter(|handler| handler.0 == payload.script)
                .map(|handler| (handler.1, handler.2)),
            owner: payload.owner,
        }
    }
}

#[derive(Clone, Copy)]
struct Row {
    /// The record's line, which orders the rows of all contexts.
    line: u64,
    event: Identity,
    time: u64,
    thread: u64,
    payload: Payload,
}

/// One document's, worker's or worklet's records of one text.
struct Ran {
    realm: &'static str,
    context: u64,
    /// The first records, up to the number a workspace lists.
    first: Vec<Row>,
    /// How many records each place has, and the line of its first.
    places: HashMap<Place, (u64, u64)>,
}

/// Where a malformed record of a text could be counted: its session, its
/// frame, whether a worker or worklet wrote it, and the digest it names.
type Malformed = (u64, Option<u64>, bool, [u8; 32]);

#[derive(Default)]
pub(crate) struct Stream {
    texts: HashMap<Text, Vec<Ran>>,
    malformed: HashMap<Malformed, u64>,
    records: u64,
    /// Every record's identity, for the windows between two of them.
    pub(in super::super) identities: IdSet,
}

fn row(event: &Value, line: u64) -> Option<(Text, u64, Row)> {
    let payload = decode(event)?;
    let event_id = identity(event)?;
    Some((
        (event_id.0, payload.sha256, payload.length),
        id(&event["frame_id"])?,
        Row {
            line,
            event: event_id,
            time: id(&event["monotonic_time_ns"])?,
            thread: event["thread_id"].as_u64()?,
            payload,
        },
    ))
}

impl Stream {
    pub(crate) fn fold(&mut self, event: &Value, identity: Identity, line: u64) {
        self.records += 1;
        self.identities.insert(identity);
        let Some((text, context, row)) = row(event, line) else {
            // A malformed record is counted where its key names a text. As for
            // a valid one, a worker's or worklet's need not have the text's
            // frame: version 4 says which realm wrote it.
            let bytes = hex::decode(event["payload"].as_str().unwrap_or("")).unwrap_or_default();
            let worker = bytes.get(..2) == Some(&[4, 0]) && bytes.get(88).is_some_and(|&b| b != 1);
            if let (Some(session), Some(sha256)) = (
                id(&event["session_id"]),
                bytes
                    .get(48..80)
                    .and_then(|digest| <[u8; 32]>::try_from(digest).ok()),
            ) {
                *self
                    .malformed
                    .entry((session, id(&event["frame_id"]), worker, sha256))
                    .or_default() += 1;
            }
            return;
        };
        let contexts = self.texts.entry(text).or_default();
        let realm = row.payload.realm;
        let at = contexts
            .iter()
            .position(|ran| ran.context == context && ran.realm == realm)
            .unwrap_or_else(|| {
                contexts.push(Ran {
                    realm,
                    context,
                    first: Vec::new(),
                    places: HashMap::new(),
                });
                contexts.len() - 1
            });
        let ran = &mut contexts[at];
        ran.places
            .entry(Place::of(&row.payload))
            .or_insert((0, line))
            .0 += 1;
        if ran.first.len() < MAX_SAMPLES {
            ran.first.push(row);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.records == 0
    }

    /// Valid records whose script text no analyzed artifact has. `sources` has
    /// (session, frame, digest, length) of every analyzed text: a document's
    /// record is looked for in its frame, a worker's under no frame.
    pub(crate) fn unmatched(&self, sources: &BTreeSet<Source>) -> u64 {
        self.texts
            .iter()
            .flat_map(|(&(session, sha256, length), contexts)| {
                contexts.iter().filter(move |ran| {
                    let frame = (ran.realm == "document").then_some(ran.context);
                    !sources.contains(&(session, frame, sha256, length))
                })
            })
            .flat_map(|ran| ran.places.values())
            .map(|(count, _)| count)
            .sum()
    }
}

/// (session, frame, digest, length) of an analyzed script text. No frame
/// stands for the workers of the session, whose records need not share it.
pub(crate) type Source = (u64, Option<u64>, [u8; 32], u32);

#[derive(Default)]
pub(in super::super) struct Observations {
    pub rows: Vec<Value>,
    pub count: u64,
    /// Malformed records, and records of this text whose positions do not
    /// fall on its UTF-16 boundaries.
    pub invalid: u64,
    /// Every context the accepted records ran in, first seen first.
    pub contexts: Vec<Context>,
}

/// One document's, worker's or worklet's accepted records of this text.
pub(in super::super) struct Context {
    pub realm: &'static str,
    pub id: String,
    pub owner: Option<u64>,
    pub accepted: u64,
    pub retained: usize,
}

impl Observations {
    pub(in super::super) fn contexts_json(&self) -> Value {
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
    pub(in super::super) fn limit_omission(&self) -> Option<Value> {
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
pub(super) fn shares(accepted: &[u64], limit: usize) -> Vec<usize> {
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

/// Artifact byte offsets of the positions the records of one text name.
struct Offsets(HashMap<u32, usize>);

impl Offsets {
    fn new<'a>(text: &str, bom: usize, places: impl Iterator<Item = &'a Place>) -> Self {
        let positions = places
            .flat_map(|place| {
                let (start, end) = place.handler.unwrap_or((place.anchor, place.anchor));
                [place.anchor, start, end]
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let offsets = super::utf8_offsets(text, bom, &positions);
        Self(
            positions
                .into_iter()
                .zip(offsets)
                .filter_map(|(position, offset)| Some((position, offset?)))
                .collect(),
        )
    }

    fn admits(&self, place: &Place) -> bool {
        self.0.contains_key(&place.anchor)
            && place
                .handler
                .is_none_or(|(start, end)| self.0.contains_key(&start) && self.0.contains_key(&end))
    }

    fn value(&self, row: &Row, context: u64) -> Value {
        let payload = &row.payload;
        let handler = payload.handler.map_or(Value::Null, |(script, from, to)| {
            let span = (script == payload.script).then(|| (self.0[&from], self.0[&to]));
            json!({"script_id":script,"start":from,"end":to,
                "byte_offset":span.map(|(start, _)| start),
                "byte_size":span.map(|(start, end)| end - start)})
        });
        json!({
            "event": reference(row.event),
            "monotonic_time_ns": row.time.to_string(),
            "thread_id": row.thread,
            "realm": payload.realm,
            "context_id": context.to_string(),
            "owner_context_id": payload.owner.map(|owner| owner.to_string()),
            "shape": payload.shape,
            "site_slot": payload.slot,
            "script_id": payload.script,
            "anchor_offset": self.0[&payload.anchor],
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
        })
    }
}

/// Records of this artifact's text in its session: a document's only in the
/// artifact's frame, a worker's or worklet's wherever the text was captured.
/// The artifact of a worker's text can carry the page's frame, the worker's
/// context or no frame, so its frame cannot be asked for. Records of other text belong to
/// other artifacts and are not counted here.
pub(in super::super) fn collect(
    artifact: &Value,
    bytes: &[u8],
    stream: &Stream,
    again: &Again,
) -> Result<Observations> {
    let mut output = Observations::default();
    if artifact["kind"] != "javascript" || stream.is_empty() {
        return Ok(output);
    }
    let (Some(session), Some(key)) = (id(&artifact["session_id"]), source_key(bytes)) else {
        return Ok(output);
    };
    let frame = id(&artifact["frame_id"]);
    output.invalid = stream
        .malformed
        .iter()
        .filter(|((other, context, worker, sha256), _)| {
            *other == session && *sha256 == key.sha256 && (*worker || *context == frame)
        })
        .map(|(_, count)| count)
        .sum();
    let text_key = (session, key.sha256, key.length);
    let ran = stream
        .texts
        .get(&text_key)
        .into_iter()
        .flatten()
        .filter(|ran| ran.realm != "document" || Some(ran.context) == frame)
        .collect::<Vec<_>>();
    if ran.is_empty() {
        return Ok(output);
    }
    let text = lone_surrogates::text(bytes).expect("source_key checked").0;
    let offsets = Offsets::new(&text, key.bom, ran.iter().flat_map(|ran| ran.places.keys()));
    // The contexts in the order of their first accepted record, which also
    // names the context's creator.
    let mut contexts = Vec::new();
    for ran in ran {
        let mut accepted = 0;
        let mut first = None::<(u64, Option<u64>)>;
        for (place, &(count, line)) in &ran.places {
            if !offsets.admits(place) {
                output.invalid += count;
                continue;
            }
            accepted += count;
            if first.is_none_or(|(earliest, _)| line < earliest) {
                first = Some((line, place.owner));
            }
        }
        if let Some((line, owner)) = first {
            contexts.push((line, owner, accepted, ran));
        }
    }
    contexts.sort_unstable_by_key(|(line, ..)| *line);
    let counts = contexts.iter().map(|(_, _, accepted, _)| *accepted);
    let shares = shares(&counts.collect::<Vec<_>>(), MAX_SAMPLES);
    let mut rows = Vec::new();
    for ((_, owner, accepted, ran), share) in contexts.into_iter().zip(shares) {
        let mut kept = ran
            .first
            .iter()
            .filter(|row| offsets.admits(&Place::of(&row.payload)))
            .take(share)
            .copied()
            .collect::<Vec<_>>();
        // Refused records took places among the first that accepted ones after
        // them have. The store has those, so it is read for them.
        if kept.len() < share {
            kept = again.first(KIND, |event, line| {
                let (text, context, row) = row(event, line)?;
                (text == text_key
                    && context == ran.context
                    && row.payload.realm == ran.realm
                    && offsets.admits(&Place::of(&row.payload)))
                .then_some(row)
            })?;
            kept.truncate(share);
        }
        output.count += accepted;
        output.contexts.push(Context {
            realm: ran.realm,
            id: ran.context.to_string(),
            owner,
            accepted,
            retained: kept.len(),
        });
        rows.extend(kept.into_iter().map(|row| (row, ran.context)));
    }
    rows.sort_unstable_by_key(|(row, _)| row.line);
    output.rows = rows
        .iter()
        .map(|(row, context)| offsets.value(row, *context))
        .collect();
    Ok(output)
}

/// Renderer losses named by `native_js_dispatch_*` gaps, by session and
/// reason.
#[derive(Default)]
pub(crate) struct Gaps(BTreeMap<String, BTreeMap<String, u64>>);

impl Gaps {
    pub(crate) fn add(&mut self, gap: super::Gap) {
        *self
            .0
            .entry(gap.session_id)
            .or_default()
            .entry(gap.reason)
            .or_default() += 1;
    }

    /// The workspace omission for this session's native JavaScript losses.
    pub(in super::super) fn omission(&self, artifact: &Value) -> Option<Value> {
        let reasons = self.0.get(artifact["session_id"].as_str()?)?;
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
}
