//! Nested guests: an inner interpreter linked to the outer handler that
//! drove it. Native guest activations link through a named or sequence-ordered
//! parent dispatch at another site and buffer; native JavaScript activations
//! link through a parent that dispatched first at another interpreter site.
use super::{
    Derived, Inputs, MAX_LISTED_EVENTS, interpreter,
    javascript::{javascript_handler, javascript_site_json, native_js_site},
    plural,
};
use crate::vm::dispatch_shape::Role;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

fn sequence(reference: &Value) -> Option<u64> {
    reference["sequence_number"].as_str()?.parse().ok()
}

fn buffer(row: &Value) -> (Value, Value, Value) {
    (
        row["memory_index"].clone(),
        row["memory_base"].clone(),
        row["memory_length"].clone(),
    )
}

type Identity = (String, u64, u64);

/// The retained renderer sequence numbers of each session and process, so a
/// contiguous window costs two binary searches however long it is. Producers
/// before 2.21.0 checked windows of at most 4096 and 65536 lookups in all,
/// and called a longer window `nearest-retained`.
struct Sequences {
    present: HashMap<(String, u64), Vec<u64>>,
    breaking: HashMap<(String, u64), Vec<u64>>,
}

impl Sequences {
    /// `breaking` names the event types that end a contiguous window.
    fn new(index: &HashMap<Identity, &Value>, breaking: &[&str]) -> Self {
        let mut present = HashMap::<_, Vec<u64>>::new();
        let mut ends = HashMap::<_, Vec<u64>>::new();
        for ((session, process, seq), event) in index {
            let key = (session.clone(), *process);
            if event["type"]
                .as_str()
                .is_some_and(|kind| breaking.contains(&kind))
            {
                ends.entry(key.clone()).or_default().push(*seq);
            }
            present.entry(key).or_default().push(*seq);
        }
        for list in present.values_mut().chain(ends.values_mut()) {
            list.sort_unstable();
        }
        Self {
            present,
            breaking: ends,
        }
    }

    /// Every sequence number strictly between `start` and `end` is retained
    /// and none of those events ends the window.
    fn contiguous(&self, session: &str, process: u64, start: u64, end: u64) -> bool {
        let key = (session.to_owned(), process);
        let within = |list: Option<&Vec<u64>>| {
            list.map_or(0, |list| {
                list.partition_point(|seq| *seq < end) - list.partition_point(|seq| *seq <= start)
            }) as u64
        };
        within(self.present.get(&key)) == end - start - 1 && within(self.breaking.get(&key)) == 0
    }
}

/// The row with the greatest sequence number below `before`, the last such
/// row when several share it, in rows sorted by sequence.
fn last_before<'r>(sorted: &[&'r Value], before: u64) -> Option<&'r Value> {
    let end = sorted.partition_point(|row| sequence(&row["event"]).is_none_or(|seq| seq < before));
    let row = *sorted.get(end.checked_sub(1)?)?;
    sequence(&row["event"]).is_some().then_some(row)
}

fn identity(reference: &Value) -> Option<Identity> {
    Some((
        reference["session_id"].as_str()?.to_owned(),
        reference["process_id"].as_u64()?,
        sequence(reference)?,
    ))
}

