//! One parsed `/api/xrefs` request: its selection, directions, window and
//! filter, and the retained VM handler a `vm_handler` selection resolves
//! against.
use serde_json::Value;

use super::{DEFAULT_LIMIT, Direction, MAX_LIMIT, Sink};
use crate::{
    app::Query,
    error::{Error, Result},
};

const FILTER_BYTES: usize = 256;

const QUERY_KEYS: [&str; 14] = [
    "kind",
    "session_id",
    "process_id",
    "sequence_number",
    "request_id",
    "artifact_id",
    "sha256",
    "byte_offset",
    "byte_size",
    "instruction_pointer",
    "direction",
    "offset",
    "filter",
    "snapshot",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Selection {
    Request {
        session: u64,
        process: u64,
        sequence: u64,
        request: u64,
    },
    Api {
        session: u64,
        process: u64,
        sequence: u64,
    },
    Artifact {
        session: u64,
        artifact: u64,
        byte_offset: Option<u32>,
    },
    VmHandler {
        session: u64,
        artifact: u64,
        sha256: String,
        byte_offset: u32,
        byte_size: u32,
        instruction_pointer: Option<u64>,
    },
}

/// One parsed `/api/xrefs` request.
pub struct XrefQuery {
    pub(super) selection: Selection,
    pub(super) directions: Vec<Direction>,
    pub(super) offset: u64,
    pub(super) limit: usize,
    pub(super) filter: String,
    pub(super) snapshot: Option<u64>,
}

fn required(q: &Query, key: &str, bits: u32) -> Result<u64> {
    q.number(key, None, bits, true)
}

fn small(value: u64, key: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::bad(format!("{key} is out of range")))
}

impl XrefQuery {
    pub fn parse(q: &Query) -> Result<Self> {
        q.only(&QUERY_KEYS, &["limit"])?;
        let session = required(q, "session_id", 64)?;
        let selection = match q.one("kind")?.unwrap_or("") {
            "request" => Selection::Request {
                session,
                process: required(q, "process_id", 32)?,
                sequence: required(q, "sequence_number", 64)?,
                request: required(q, "request_id", 64)?,
            },
            "api" => Selection::Api {
                session,
                process: required(q, "process_id", 32)?,
                sequence: required(q, "sequence_number", 64)?,
            },
            "artifact" => Selection::Artifact {
                session,
                artifact: required(q, "artifact_id", 64)?,
                byte_offset: q
                    .one("byte_offset")?
                    .map(|_| small(q.number("byte_offset", None, 32, false)?, "byte_offset"))
                    .transpose()?,
            },
            "vm_handler" => {
                let sha256 = q
                    .one("sha256")?
                    .filter(|value| {
                        value.len() == 64
                            && value
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    })
                    .ok_or_else(|| Error::bad("sha256 must be 64 lowercase hex digits"))?
                    .to_owned();
                Selection::VmHandler {
                    session,
                    artifact: required(q, "artifact_id", 64)?,
                    sha256,
                    byte_offset: small(q.number("byte_offset", None, 32, false)?, "byte_offset")?,
                    byte_size: small(q.number("byte_size", None, 32, false)?, "byte_size")?,
                    instruction_pointer: q
                        .one("instruction_pointer")?
                        .map(|_| q.number("instruction_pointer", None, 64, false))
                        .transpose()?,
                }
            }
            "" => return Err(Error::bad("kind is required")),
            _ => {
                return Err(Error::bad(
                    "kind must be request, api, artifact or vm_handler",
                ));
            }
        };
        let directions = match q.one("direction")?.unwrap_or("both") {
            "both" => Direction::ALL.to_vec(),
            "in" => vec![Direction::In],
            "out" => vec![Direction::Out],
            _ => return Err(Error::bad("direction must be in, out or both")),
        };
        let filter = q.one("filter")?.unwrap_or("").trim();
        if filter.len() > FILTER_BYTES {
            return Err(Error::bad(format!(
                "filter must be at most {FILTER_BYTES} bytes"
            )));
        }
        Ok(Self {
            selection,
            directions,
            offset: q.number("offset", Some("0"), 64, false)?,
            limit: q.limit(DEFAULT_LIMIT, MAX_LIMIT)?,
            filter: filter.to_lowercase(),
            snapshot: q
                .one("snapshot")?
                .map(|_| q.number("snapshot", None, 64, false))
                .transpose()?,
        })
    }

