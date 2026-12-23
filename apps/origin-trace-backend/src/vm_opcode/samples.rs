//! Native dispatch samples and dispatch-budget gaps decoded from fixed
//! 128-byte VM payloads. A sample is kept only when its record matches the
//! interpreter artifact, and its PC units are instruction indexes only when an
//! exact typed owned-fixture marker vouches for them.
use super::{MAX_SAMPLES, event_payload_versions};
use crate::vm::identity::{Identity, Place, id, identity, place, reference};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

fn event_payload(event: &Value, kind: &str) -> Option<Vec<u8>> {
    event_payload_versions(event, kind, &[1])
}

/// The observations dispatch-budget gaps said were dropped, by interpreter
/// artifact and its place.
#[derive(Default)]
pub(crate) struct BudgetLosses(HashMap<(u64, Place), u64>);

impl BudgetLosses {
    pub(crate) fn add(&mut self, gap: &Value) {
        if let Some((artifact, dropped)) = dispatch_budget_loss(gap)
            && let Some(place) = place(gap)
        {
            let total = self.0.entry((artifact, place)).or_default();
            *total = total.saturating_add(dropped);
        }
    }

    pub(super) fn of(&self, artifact: &Value) -> u64 {
        id(&artifact["artifact_id"])
            .zip(place(artifact))
            .and_then(|key| self.0.get(&key))
            .copied()
            .unwrap_or(0)
    }
}

/// A vm gap names a dispatch-budget loss when its artifact id is the interpreter
/// and its payload is the decimal observation count. Queue-full gaps leave the
/// artifact id at zero and stay ordinary capture gaps.
fn dispatch_budget_loss(event: &Value) -> Option<(u64, u64)> {
    if event["category"] != "vm" || event["type"] != "gap" {
        return None;
    }
    let artifact = id(&event["artifact_id"]).filter(|id| *id != 0)?;
    let payload = hex::decode(event["payload"].as_str()?).ok()?;
    if payload.is_empty()
        || payload.len() > 20
        || payload[0] == b'0'
        || !payload.iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let dropped = std::str::from_utf8(&payload).ok()?.parse::<u64>().ok()?;
    if dropped == 0 {
        return None;
    }
    Some((artifact, dropped))
}

fn read_u64(payload: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        payload[offset..offset + 8]
            .try_into()
            .expect("fixed payload range"),
    )
}

fn read_u32(payload: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        payload[offset..offset + 4]
            .try_into()
            .expect("fixed payload range"),
    )
}

/// One dispatch sample or caller report whose record is valid by itself.
#[derive(Clone, Copy)]
struct Row {
    /// The record's line, which orders native samples and reports.
    line: u64,
    event: Identity,
    parent: Option<u64>,
    instruction_pointer: u32,
    opcode: u32,
    handler_index: u32,
    sample_index: u32,
    operand_count: u8,
    finding: u64,
    investigation: u64,
    bytecode: u64,
    /// The caller's statement in `Samples::provenances`.
    provenance: Option<usize>,
}

/// An exact typed owned-fixture marker, which declares what its samples'
/// program counter counts.
struct Marker {
    artifact: u64,
    place: Place,
    invocation: u64,
    finding: u64,
    investigation: u64,
    bytecode: u64,
}

/// The samples of one artifact at one place from one source: the native
/// sampler, or callers that reported on one module digest.
#[derive(Default)]
struct Source {
    /// The first records, up to the number a workspace lists.
    first: Vec<Row>,
    opcodes: BTreeMap<u32, u64>,
}

/// Every dispatch sample of the store. A count per opcode and the first rows
/// are what a workspace lists, so no other row is kept.
#[derive(Default)]
pub(crate) struct Samples {
    sources: HashMap<(u64, Place), BTreeMap<Option<String>, Source>>,
    provenances: Vec<Value>,
    markers: HashMap<Identity, Marker>,
}

/// The samples one artifact accepts.
#[derive(Default)]
pub(super) struct Accepted {
    pub rows: Vec<Value>,
    pub count: u64,
    pub opcodes: BTreeMap<u32, u64>,
    pub native: std::collections::BTreeSet<u32>,
    pub reported: u64,
}

impl Samples {
    pub(crate) fn fold(&mut self, event: &Value, line: u64) {
        if event["type"] == "vm_finding" {
            if let Some((identity, marker)) = marker(event) {
                self.markers.insert(identity, marker);
            }
            return;
        }
        let (Some(mut row), Some(artifact), Some(place)) =
            (row(event, line), id(&event["artifact_id"]), place(event))
        else {
            return;
        };
        let mut digest = None;
        if event["type"] == "vm_dispatch_report" {
            let provenance = &event["dispatch_provenance"];
            digest = provenance["source_artifact_sha256"]
                .as_str()
                .map(str::to_owned);
            row.provenance = Some(
                match self.provenances.iter().rposition(|p| p == provenance) {
                    Some(at) => at,
                    None => {
                        self.provenances.push(provenance.clone());
                        self.provenances.len() - 1
                    }
                },
            );
        }
        let source = self
            .sources
            .entry((artifact, place))
            .or_default()
            .entry(digest)
            .or_default();
        *source.opcodes.entry(row.opcode).or_default() += 1;
        if source.first.len() < MAX_SAMPLES {
            source.first.push(row);
        }
    }