/// A guest activation that names a parent invocation, runs at another
/// dispatch site and reads another guest buffer is an inner interpreter driven
/// by the parent's handler. Same-site children are reentrant activations of
/// one dispatcher and are not nested guests. A version 2 or 3 marker names the
/// driving dispatch exactly; version 1 evidence and parents whose dispatch the
/// renderer could not resolve fall back to sequence order.
pub(super) fn nested(inputs: &Inputs<'_>, derived: &mut Derived) {
    if !inputs.guest.iter().any(|row| {
        row["parent_invocation_id"]
            .as_str()
            .is_some_and(|id| id != "0")
    }) {
        return;
    }
    let mut order = Vec::<&str>::new();
    let mut groups = HashMap::<&str, Vec<&Value>>::new();
    for row in inputs.guest {
        let Some(id) = row["invocation_id"].as_str() else {
            continue;
        };
        groups
            .entry(id)
            .or_insert_with(|| {
                order.push(id);
                Vec::new()
            })
            .push(row);
    }
    let index = inputs
        .events
        .iter()
        .filter_map(|event| {
            let reference = json!({"session_id":event["session_id"],"process_id":event["process_id"],"sequence_number":event["sequence_number"]});
            identity(&reference).map(|key| (key, event))
        })
        .collect::<HashMap<_, _>>();
    let sequences = Sequences::new(&index, &["gap", "wasm_guest_dispatch"]);
    let by_sequence = groups
        .iter()
        .map(|(id, rows)| {
            let mut sorted = rows.clone();
            sorted.sort_by_key(|row| sequence(&row["event"]));
            (*id, sorted)
        })
        .collect::<HashMap<_, _>>();
    let site = |row: &Value| {
        (
            row["function_index"].clone(),
            row["module_byte_offset"].clone(),
        )
    };
    let mut unproven = 0u64;
    for id in order {
        let rows = &groups[id];
        let first = rows[0];
        let Some(parent) = first["parent_invocation_id"]
            .as_str()
            .filter(|id| *id != "0")
        else {
            continue;
        };
        let Some(parents) = groups.get(parent) else {
            unproven += 1;
            continue;
        };
        if site(parents[0]) == site(first) {
            continue;
        }
        let linked = (|| {
            let child_marker = &first["invocation_event"];
            let parent_marker = &parents[0]["invocation_event"];
            let (child_key, parent_key) = (identity(child_marker)?, identity(parent_marker)?);
            if parents[0]["instance_id"] != first["instance_id"]
                || child_key.0 != parent_key.0
                || child_key.1 != parent_key.1
                || parent_key.2 >= child_key.2
                || index.get(&child_key)?["thread_id"] != index.get(&parent_key)?["thread_id"]
                || !interpreter(inputs.roles, first["module_byte_offset"].as_u64()?)
                || !interpreter(inputs.roles, parents[0]["module_byte_offset"].as_u64()?)
            {
                return None;
            }
            // The parent's handler running when the child activation began: its
            // last retained dispatch before the child's marker. An exact name
            // must be that dispatch; a lost or contradicted one stays unproven
            // rather than falling back to the sequence-order guess.
            let outer = last_before(&by_sequence[parent], child_key.2)?;
            let exact = super::super::native_guest::exact_parent_dispatch(index.get(&child_key)?);
            if exact.is_some_and(|seq| sequence(&outer["event"]) != Some(seq)) {
                return None;
            }
            if buffer(outer) == buffer(first) {
                return None;
            }
            let start = sequence(&outer["event"])?;
            let basis = if exact.is_some() {
                "exact-parent-dispatch"
            } else if sequences.contiguous(&child_key.0, child_key.1, start, child_key.2) {
                "contiguous-sequence"
            } else {
                "nearest-retained"
            };
            let mut opcodes = BTreeMap::<u64, u64>::new();
            for row in rows {
                if let Some(opcode) = row["opcode"].as_u64() {
                    *opcodes.entry(opcode).or_default() += 1;
                }
            }
            let side = |row: &Value, invocation: &str| {
                json!({
                    "invocation_id": invocation,
                    "invocation_event": row["invocation_event"],
                    "function_index": row["function_index"],
                    "module_byte_offset": row["module_byte_offset"],
                    "memory_index": row["memory_index"],
                    "memory_base": row["memory_base"],
                    "memory_length": row["memory_length"],
                    "bytecode_artifact_id": row["bytecode_artifact_id"],
                })
            };
            let mut outer_side = side(outer, parent);
            for key in [
                "selector",
                "opcode",
                "selected_arm",
                "is_default",
                "instruction_pointer",
            ] {
                outer_side[key] = outer[key].clone();
            }
            outer_side["dispatch_event"] = outer["event"].clone();
            outer_side["basis"] = json!(basis);
            let mut inner = side(first, id);
            inner["sample_count"] = json!(rows.len());
            inner["events"] = json!(
                rows.iter()
                    .take(MAX_LISTED_EVENTS)
                    .map(|row| row["event"].clone())
                    .collect::<Vec<_>>()
            );
            inner["observed_opcodes"] = json!(
                opcodes
                    .iter()
                    .map(|(opcode, count)| json!({"opcode":opcode,"sample_count":count}))
                    .collect::<Vec<_>>()
            );
            inner["omitted_opcode_count"] = json!(0);
            Some(json!({
                "confidence": "observed",
                "instance_id": first["instance_id"],
                "outer": outer_side,
                "inner": inner,
            }))
        })();
        match linked {
            Some(row) => derived.nested.push(row),
            None => unproven += 1,
        }
    }
    if unproven > 0 {
        derived.omissions.push(json!({"reason":"nested-guest-unproven","detail":format!(
            "{} a parent invocation but cannot be linked as a nested guest: a retained parent, outer dispatch, shared thread and instance, interpreter-candidate sites or a distinct guest buffer is missing.",
            plural(unproven, "guest activation names", "guest activations name")
        )}));
    }
}

/// (session, process, thread, context, activation) of a native JavaScript row.
/// Activation IDs restart in each isolate, and a thread ID is used again after
/// a worker ends, so the context keeps two workers apart.
type Activation = (String, u64, u64, String, u64);

fn activation(row: &Value, id: u64) -> Option<Activation> {
    Some((
        row["event"]["session_id"].as_str()?.to_owned(),
        row["event"]["process_id"].as_u64()?,
        row["thread_id"].as_u64()?,
        row["context_id"].as_str()?.to_owned(),
        id,
    ))
}

