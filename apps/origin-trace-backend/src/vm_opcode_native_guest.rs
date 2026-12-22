//! Actual native runtime values, interpreted by a retained, digest-bound adapter.
//! A caller's adapter is not proof of a recovered instruction set.
use super::{native_module::Module, snapshots::SnapshotArtifacts};
use crate::{
    evidence,
    vm::identity::{IdSet, Identity, Place, id, place, reference},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};
use wasmparser::ValType;

// Match kNativeGuestAdapterLimit and kNativeGuestSnapshotLimit in
// components/reverse_engineering_browser/common/native_wasm_guest.h.
const MAX_ADAPTER_BYTES: usize = 8192;
const MAX_SNAPSHOT_BYTES: usize = 65536;
// Match kNativeGuestSiteLimit: dispatch sites one adapter recipe configures.
const MAX_SITES: usize = 8;
// The browser parses a recipe with Chromium's JSON reader, whose integers
// are 32-bit signed; that is the only bound on a shared sample budget.
const SAMPLE_LIMIT_MAX: u64 = i32::MAX as u64;
#[derive(Default)]
pub(super) struct Samples {
    pub rows: Vec<Value>,
    pub count: u64,
    pub invalid: u64,
    /// Samples for a module whose section structure did not decode.
    pub undecodable: u64,
}
/// A valid invocation marker.
struct Marker {
    place: Place,
    artifact: u64,
    thread: u64,
    time: u64,
    /// The marker names no parent event.
    root: bool,
    payload: [u8; 128],
}
/// A dispatch record whose own fields are valid. Whether it is accepted rests
/// on its marker, adapter and snapshot, so each is kept, without its envelope.
struct Dispatch {
    place: Place,
    event: Identity,
    parent: u64,
    thread: u64,
    time: u64,
    payload: [u8; 128],
}
#[derive(Default)]
struct Named {
    /// Records of the artifact that are invalid by themselves.
    malformed: u64,
    dispatches: Vec<Dispatch>,
}
/// Every guest record of the store: markers by identity, dispatches by the
/// module they name.
#[derive(Default)]
pub(crate) struct Stream {
    markers: HashMap<Identity, Marker>,
    modules: HashMap<u64, Named>,
    /// Every dispatch record's identity, for the windows between two of them.
    pub(super) identities: IdSet,
}
impl Stream {
    pub(crate) fn fold(&mut self, event: &Value, identity: Identity) {
        if event["type"] == "wasm_guest_invocation" {
            if let Some(marker) = marker(event) {
                self.markers.insert(identity, marker);
            }
            return;
        }
        self.identities.insert(identity);
        let Some(artifact) = id(&event["artifact_id"]) else {
            return;
        };
        let named = self.modules.entry(artifact).or_default();
        match dispatch(event, identity) {
            Some(dispatch) => named.dispatches.push(dispatch),
            None => named.malformed += 1,
        }
    }
    /// The thread of an invocation marker.
    pub(super) fn thread(&self, marker: Identity) -> Option<u64> {
        self.markers.get(&marker).map(|marker| marker.thread)
    }
    /// The renderer sequence number of the parent dispatch that a version 2
    /// invocation marker names exactly; `None` when it names no exact dispatch.
    pub(super) fn exact_parent_dispatch(&self, marker: Identity) -> Option<u64> {
        Some(le64(&self.markers.get(&marker)?.payload, 72)).filter(|seq| *seq != 0)
    }
}
fn marker(event: &Value) -> Option<Marker> {
    Some(Marker {
        payload: invocation_payload(event)?.try_into().ok()?,
        place: place(event)?,
        artifact: id(&event["artifact_id"])?,
        thread: event["thread_id"].as_u64()?,
        time: id(&event["monotonic_time_ns"])?,
        root: event["parent_event_id"] == "0",
    })
}
fn dispatch(event: &Value, identity: Identity) -> Option<Dispatch> {
    let p = payload(event, "wasm_guest_dispatch", &[1])?;
    let length = le32(&p, 72);
    if le64(&p, 24) == 0
        || le64(&p, 32) == 0
        || u64::from(le32(&p, 20)) >= SAMPLE_LIMIT_MAX
        || length == 0
        || length as usize > MAX_SNAPSHOT_BYTES
        || le64(&p, 64).checked_add(length as u64).is_none()
    {
        return None;
    }
    Some(Dispatch {
        place: place(event)?,
        event: identity,
        parent: id(&event["parent_event_id"])?,
        thread: event["thread_id"].as_u64()?,
        time: id(&event["monotonic_time_ns"])?,
        payload: p.try_into().ok()?,
    })
}
/// Per-workspace caches. Adapter recipes are keyed by adapter artifact id and
/// hold only checks that do not depend on the sampled event.
struct ModuleFacts {
    binding: Option<crate::native_guest_binding::VerifiedGuestBinding>,
    adapters: BTreeMap<String, Option<Value>>,
}
fn exact(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.len() == keys.len() && keys.iter().all(|k| m.contains_key(*k)))
}
fn decimal(v: &Value) -> Option<u64> {
    if !evidence::canonical(v, 64, false) {
        return None;
    }
    v.as_str()?.parse().ok()
}
fn signed(v: &Value) -> Option<i64> {
    let s = v.as_str()?;
    let n = s.parse::<i64>().ok()?;
    (n.to_string() == s).then_some(n)
}
fn uint(v: &Value) -> Option<u32> {
    let n = v.as_u64()?;
    (n <= i32::MAX as u64).then_some(n as u32)
}
fn le32(p: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(p[n..n + 4].try_into().expect("fixed payload"))
}
fn le64(p: &[u8], n: usize) -> u64 {
    u64::from_le_bytes(p[n..n + 8].try_into().expect("fixed payload"))
}
fn scope(a: &Value, b: &Value) -> bool {
    ["session_id", "navigation_id", "frame_id"]
        .iter()
        .all(|k| a[*k] == b[*k])
}
fn payload(event: &Value, kind: &str, versions: &[u8]) -> Option<Vec<u8>> {
    if event["protocol_version"] != 3
        || event["payload_size"] != 128
        || event["payload_encoding"] != "hex"
        || event["payload_truncated"] != false
        || event["flags"] != 0
        || event.get("dispatch_provenance").is_some()
        || !["monotonic_time_ns", "artifact_id", "frame_id"]
            .iter()
            .all(|k| evidence::canonical(&event[*k], 64, true))
        || event["thread_id"]
            .as_u64()
            .is_none_or(|n| n == 0 || n > u32::MAX as u64)
    {
        return None;
    }
    super::event_payload_versions(event, kind, versions)
}
/// An invocation marker's payload. Version 2 names the exact parent dispatch
/// at bytes 72..80, version 3 the adapter site at bytes 80..84 and version 4
/// the JavaScript invocation context at bytes 84..92; earlier versions
/// reserved those bytes, so their parent dispatch is zero, their site is 0 and
/// their context is not observed. A parent dispatch names its activation and
/// precedes the marker.
fn invocation_payload(marker: &Value) -> Option<Vec<u8>> {
    let m = payload(marker, "wasm_guest_invocation", &[1, 2, 3, 4])?;
    let dispatch = le64(&m, 72);
    let reserved = match m[0] {
        1 => 72,
        2 => 80,
        3 => 84,
        _ => 92,
    };
    (m[reserved..].iter().all(|b| *b == 0)
        && (m[0] < 4 || crate::js_invocation::wasm_context(&m, 4, 84).is_some())
        && (le32(&m, 80) as usize) < MAX_SITES
        && (dispatch == 0
            || (le64(&m, 64) != 0 && dispatch < decimal(&marker["sequence_number"])?)))
    .then_some(m)
}
/// The configured adapter site an admitted invocation payload names.
fn site_index(m: &[u8]) -> usize {
    le32(m, 80) as usize
}
fn child<'a>(
    artifacts: &'a SnapshotArtifacts,
    id: u64,
    module: &Value,
    kind: &str,
) -> Option<&'a Value> {
    let a = artifacts.only(id).filter(|_| id != 0)?;
    (a["kind"] == kind
        && a["parent_artifact_id"] == module["artifact_id"]
        && scope(a, module)
        && a["capture_origin"] == "native_wasm_guest"
        && evidence::canonical(&a["execution_context_id"], 64, true)
        && a["execution_context_id"] == module["execution_context_id"]
        && evidence::canonical(&a["creator_event_id"], 64, true))
    .then_some(a)
}
fn local_kind(locals: &[ValType], index: &Value, kind: &Value) -> bool {
    let expected = match kind.as_str() {
        Some("i32") => ValType::I32,
        Some("i64") => ValType::I64,
        _ => return false,
    };
    uint(index)
        .and_then(|n| locals.get(n as usize))
        .is_some_and(|v| *v == expected)
}
fn source(v: &Value, actual: u64, locals: &[ValType]) -> bool {
    match v["kind"].as_str() {
        Some("constant") => exact(v, &["kind", "value"]) && decimal(&v["value"]) == Some(actual),
        Some("local") => {
            exact(v, &["kind", "local_index", "value_type"])
                && local_kind(locals, &v["local_index"], &v["value_type"])
                && (v["value_type"] != "i32" || actual <= u32::MAX as u64)
        }
        Some("memory-chain") => {
            exact(
                v,
                &[
                    "kind",
                    "local_index",
                    "value_type",
                    "memory_index",
                    "offsets",
                ],
            ) && v["value_type"] == "i32"
                && local_kind(locals, &v["local_index"], &v["value_type"])
                && uint(&v["memory_index"]).is_some()
                && v["offsets"].as_array().is_some_and(|a| {
                    !a.is_empty() && a.len() <= 3 && a.iter().all(|n| uint(n).is_some())
                })
                && actual <= u32::MAX as u64
        }
        _ => false,
    }
}
/// Event-independent adapter checks, run once per adapter artifact.
fn adapter_recipe<'c>(
    root: &Path,
    adapter: &Value,
    module: &Value,
    wasm: &mut Module<'_>,
    cache: &'c mut BTreeMap<String, Option<Value>>,
) -> Option<&'c Value> {
    let key = adapter["artifact_id"].as_str()?;
    if !cache.contains_key(key) {
        let recipe = read_recipe(root, adapter, module, wasm);
        cache.insert(key.to_owned(), recipe);
    }
    cache.get(key)?.as_ref()
}
/// One site's interpretation keys. Version 1 carries them at the top level of
/// the recipe; version 2 carries them in each of 1 to 8 sites.
const SITE_KEYS: [&str; 6] = [
    "function_index",
    "dispatch_module_offset",
    "pc",
    "bytecode",
    "opcode",
    "import_call_offsets",
];
/// Reads a retained adapter as `{sample_limit, sites}`. A version 1 recipe is
/// one site. Version 2 sites name distinct dispatcher functions in strictly
/// increasing order and share the one sample limit.
fn read_recipe(
    root: &Path,
    adapter: &Value,
    module: &Value,
    wasm: &mut Module<'_>,
) -> Option<Value> {
    let adapter_bytes = evidence::content(root, adapter, MAX_ADAPTER_BYTES).ok()?;
    let recipe: Value = serde_json::from_slice(&adapter_bytes).ok()?;
    // Exact canonical bytes reject duplicate keys and alternate JSON spellings.
    if crate::vm::canonical(&recipe).ok()? != adapter_bytes {
        return None;
    }
    let sites = match recipe["version"].as_u64() {
        Some(1) => {
            let mut keys = vec!["version", "sample_limit", "module_sha256"];
            keys.extend(SITE_KEYS);
            if !exact(&recipe, &keys) {
                return None;
            }
            vec![
                SITE_KEYS
                    .iter()
                    .map(|key| ((*key).to_owned(), recipe[*key].clone()))
                    .collect::<serde_json::Map<_, _>>()
                    .into(),
            ]
        }
        Some(2) => {
            if !exact(
                &recipe,
                &["version", "sample_limit", "module_sha256", "sites"],
            ) {
                return None;
            }
            recipe["sites"].as_array()?.clone()
        }
        _ => return None,
    };
    if sites.is_empty()
        || sites.len() > MAX_SITES
        || recipe["sample_limit"]
            .as_u64()
            .is_none_or(|n| n == 0 || n > SAMPLE_LIMIT_MAX)
        || recipe["module_sha256"] != module["sha256"]
    {
        return None;
    }
    let mut previous_function = None;
    for site in &sites {
        let function = uint(&site["function_index"])?;
        if !exact(site, &SITE_KEYS)
            || previous_function.is_some_and(|before| function <= before)
            || uint(&site["dispatch_module_offset"]).is_none()
        {
            return None;
        }
        previous_function = Some(function);
        // The native parser requires strictly increasing offsets of actual
        // direct calls to imported functions.
        let offsets = site["import_call_offsets"].as_array()?;
        if offsets.len() > 64 {
            return None;
        }
        let mut previous = None;
        for offset in offsets {
            let offset = uint(offset)?;
            if previous.is_some_and(|before| offset <= before)
                || !wasm
                    .function_at(offset)
                    .is_some_and(|facts| facts.import_calls.contains(&offset))
            {
                return None;
            }
            previous = Some(offset);
        }
    }
    Some(json!({"sample_limit":recipe["sample_limit"],"sites":sites}))
}
fn resolve(
    root: &Path,
    module: &Value,
    wasm: &mut Module<'_>,
    artifacts: &SnapshotArtifacts,
    event: &Dispatch,
    markers: &HashMap<Identity, Marker>,
    facts: &mut ModuleFacts,
) -> Option<Value> {
    let p = &event.payload;
    if Some(event.place) != place(module) {
        return None;
    }
    let function = le32(p, 4);
    let site = le32(p, 8);
    let selector = le32(p, 12);
    let count = le32(p, 16);
    let index = le32(p, 20);
    let instance = le64(p, 24);
    let invocation = le64(p, 32);
    let pc = le64(p, 40);
    let raw = le64(p, 48);
    let bytecode_id = le64(p, 56);
    let base = le64(p, 64);
    let length = le32(p, 72);
    let local = le32(p, 76);
    let adjustment = le64(p, 80) as i64;
    let memory = le32(p, 88);
    let opcode = le32(p, 92);
    let recipe_sha = hex::encode(&p[96..]);
    let (session, process, sequence) = event.event;
    let marker_event = (session, process, event.parent);
    let marker = markers.get(&marker_event)?;
    let m = &marker.payload;
    if marker.place != event.place
        || Some(marker.artifact) != id(&module["artifact_id"])
        || marker.thread != event.thread
        || !marker.root
        || le32(m, 4) != function
        || le64(m, 8) != instance
        || le64(m, 16) != invocation
        || le64(m, 64) == invocation
        || m[32..64] != p[96..]
        || event.parent >= sequence
        || marker.time > event.time
    {
        return None;
    }
    let adapter = child(artifacts, le64(m, 24), module, "wasm_guest_adapter")?;
    if adapter["sha256"] != recipe_sha {
        return None;
    }
    let recipe = adapter_recipe(root, adapter, module, wasm, &mut facts.adapters)?;
    // The marker names this activation's configured site; the dispatch must be
    // at exactly that site.
    let site_recipe = &recipe["sites"][site_index(m)];
    if uint(&site_recipe["function_index"]) != Some(function)
        || uint(&site_recipe["dispatch_module_offset"]) != Some(site)
    {
        return None;
    }
    // A cached adapter belongs to the first retained invocation that created it,
    // not whichever activation happens to use its bytes later. That activation
    // may be at any site of the recipe.
    let creator_event = id(&adapter["creator_event_id"])?;
    let creator = markers.get(&(session, process, creator_event))?;
    let creator_payload = &creator.payload;
    if creator.place != marker.place
        || creator.artifact != marker.artifact
        || !creator.root
        || uint(&recipe["sites"][site_index(creator_payload)]["function_index"])
            != Some(le32(creator_payload, 4))
        || le64(creator_payload, 8) == 0
        || le64(creator_payload, 16) == 0
        || le64(creator_payload, 64) == le64(creator_payload, 16)
        || le64(creator_payload, 24) != le64(m, 24)
        || creator_payload[32..64] != m[32..64]
        || creator_event > event.parent
        || creator.time > marker.time
    {
        return None;
    }
    if recipe["sample_limit"]
        .as_u64()
        .is_none_or(|n| u64::from(index) >= n)
    {
        return None;
    }
    let pc_recipe = &site_recipe["pc"];
    let byte_recipe = &site_recipe["bytecode"];
    let op_recipe = &site_recipe["opcode"];
    if !wasm.memory_supported(memory) {
        return None;
    }
    for source in [&byte_recipe["base"], &byte_recipe["length"]] {
        if source["kind"] == "memory-chain"
            && !wasm.memory_supported(uint(&source["memory_index"])?)
        {
            return None;
        }
    }
    let function_facts = wasm.function(function)?;
    if function_facts.br_tables.get(&site) != Some(&count) {
        return None;
    }
    let locals = function_facts.locals.as_deref()?;
    if !exact(
        pc_recipe,
        &[
            "local_index",
            "value_type",
            "adjustment",
            "subtract_memory_base",
        ],
    ) || uint(&pc_recipe["local_index"]) != Some(local)
        || !local_kind(locals, &pc_recipe["local_index"], &pc_recipe["value_type"])
        || signed(&pc_recipe["adjustment"]) != Some(adjustment)
        || (pc_recipe["value_type"] == "i32" && raw > u32::MAX as u64)
        || !exact(byte_recipe, &["memory_index", "base", "length"])
        || uint(&byte_recipe["memory_index"]) != Some(memory)
        || !source(&byte_recipe["base"], base, locals)
        || !source(&byte_recipe["length"], length as u64, locals)
        || !exact(op_recipe, &["width", "endian"])
    {
        return None;
    }
    let adjusted = if adjustment >= 0 {
        raw.checked_add(adjustment as u64)?
    } else {
        raw.checked_sub(adjustment.unsigned_abs())?
    };
    let resolved = if pc_recipe["subtract_memory_base"].as_bool()? {
        adjusted.checked_sub(base)?
    } else {
        adjusted
    };
    if resolved != pc {
        return None;
    }
    let import_sites = &site_recipe["import_call_offsets"];
    let width = uint(&op_recipe["width"])? as usize;
    if ![1, 2, 4].contains(&width) {
        return None;
    }
    let snapshot = child(artifacts, bytecode_id, module, "bytecode_buffer")?;
    if snapshot["byte_size"] != length as u64 || id(&snapshot["creator_event_id"]) != Some(sequence)
    {
        return None;
    }
    let captured = evidence::content(root, snapshot, MAX_SNAPSHOT_BYTES).ok()?;
    let start = usize::try_from(pc).ok()?;
    let opbytes = captured.get(start..start.checked_add(width)?)?;
    let observed = match op_recipe["endian"].as_str() {
        Some("little") => opbytes
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (*b as u32) << (i * 8)),
        Some("big") => opbytes.iter().fold(0u32, |n, b| (n << 8) | *b as u32),
        _ => return None,
    };
    if observed != opcode {
        return None;
    }
    let interpretation = facts
        .binding
        .filter(|b| {
            let chain = |v: &Value, offsets: &[u32]| {
                v["kind"] == "memory-chain"
                    && v["local_index"] == b.frame_local_index
                    && v["value_type"] == "i32"
                    && v["memory_index"] == b.memory_index
                    && v["offsets"] == json!(offsets)
            };
            b.module_sha256 == module["sha256"].as_str().unwrap_or("")
                && !b.adapter.is_empty()
                && b.function_index == function
                && b.dispatch_module_offset == site
                && b.table_count == count
                && b.pc_local_index == local
                && b.memory_index == memory
                && b.opcode_width as usize == width
                && adjustment == 0
                && pc_recipe["subtract_memory_base"] == true
                && pc_recipe["value_type"] == "i32"
                && op_recipe["endian"] == "little"
                && chain(&byte_recipe["base"], b.base_offsets)
                && chain(&byte_recipe["length"], b.length_offsets)
        })
        .map_or("explicit-adapter", |_| "verified-dataflow");
    if interpretation == "verified-dataflow" && selector != opcode {
        return None;
    }
    let mut row = json!({"event":reference(event.event),"monotonic_time_ns":event.time.to_string(),"invocation_event":reference(marker_event),"invocation_id":invocation.to_string(),"instance_id":instance.to_string(),"parent_invocation_id":le64(m,64).to_string(),"function_index":function,"module_byte_offset":site,"selector":selector,"table_count":count,"selected_arm":selector.min(count),"is_default":selector>=count,"sample_index":index,"instruction_pointer":pc,"instruction_pointer_units":"byte-offset","raw_pc_bits":raw.to_string(),"pc_local_index":local,"pc_adjustment":adjustment.to_string(),"pc_value_type":pc_recipe["value_type"],"pc_subtract_memory_base":pc_recipe["subtract_memory_base"],"memory_index":memory,"memory_base":base.to_string(),"memory_length":length,"opcode":opcode,"opcode_width":width,"opcode_endian":op_recipe["endian"],"adapter_artifact_id":adapter["artifact_id"],"adapter_sha256":recipe_sha,"bytecode_artifact_id":snapshot["artifact_id"],"bytecode_sha256":snapshot["sha256"],"interpretation":interpretation,"host_import_call_offsets":import_sites});
    // The JavaScript invocation the guest activation began in (marker v4).
    if m[0] >= 4 {
        let (state, id) = crate::js_invocation::wasm_context(m, 4, 84)?;
        if let Some(context) = crate::js_invocation::context_row(state, id) {
            row["js_invocation"] = context;
        }
    }
    Some(row)
}
pub(super) fn collect(
    root: &Path,
    module: &Value,
    bytes: &[u8],
    mut wasm: Option<&mut Module<'_>>,
    artifacts: &SnapshotArtifacts,
    stream: &Stream,
) -> Samples {
    let mut result = Samples::default();
    if module["kind"] != "wasm" {
        return result;
    }
    let Some(named) = id(&module["artifact_id"]).and_then(|id| stream.modules.get(&id)) else {
        return result;
    };
    // Without a module no record can be checked against its exact site.
    let Some(wasm) = wasm.as_deref_mut() else {
        result.undecodable = named.malformed + named.dispatches.len() as u64;
        return result;
    };
    result.invalid = named.malformed;
    let mut facts = ModuleFacts {
        // The QuickJS binding walk runs only when guest samples exist.
        binding: if named.dispatches.is_empty() {
            None
        } else {
            crate::native_guest_binding::verify(bytes)
        },
        adapters: BTreeMap::new(),
    };
    for event in &named.dispatches {
        if let Some(row) = resolve(
            root,
            module,
            wasm,
            artifacts,
            event,
            &stream.markers,
            &mut facts,
        ) {
            result.count += 1;
            if result.rows.len() < super::MAX_SAMPLES {
                result.rows.push(row);
            }
        } else {
            result.invalid += 1;
        }
    }
    result
}
impl Samples {
    pub fn attach(&self, handlers: &mut [Value]) {
        // Rows by dispatch offset and selector, none for the default arm.
        let mut counts = HashMap::<(u64, Option<u64>), u64>::new();
        for row in &self.rows {
            let Some(offset) = row["module_byte_offset"].as_u64() else {
                continue;
            };
            let arm = row["selector"]
                .as_u64()
                .filter(|_| row["is_default"] != true);
            *counts.entry((offset, arm)).or_default() += 1;
        }
        for handler in handlers {
            let Some(offset) = handler["source"]["byte_offset"].as_u64() else {
                continue;
            };
            let default = handler["opcode"].is_null()
                && handler["label"].as_str().is_some_and(|label| {
                    label.starts_with("br_table ") && label.ends_with("default")
                });
            let arm = handler["opcode"].as_u64();
            if (default || arm.is_some())
                && let Some(count) = counts.get(&(offset, arm))
            {
                handler["native_guest_sample_count"] = json!(count);
                handler["state"] = json!("observed");
            }
        }
    }
}

#[cfg(test)]
#[path = "vm_opcode_native_guest/tests.rs"]
mod tests;
