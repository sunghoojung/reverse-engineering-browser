//! The names a filter can ask for: event types, event categories and artifact
//! kinds, comma-separated. A name nothing can match is refused with the ones
//! that can, since an empty page would read as "none were captured".
use super::EventFilter;
use crate::error::{Error, Result};

const MAX_LIST: usize = 16;
const MAX_NAME: usize = 64;

/// The names of `reb::EventCategory` (`src/capture/event.cpp`).
pub const EVENT_CATEGORIES: [&str; 12] = [
    "canvas",
    "webgl",
    "web_audio",
    "navigator",
    "permissions",
    "storage",
    "webrtc",
    "wasm",
    "network",
    "vm",
    "artifact",
    "runtime",
];

/// The names of `reb::EventType` (`src/capture/event.cpp`).
pub const EVENT_TYPES: [&str; 61] = [
    "api_call",
    "property_read",
    "module_compiled",
    "module_instantiated",
    "request_started",
    "response_completed",
    "websocket_recorder",
    "websocket_opened",
    "websocket_messages",
    "websocket_closed",
    "gap",
    "request_initiated",
    "request_redirected",
    "response_started",
    "request_completed",
    "request_failed",
    "vm_finding",
    "artifact_captured",
    "artifact_capture_failed",
    "vm_dispatch_sample",
    "wasm_dispatch_observation",
    "wasm_guest_dispatch",
    "wasm_guest_invocation",
    "wasm_indirect_observation",
    "js_dispatch_observation",
    "request_body",
    "request_target",
    "js_invocation_start",
    "js_invocation_settle",
    "js_invocation_request",
    "wasm_execution_outcome",
    "wasm_dispatch_overflow",
    "wasm_indirect_overflow",
    "request_headers",
    "response_headers",
    "cookie_list",
    "script_cookie",
    "response_body",
    "capture_exclusion",
    "tab_set",
    "request_tab_link",
    "request_extension_link",
    "request_initiator_stack",
    "script_identity",
    "request_watch_match",
    "listener_dispatch",
    "timer_observation",
    "csp_violation",
    "exception_observation",
    "dom_mutation",
    "navigation_initiator_stack",
    "navigation_initiator_link",
    "async_task_stack",
    "script_compiled",
    "memory_cache_reuse",
    "broker_refusal",
    "capture_stream_end",
    "debugger_attached",
    "debugger_paused",
    "debugger_resumed",
    "debugger_breakpoint",
];

/// Comma-separated lowercase identifiers, at most 16. The same rule covers
/// event types, event categories and artifact kinds.
pub fn names(text: &str, label: &str) -> Result<Vec<String>> {
    let values = text.split(',').map(str::to_owned).collect::<Vec<_>>();
    if values.len() > MAX_LIST
        || values.iter().any(|value| {
            value.is_empty()
                || value.len() > MAX_NAME
                || !value.as_bytes()[0].is_ascii_lowercase()
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
    {
        return Err(Error::bad(format!(
            "{label} must list 1 to {MAX_LIST} lowercase names separated by commas"
        )));
    }
    Ok(values)
}

/// The refusal of a filter name nothing can match. It names the parameter and
/// its valid names, not the name sent.
pub fn no_such<'a>(label: &str, valid: impl IntoIterator<Item = &'a str>) -> Error {
    let valid = valid.into_iter().collect::<Vec<_>>().join(", ");
    Error::bad(format!("Unknown {label}. The {label} names are: {valid}"))
}

/// The category and type of every record a store holds.
#[derive(Default)]
pub struct StoredNames {
    pub names: Vec<(String, String)>,
    /// While the index is behind the store, which may then hold more names:
    /// the refusal that says so.
    pub behind: Option<Error>,
}

impl EventFilter {
    /// Whether every type and category is one this version writes.
    pub fn all_known(&self) -> bool {
        self.unknown(StoredNames::default()).is_none()
    }

    /// The refusal of a type or category that is neither one this version
    /// writes nor one the store holds: a recording of a later version can hold
    /// names this one does not know.
    pub fn unknown(&self, held: StoredNames) -> Option<Error> {
        let (categories, types): (Vec<_>, Vec<_>) = held
            .names
            .iter()
            .map(|(category, kind)| (category.as_str(), kind.as_str()))
            .unzip();
        let check = |label, asked: &[String], known: &[&'static str], held: Vec<&str>| {
            let mut valid: Vec<&str> = known.to_vec();
            for name in held {
                if !valid.contains(&name) {
                    valid.push(name);
                }
            }
            let known = asked.iter().all(|name| valid.contains(&name.as_str()));
            (!known).then(|| no_such(label, valid))
        };
        check("type", &self.types, &EVENT_TYPES, types)
            .or_else(|| check("category", &self.categories, &EVENT_CATEGORIES, categories))
            .map(|refusal| match held.behind {
                Some(behind) => behind.with_note(&format!(" {}, so far", refusal.message)),
                None => refusal,
            })
    }
}
