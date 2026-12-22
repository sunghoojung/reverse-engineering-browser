//! The run request as the contract states it: typed values, import stubs,
//! memory writes and reads, expectations and limits, parsed and checked before
//! anything is read, with the digest a run's provenance records.
use super::{
    CALL_DEPTH, DEADLINE_MS, FUEL, MAX_RECORDED_CALLS, MAX_VALUES, MEMORY_PAGES, TABLE_ELEMENTS,
    values::value,
};
use crate::{
    error::{Error, Result},
    validation,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Typed {
    #[serde(rename = "type")]
    pub ty: String,
    pub value: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Stub {
    pub module: String,
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<Typed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<Vec<Vec<Typed>>>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryWrite {
    pub offset: u64,
    pub hex: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRead {
    pub offset: u64,
    pub length: u64,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LimitRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_pages: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_elements: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_depth: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedMemory {
    pub read: usize,
    pub hex: String,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub results: Option<Vec<Typed>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory: Vec<ExpectedMemory>,
}
/// Instructions to observe, each by the byte of the module it begins at, and
/// the regions of memory 0 to keep every time the run reaches one.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Observe {
    pub sites: Vec<u64>,
    #[serde(default)]
    pub memory: Vec<MemoryRead>,
}
/// Field order is fixed, so the serialized request (without the confirmation)
/// is a stable input to `inputs_digest`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub artifact_id: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function_index: Option<u32>,
    #[serde(default)]
    pub args: Vec<Typed>,
    #[serde(default)]
    pub imports: Vec<Stub>,
    #[serde(default)]
    pub memory_writes: Vec<MemoryWrite>,
    #[serde(default)]
    pub memory_reads: Vec<MemoryRead>,
    #[serde(default)]
    pub run_start: bool,
    #[serde(default)]
    pub limits: LimitRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observe: Option<Observe>,
    #[serde(default, skip_serializing)]
    pub confirm_offline_execution: Option<bool>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Limits {
    pub fuel: u64,
    pub memory_pages: u64,
    pub table_elements: u64,
    pub call_depth: u64,
    pub deadline_ms: u64,
    pub max_recorded_import_calls: usize,
}

pub(super) fn limit(value: Option<u64>, (default, maximum): (u64, u64), name: &str) -> Result<u64> {
    match value {
        None => Ok(default),
        Some(0) => Err(Error::bad(format!(
            "WASM run limit {name} must be positive"
        ))),
        Some(value) if value > maximum => Err(Error::bad(format!(
            "WASM run limit {name} exceeds its maximum of {maximum}"
        ))),
        Some(value) => Ok(value),
    }
}

pub(super) fn decode_hex(text: &str, label: &str) -> Result<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::bad(format!(
            "{label} must be an even number of hexadecimal digits"
        )));
    }
    hex::decode(text).map_err(|_| Error::bad(format!("{label} is not hexadecimal")))
}

impl Request {
    /// Parses a request as it arrives. The confirmation is checked first, so
    /// a request without it is refused before any artifact is read.
    pub fn parse(reader: impl std::io::Read) -> Result<(Self, Limits)> {
        let request: Self = serde_json::from_reader(reader)
            .map_err(|error| Error::bad(format!("Invalid WASM run request: {error}")))?;
        if request.confirm_offline_execution != Some(true) {
            return Err(Error::bad(
                "WASM run refused: confirm_offline_execution must be true. Captured code runs only on an explicit confirmed request. Nothing ran.",
            ));
        }
        validation::canonical(&json!(request.artifact_id), 64, true, "Artifact ID")?;
        if request.sha256.len() != 64
            || !request
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::bad("sha256 must be 64 lowercase hexadecimal digits"));
        }
        if request.export.is_some() == request.function_index.is_some() {
            return Err(Error::bad(
                "A WASM run names exactly one of export or function_index",
            ));
        }
        if request.args.len() > MAX_VALUES {
            return Err(Error::bad("A WASM run takes at most 1000 arguments"));
        }
        for arg in &request.args {
            value(arg)?;
        }
        for stub in &request.imports {
            let lists = match (&stub.results, &stub.sequence) {
                (Some(results), None) => vec![results],
                (None, Some(sequence)) if !sequence.is_empty() => sequence.iter().collect(),
                _ => {
                    return Err(Error::bad(
                        "An import stub names exactly one of results or a nonempty sequence; an import without a stub traps",
                    ));
                }
            };
            for list in lists {
                if list.len() > MAX_VALUES {
                    return Err(Error::bad("An import stub returns at most 1000 values"));
                }
                for item in list {
                    value(item)?;
                }
            }
        }
        for write in &request.memory_writes {
            decode_hex(&write.hex, "A memory write")?;
        }
        if request.memory_reads.iter().any(|r| r.length == 0) {
            return Err(Error::bad("A memory read length must be positive"));
        }
        if let Some(observe) = &request.observe {
            if observe.sites.is_empty() {
                return Err(Error::bad("observe names at least one site"));
            }
            if observe.memory.iter().any(|region| region.length == 0) {
                return Err(Error::bad("An observed memory length must be positive"));
            }
        }
        if let Some(expect) = &request.expect {
            for item in expect.results.iter().flatten() {
                value(item)?;
            }
            // One expectation per read bounds the request and its record. It
            // is not a disclosure control: only a caller that may read the
            // run's values (Full access) can run captured code at all.
            let mut named = std::collections::BTreeSet::new();
            for memory in &expect.memory {
                if memory.read >= request.memory_reads.len() {
                    return Err(Error::bad(
                        "An expected memory entry names a read the request does not make",
                    ));
                }
                if !named.insert(memory.read) {
                    return Err(Error::bad(
                        "A WASM run takes at most one expected memory entry per read",
                    ));
                }
                decode_hex(&memory.hex, "Expected memory")?;
            }
        }
        let limits = Limits {
            fuel: limit(request.limits.fuel, FUEL, "fuel")?,
            memory_pages: limit(request.limits.memory_pages, MEMORY_PAGES, "memory_pages")?,
            table_elements: limit(
                request.limits.table_elements,
                TABLE_ELEMENTS,
                "table_elements",
            )?,
            call_depth: limit(request.limits.call_depth, CALL_DEPTH, "call_depth")?,
            deadline_ms: limit(request.limits.deadline_ms, DEADLINE_MS, "deadline_ms")?,
            max_recorded_import_calls: MAX_RECORDED_CALLS,
        };
        Ok((request, limits))
    }
    pub(super) fn digest(&self) -> String {
        hex::encode(Sha256::digest(
            serde_json::to_vec(self).expect("WASM run request serializes"),
        ))
    }
}
