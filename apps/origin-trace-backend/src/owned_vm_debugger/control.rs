//! Public control requests and trace selectors, decoded strictly from the API.
use super::{
    BODY_LIMIT,
    model::{Decimal, Fixture},
};
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Create,
    Run,
    Pause,
    Step,
    Stop,
    Reset,
    Close,
}
impl Action {
    pub(super) fn urgent(self) -> bool {
        matches!(self, Self::Pause | Self::Stop | Self::Reset | Self::Close)
    }
}
/// Intentionally not flattened: serde detects duplicate keys before a Value can
/// erase them. Per-action field presence is checked in parse(), below.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    pub action: Action,
    pub command_id: String,
    pub fixture: Option<Fixture>,
    pub backend_instance_id: Option<String>,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub run_generation: Option<Decimal>,
    pub expected_control_revision: Option<Decimal>,
    pub expected_executed_count: Option<Decimal>,
}
impl ControlRequest {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > BODY_LIMIT {
            return Err(Error::bad("VM control body exceeds 2 KiB"));
        }
        let request: Self =
            serde_json::from_slice(bytes).map_err(|_| Error::bad("Invalid VM control request"))?;
        let has_scope = request.backend_instance_id.is_some()
            && request.session_id.is_some()
            && request.run_id.is_some()
            && request.run_generation.is_some();
        let no_scope = request.backend_instance_id.is_none()
            && request.session_id.is_none()
            && request.run_id.is_none()
            && request.run_generation.is_none();
        if !identifier(&request.command_id)
            || request.command_id.len() > 64
            || request
                .backend_instance_id
                .iter()
                .chain(request.session_id.iter())
                .chain(request.run_id.iter())
                .any(|s| !identifier(s))
            || if request.action == Action::Create {
                request.fixture.is_none() || !no_scope
            } else {
                request.fixture.is_some() || !has_scope
            }
            || request.expected_control_revision.is_some()
                != matches!(request.action, Action::Run | Action::Step)
            || request.expected_executed_count.is_some() != (request.action == Action::Step)
        {
            return Err(Error::bad(
                "VM action fields do not match the selected action",
            ));
        }
        // An explicit null is not an omitted field in this strict command API.
        let object: serde_json::Map<String, Value> =
            serde_json::from_slice(bytes).map_err(|_| Error::bad("Invalid VM control request"))?;
        if object.values().any(Value::is_null) {
            return Err(Error::bad("VM control fields cannot be null"));
        }
        Ok(request)
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceSelector {
    pub backend_instance_id: String,
    pub session_id: String,
    pub run_id: String,
    pub run_generation: Decimal,
}
impl TraceSelector {
    pub fn parse(query: &str) -> Result<Self> {
        if query.is_empty() || query.len() > 1024 {
            return Err(Error::bad("Exact VM trace selection is required"));
        }
        let mut fields = serde_json::Map::new();
        for pair in query.split('&') {
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| Error::bad("Invalid VM trace selection"))?;
            let key = decode_query(key)?;
            let value = decode_query(value)?;
            if fields.insert(key, Value::String(value)).is_some() {
                return Err(Error::bad("Duplicate VM trace selector"));
            }
        }
        let selected: Self = serde_json::from_value(Value::Object(fields))
            .map_err(|_| Error::bad("Invalid exact VM trace selection"))?;
        if !identifier(&selected.backend_instance_id)
            || !identifier(&selected.session_id)
            || !identifier(&selected.run_id)
        {
            return Err(Error::bad("Invalid exact VM trace identity"));
        }
        Ok(selected)
    }
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn decode_query(input: &str) -> Result<String> {
    let mut output = Vec::new();
    let mut bytes = input.bytes();
    while let Some(b) = bytes.next() {
        output.push(match b {
            b'+' => b' ',
            b'%' => {
                let high = bytes.next().and_then(|v| (v as char).to_digit(16));
                let low = bytes.next().and_then(|v| (v as char).to_digit(16));
                match (high, low) {
                    (Some(h), Some(l)) => ((h << 4) | l) as u8,
                    _ => return Err(Error::bad("Invalid VM selector encoding")),
                }
            }
            _ => b,
        });
    }
    String::from_utf8(output).map_err(|_| Error::bad("VM selector is not UTF-8"))
}