/// A native JavaScript activation whose first dispatch named a parent
/// activation is an inner interpreter when the parent dispatched first at
/// another interpreter-candidate site and neither site is a threaded cycle,
/// whose handler-to-handler calls are the same guest rather than a nested one.
/// The parent is a call-stack relation at the child's first dispatch.
///
/// A dispatch recorded where the handler is called is the one running when the
/// child began. A read that picks a handler is not: the call comes later, after
/// other calls, or never. Once a parent has such a record, which of its
/// handlers drove the child is unknown, and the child stays unproven.
pub(super) fn javascript_nested(inputs: &Inputs<'_>, derived: &mut Derived) {
    if !inputs
        .javascript
        .iter()
        .any(|row| row["parent_activation_id"].is_u64())
    {
        return;
    }
    let mut order = Vec::<Activation>::new();
    let mut groups = HashMap::<Activation, Vec<&Value>>::new();
    for row in inputs.javascript {
        let Some(key) = row["activation_id"]
            .as_u64()
            .and_then(|id| activation(row, id))
        else {
            continue;
        };
        groups
            .entry(key.clone())
            .or_insert_with(|| {
                order.push(key);
                Vec::new()
            })
            .push(row);
    }
    for rows in groups.values_mut() {
        rows.sort_by_key(|row| sequence(&row["event"]));
    }
    let first_reads = groups
        .iter()
        .filter_map(|(key, rows)| {
            let read = rows.iter().find(|row| row["shape"] == "indexed-read")?;
            Some((key, sequence(&read["event"])?))
        })
        .collect::<HashMap<_, _>>();
    let index = inputs
        .events
        .iter()
        .filter_map(|event| {
            let reference = json!({"session_id":event["session_id"],"process_id":event["process_id"],"sequence_number":event["sequence_number"]});
            identity(&reference).map(|key| (key, event))
        })
        .collect::<HashMap<_, _>>();
    let sequences = Sequences::new(&index, &["gap", "js_dispatch_observation"]);
    let mut picked = 0u64;
    let mut unproven = 0u64;
    for key in &order {
        let rows = &groups[key];
        let first = rows[0];
        let Some(parent) = first["parent_activation_id"].as_u64() else {
            continue;
        };
        let linked = (|| {
            let parent_key = activation(first, parent)?;
            let parents = groups.get(&parent_key)?;
            let child_key = identity(&first["event"])?;
            let child_site = native_js_site(inputs.roles, first)?;
            // The parent's dispatch running when the child activation began.
            let outer = last_before(parents, child_key.2)?;
            let outer_site = native_js_site(inputs.roles, outer)?;
            if std::ptr::eq(outer_site, child_site) {
                // A reentrant activation of one dispatcher, not a nested guest.
                // In a self call every handler that returns the next one is an
                // activation of the same site.
                return Some(None);
            }
            if [outer_site, child_site].iter().any(|site| {
                site.role != Role::InterpreterCandidate
                    || site.kind == crate::vm::dispatch_shape::Kind::Threaded
            }) {
                return None;
            }
            if first_reads
                .get(&parent_key)
                .is_some_and(|read| *read < child_key.2)
            {
                picked += 1;
                return Some(None);
            }
            let start = sequence(&outer["event"])?;
            let contiguous = sequences.contiguous(&child_key.0, child_key.1, start, child_key.2);
            let mut opcodes = BTreeMap::<u64, u64>::new();
            for row in rows {
                if let Some(opcode) = row["selector"].as_u64() {
                    *opcodes.entry(opcode).or_default() += 1;
                }
            }
            let (handler, _) = if outer["selector"].is_u64() {
                javascript_handler(outer)
            } else {
                (Value::Null, 0)
            };
            Some(Some(json!({
                "confidence": "observed",
                "runtime": "javascript",
                "outer": {
                    "activation_id": parent,
                    "site": javascript_site_json(outer_site, outer),
                    "dispatch_event": outer["event"],
                    "selector": outer["selector"],
                    "selector_kind": outer["selector_kind"],
                    "handler": handler,
                    "basis": if contiguous { "contiguous-sequence" } else { "nearest-retained" },
                },
                "inner": {
                    "activation_id": first["activation_id"],
                    "site": javascript_site_json(child_site, first),
                    "first_event": first["event"],
                    "sample_count": rows.len(),
                    "events": rows.iter().take(MAX_LISTED_EVENTS).map(|row| row["event"].clone()).collect::<Vec<_>>(),
                    "observed_opcodes": opcodes.iter()
                        .map(|(opcode, count)| json!({"opcode":opcode,"sample_count":count})).collect::<Vec<_>>(),
                    "omitted_opcode_count": 0,
                },
            })))
        })();
        match linked {
            Some(None) => (),
            Some(Some(row)) => derived.nested.push(row),
            None => unproven += 1,
        }
    }
    if unproven > 0 {
        derived.omissions.push(json!({"reason":"nested-guest-unproven","detail":format!(
            "{} a parent activation but cannot be linked as a nested guest: a retained parent dispatch before it, interpreter-candidate sites or a site outside a threaded cycle is missing.",
            plural(unproven, "native JavaScript activation names", "native JavaScript activations name")
        )}));
    }
    if picked > 0 {
        derived.omissions.push(json!({"reason":"nested-guest-unproven","detail":format!(
            "{} a parent that picks its handlers before it calls them, so which one was running is unknown.",
            plural(picked, "native JavaScript activation names", "native JavaScript activations name")
        )}));
    }
}