    /// The retained workspace row that a VM handler selection must resolve
    /// against before the blocking scan. The workspace lives behind the
    /// analysis cache lock, which the scan does not hold.
    pub fn vm_target(&self) -> Option<(String, String, u32, u32)> {
        match &self.selection {
            Selection::VmHandler {
                artifact,
                sha256,
                byte_offset,
                byte_size,
                ..
            } => Some((
                artifact.to_string(),
                sha256.clone(),
                *byte_offset,
                *byte_size,
            )),
            _ => None,
        }
    }

    /// An empty page of each direction, by `Direction::index`. A direction the
    /// query does not list is counted without keeping rows.
    pub(super) fn sinks(&self) -> [Sink; 2] {
        Direction::ALL.map(|direction| {
            Sink::new(
                self.directions.contains(&direction),
                self.offset,
                self.limit,
            )
        })
    }

    /// Whether the artifact manifest decides this selection or names its rows.
    pub(super) fn reads_manifest(&self) -> bool {
        matches!(
            self.selection,
            Selection::Api { .. } | Selection::Artifact { .. }
        )
    }

    pub(super) fn cache_key(&self) -> String {
        format!("{:?}\u{0}{}", self.selection, self.filter)
    }
}

/// The retained handler row and its samples, extracted under the analysis lock.
#[derive(Default, Clone)]
pub struct VmHandlerInput {
    /// The digest of the opcode workspace this was looked up in.
    pub(super) analysis: Option<String>,
    pub(super) not_ready: bool,
    pub(super) found: bool,
    pub(super) label: Option<String>,
    pub(super) samples: Vec<Value>,
    pub(super) sample_count: u64,
    pub(super) omissions: Vec<String>,
}

impl VmHandlerInput {
    pub fn not_ready() -> Self {
        Self {
            not_ready: true,
            ..Self::default()
        }
    }
}

/// Copies only what a handler selection needs out of the opcode workspace, so
/// the caller never clones the whole document.
pub fn vm_handler_input(
    workspace: &Value,
    artifact: &str,
    sha256: &str,
    byte_offset: u32,
    byte_size: u32,
) -> VmHandlerInput {
    let analysis = workspace["document_digest"].as_str().map(str::to_owned);
    let missing = || VmHandlerInput {
        analysis: analysis.clone(),
        ..VmHandlerInput::default()
    };
    let Some(row) = workspace["workspaces"].as_array().and_then(|rows| {
        rows.iter().find(|row| {
            row["interpreter_artifact_id"] == artifact && row["source_artifact_sha256"] == sha256
        })
    }) else {
        return missing();
    };
    let handlers = row["handlers"].as_array().map_or(&[][..], Vec::as_slice);
    let matching = handlers
        .iter()
        .filter(|handler| {
            handler["source"]["byte_offset"] == byte_offset
                && handler["source"]["byte_size"] == byte_size
        })
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return missing();
    }
    let samples_for = |key: &str| row[key].as_array().map_or(&[][..], Vec::as_slice);
    let opcodes = matching
        .iter()
        .map(|handler| handler["opcode"].clone())
        .filter(|opcode| !opcode.is_null())
        .collect::<Vec<_>>();
    let mut samples = samples_for("samples")
        .iter()
        .filter(|sample| opcodes.contains(&sample["opcode"]))
        .cloned()
        .collect::<Vec<_>>();
    for key in ["native_guest_samples", "native_wasm_observations"] {
        samples.extend(
            samples_for(key)
                .iter()
                .filter(|sample| {
                    matching
                        .iter()
                        .any(|handler| native_row_matches(sample, handler))
                })
                .cloned(),
        );
    }
    let mut omissions = Vec::new();
    if row["sample_count"].as_u64().unwrap_or(0) > samples_for("samples").len() as u64 {
        omissions.push("dispatch-sample-retention-limit".to_owned());
    }
    let label = matching[0]["label"].as_str().map(str::to_owned);
    VmHandlerInput {
        analysis,
        not_ready: false,
        found: true,
        label,
        sample_count: row["sample_count"].as_u64().unwrap_or(samples.len() as u64),
        samples,
        omissions,
    }
}

fn native_row_matches(row: &Value, handler: &Value) -> bool {
    if row["module_byte_offset"] != handler["source"]["byte_offset"] {
        return false;
    }
    if row["is_default"] == true {
        return handler["opcode"].is_null()
            && handler["label"]
                .as_str()
                .is_some_and(|label| label.starts_with("br_table") && label.ends_with("default"));
    }
    handler["opcode"] == row["selector"]
}