    pub(super) fn accepted(&self, artifact: &Value) -> Accepted {
        let mut output = Accepted::default();
        let Some(sources) = id(&artifact["artifact_id"])
            .zip(place(artifact))
            .and_then(|key| self.sources.get(&key))
        else {
            return output;
        };
        let mut rows = Vec::<&Row>::new();
        for (digest, source) in sources {
            if digest.is_some() && digest.as_deref() != artifact["sha256"].as_str() {
                continue;
            }
            for (opcode, count) in &source.opcodes {
                *output.opcodes.entry(*opcode).or_default() += count;
                output.count += count;
                if digest.is_some() {
                    output.reported += count;
                } else {
                    output.native.insert(*opcode);
                }
            }
            rows.extend(&source.first);
        }
        rows.sort_unstable_by_key(|row| row.line);
        rows.truncate(MAX_SAMPLES);
        output.rows = rows
            .into_iter()
            .map(|row| self.value(row, artifact))
            .collect();
        output
    }

    fn value(&self, row: &Row, artifact: &Value) -> Value {
        let mut value = json!({
            "event":reference(row.event),
            "instruction_pointer":row.instruction_pointer, "instruction_pointer_units":"unknown",
            "opcode":row.opcode, "handler_index":row.handler_index, "sample_index":row.sample_index,
            "operand_count":row.operand_count, "finding_id":row.finding.to_string(),
            "investigation_id":row.investigation.to_string(), "interpreter_artifact_id":artifact["artifact_id"],
            "bytecode_artifact_id":row.bytecode.to_string(), "invocation_id":null, "invocation_event":null,
        });
        if let Some(provenance) = row.provenance {
            value["provenance"] = self.provenances[provenance].clone();
            return value;
        }
        let (session, process, sequence) = row.event;
        // A label alone, a nearby timestamp, or shared frame is insufficient.
        if let Some(parent) = row.parent.filter(|parent| *parent < sequence)
            && let Some(marker) = self.markers.get(&(session, process, parent))
            && Some(marker.artifact) == id(&artifact["artifact_id"])
            && Some(marker.place) == place(artifact)
            && row.bytecode != 0
            && marker.finding == row.finding
            && marker.investigation == row.investigation
            && marker.bytecode == row.bytecode
        {
            value["instruction_pointer_units"] = json!("instruction-index");
            value["invocation_id"] = json!(marker.invocation.to_string());
            value["invocation_event"] = reference((session, process, parent));
        }
        value
    }
}

fn row(event: &Value, line: u64) -> Option<Row> {
    let report = match event["type"].as_str()? {
        "vm_dispatch_report" => {
            crate::vm_dispatch_input::report_reference(event)?;
            true
        }
        "vm_dispatch_sample" if event.get("dispatch_provenance").is_none() => false,
        _ => return None,
    };
    let payload = event_payload(event, event["type"].as_str()?)?;
    let row = Row {
        line,
        event: identity(event)?,
        parent: id(&event["parent_event_id"]),
        instruction_pointer: read_u32(&payload, 4),
        opcode: read_u32(&payload, 8),
        handler_index: read_u32(&payload, 12),
        sample_index: read_u32(&payload, 16),
        operand_count: payload[57],
        finding: read_u64(&payload, 24),
        investigation: read_u64(&payload, 32),
        bytecode: read_u64(&payload, 48),
        provenance: None,
    };
    let interpreter = read_u64(&payload, 40);
    (payload[20..24].iter().all(|byte| *byte == 0)
        && row.finding != 0
        && row.investigation != 0
        && interpreter != 0
        && Some(interpreter) == id(&event["artifact_id"])
        && !(report && row.bytecode != 0)
        && payload[56] == 0
        && payload[58..].iter().all(|byte| *byte == 0))
    .then_some(row)
}

/// This exact typed native marker declares only owned fixture units.
fn marker(event: &Value) -> Option<(Identity, Marker)> {
    let bytes = event_payload(event, "vm_finding")?;
    let label_size = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as usize;
    let marker = Marker {
        artifact: id(&event["artifact_id"])?,
        place: place(event)?,
        finding: read_u64(&bytes, 24),
        investigation: read_u64(&bytes, 32),
        invocation: read_u64(&bytes, 40),
        bytecode: read_u64(&bytes, 48),
    };
    (bytes[4..8] == [3, 0, 1, 4]
        && label_size <= 40
        && bytes[10..24].iter().all(|byte| *byte == 0)
        && marker.invocation != 0
        && bytes[56..72].iter().all(|byte| *byte == 0)
        && bytes[72 + label_size..].iter().all(|byte| *byte == 0)
        && matches!(
            &bytes[72..72 + label_size],
            b"owned-register-v1" | b"owned-stack-v1"
        ))
    .then_some((identity(event)?, marker))
}
