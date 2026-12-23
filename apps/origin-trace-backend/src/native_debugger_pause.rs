//! The pausing debugger's command socket, protocol/native-debugger-pause-v1.md.
//!
//! The HTTP routes speak a bounded private socket to the browser. This module
//! also holds the contract peer the tests drive: a deterministic fixture page
//! that really pauses, steps and resumes, so the backend, the projection and
//! the interface are exercised against the exact contract. The real peer is
//! the Brave half, which opens its socket only in a session the launcher
//! started with the experiment (`--reb-native-debugger`); without a socket the
//! state is `unsupported` and every action is refused before anything is sent.
//! A browser that took a read and did not answer it leaves the state `unknown`:
//! a page may be stopped, so that is never reported as one that runs.
//!
//! This file is the backend's side of the socket. `wire` holds the framing
//! both sides share, `engine` the contract peer's fixture document, and `peer`
//! the socket server that hosts it.

use crate::{
    error::{Cause, Code, Error, Reason, Result},
    validation,
};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

mod engine;
mod peer;
mod wire;

pub use engine::{
    Engine, FIXTURE_CHILD_TARGET, FIXTURE_HEAP, FIXTURE_SCRIPT_ID, FIXTURE_SCRIPT_URL,
    FIXTURE_SOURCE, FIXTURE_TARGET,
};
pub use peer::Peer;

use wire::{
    MAGIC, MAX_REQUEST_PAYLOAD, MAX_RESPONSE_PAYLOAD, OP_STATE, REQUEST_HEADER, RESPONSE_HEADER,
    Status, VERSION, operation, silence_sigpipe, write_all,
};

pub const LEASE_LIMIT_MS: u64 = 60_000;
/// The request-stack bound, so one reader fits a pause stack and a request
/// stack.
pub const FRAME_LIMIT: usize = 1_024;
pub const BREAKPOINT_LIMIT: usize = 64;
/// The notice a state read and every action result carry while a document is
/// selected, in the same words the browser and the interface use.
const ACTIVE_INDICATION: &str = "Debugger active (detectable)";
pub const VALUE_TEXT_BYTES: usize = 2_048;
pub const NAME_BYTES: usize = 128;
/// Rows of one `get_properties` page that names no `limit`, and the most a
/// page can name.
pub const PROPERTY_PAGE: usize = 64;
pub const PROPERTY_PAGE_LIMIT: usize = 1_024;
pub const OBJECT_LIMIT: usize = 262_144;

/// The pausing half of `NativeDebuggerState` with no debugger to ask. The
/// phase 1 fields are merged over this by `native_debugger::state`.
fn unsupported_state(reason: &str) -> Value {
    json!({
        "availability": "unsupported",
        "reason": reason,
        "active_indication": Value::Null,
        "quiet_mode": Value::Null,
        "document": Value::Null,
        "last_clear": Value::Null,
        "exceptions": "none",
        "breakpoints": [],
        "lease": Value::Null,
        "paused": false,
        "pause": Value::Null,
    })
}

/// The pausing half when the browser took the read and gave no answer that can
/// be read. Nothing here is a fact about the page, so nothing says it runs.
fn unread_state() -> Value {
    let mut state = unsupported_state("peer_not_answering");
    state["availability"] = json!("unknown");
    state["exceptions"] = Value::Null;
    state["paused"] = Value::Null;
    state
}

#[derive(Clone)]
pub struct NativeDebuggerPause {
    socket: Option<PathBuf>,
}

impl NativeDebuggerPause {
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self { socket }
    }

    /// Whether this session turned on the experiment. Without it nothing can
    /// pause a page.
    pub fn is_on(&self) -> bool {
        self.socket.is_some()
    }

    /// The pausing fields of the debugger state. One `state` command, which
    /// never pauses, steps, resumes or renews a lease.
    pub fn state(&self) -> Value {
        let Some(socket) = &self.socket else {
            return unsupported_state("browser_debugger_unsupported");
        };
        match exchange(socket, OP_STATE, 0, 0, &[]) {
            Ok(reply) => available_state(reply).unwrap_or_else(unread_state),
            // Refused before anything was sent: nothing serves the socket.
            Err(error) if error.reason.code == Code::DependencyUnavailable => {
                unsupported_state("peer_unavailable")
            }
            Err(_) => unread_state(),
        }
    }

    /// One command. Every refusal before the socket write says plainly that
    /// nothing was sent; an interrupted exchange says the outcome is unknown
    /// and is never retried.
    pub fn action(&self, value: &Value) -> Result<Value> {
        let action = value["action"].as_str().unwrap_or_default();
        let Some(op) = operation(action) else {
            return Err(Error::bad("Native debugger action is invalid"));
        };
        let Some(socket) = &self.socket else {
            return Err(Error::new(
                503,
                "This session did not turn on the pausing debugger experiment. Nothing was sent; no page paused, stepped or resumed.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        let target = validation::canonical(&value["target_id"], 64, true, "Target ID")?;
        let lease = match value.get("lease_id") {
            Some(id) => validation::canonical(id, 64, true, "Lease ID")?,
            None => 0,
        };
        let payload = serde_json::to_vec(value).map_err(|_| Error::bad("Action is not JSON"))?;
        if payload.len() > MAX_REQUEST_PAYLOAD {
            return Err(Error::bad("Native debugger action is too large"));
        }
        let reply = exchange(socket, op, target, lease, &payload)?;
        let body = reply.body;
        if body["action"] != action {
            return Err(uncertain(
                Cause::InvalidReply,
                "The native debugger peer reply did not match the action. Whether the command ran is unknown.",
            ));
        }
        if body["status"] != reply.status.as_str()
            || body["paused"] != json!(reply.paused)
            || body["resumed"] != json!(reply.resumed)
        {
            return Err(uncertain(
                Cause::InvalidReply,
                "The native debugger peer reply disagreed with its header. Whether the command ran is unknown.",
            ));
        }
        // A reply this contract does not define is a peer that cannot be
        // read, like one whose body disagrees with its header: the client
        // gets that named outcome and the validator's own words, not a 500
        // that reads as a fault in this backend.
        if let Err(invalid) = validation::schema("NativeDebuggerActionResult", &body, 500) {
            return Err(uncertain(
                Cause::InvalidReply,
                &format!(
                    "The native debugger peer reply does not match this contract: {}. \
                     Whether the command ran is unknown.",
                    invalid.message
                ),
            ));
        }
        Ok(body)
    }
}

/// A `state` reply must not claim it changed anything, and it must carry the
/// pausing fields. Anything else is a peer that cannot be read, not an idle
/// debugger with no breakpoints.
fn available_state(reply: Reply) -> Option<Value> {
    if reply.status != Status::Ok || reply.resumed {
        return None;
    }
    let mut body = reply.body;
    let object = body.as_object_mut()?;
    if object.get("paused")? != &json!(reply.paused) {
        return None;
    }
    object.insert("availability".into(), json!("available"));
    object.insert("reason".into(), Value::Null);
    for field in [
        "active_indication",
        "quiet_mode",
        "document",
        "last_clear",
        "exceptions",
        "breakpoints",
        "lease",
        "pause",
    ] {
        object.get(field)?;
    }
    object.retain(|key, _| {
        [
            "availability",
            // Absent from a browser before v0.6.2.
            "renderer",
            "replaced_document",
            "pause_pending",
            "stopped_elsewhere",
            "reason",
            "active_indication",
            "quiet_mode",
            "document",
            "last_clear",
            "exceptions",
            "breakpoints",
            "lease",
            "paused",
            "pause",
        ]
        .contains(&key.as_str())
    });
    Some(body)
}

fn unavailable(message: &str) -> Error {
    Error::new(503, message).with_code(Code::DependencyUnavailable)
}

fn uncertain(cause: Cause, message: &str) -> Error {
    let status = if matches!(cause, Cause::Timeout) {
        408
    } else {
        422
    };
    Error::new(status, message).with_reason(Reason::uncertain(cause))
}

struct Reply {
    status: Status,
    paused: bool,
    resumed: bool,
    body: Value,
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

fn exchange(socket: &Path, op: u16, target: u64, lease: u64, payload: &[u8]) -> Result<Reply> {
    trusted_socket(socket)?;
    let mut stream = UnixStream::connect(socket).map_err(|_| {
        unavailable(
            "The native debugger peer is not available. Nothing was sent; no page paused, stepped or resumed.",
        )
    })?;
    silence_sigpipe(&stream);
    let timed = stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(2))));
    timed.map_err(|_| unavailable("The native debugger peer could not be timed."))?;
    let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let mut request = Vec::with_capacity(REQUEST_HEADER + payload.len());
    request.extend_from_slice(&MAGIC.to_le_bytes());
    request.extend_from_slice(&VERSION.to_le_bytes());
    request.extend_from_slice(&op.to_le_bytes());
    request.extend_from_slice(&id.to_le_bytes());
    request.extend_from_slice(&target.to_le_bytes());
    // The document generation is the target id itself, so these eight bytes
    // stay zero rather than carrying a second identity the two sides could
    // disagree about.
    request.extend_from_slice(&0u64.to_le_bytes());
    request.extend_from_slice(&lease.to_le_bytes());
    let length = u32::try_from(payload.len())
        .map_err(|_| Error::bad("Native debugger action is too large"))?;
    request.extend_from_slice(&length.to_le_bytes());
    request.extend_from_slice(&0u32.to_le_bytes());
    request.extend_from_slice(payload);
    write_all(&mut stream, &request).map_err(|_| {
        uncertain(
            Cause::Disconnected,
            "The native debugger peer disconnected after the command was sent. Whether it ran is unknown.",
        )
    })?;
    let mut header = [0u8; RESPONSE_HEADER];
    stream.read_exact(&mut header).map_err(|error| {
        let cause = if matches!(
            error.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            Cause::Timeout
        } else {
            Cause::Disconnected
        };
        uncertain(
            cause,
            "The native debugger peer did not finish its reply. Whether the command ran is unknown.",
        )
    })?;
    let malformed = || {
        uncertain(
            Cause::InvalidReply,
            "The native debugger peer reply was malformed. Whether the command ran is unknown.",
        )
    };
    let response = decode_response(&header).ok_or_else(malformed)?;
    if response.id != id {
        return Err(malformed());
    }
    let mut body = vec![0u8; response.payload_len];
    if response.payload_len > 0 {
        stream.read_exact(&mut body).map_err(|_| {
            uncertain(
                Cause::Disconnected,
                "The native debugger peer reply was truncated. Whether the command ran is unknown.",
            )
        })?;
    }
    if response.status == Status::Malformed {
        return Err(uncertain(
            Cause::InvalidReply,
            "The native debugger peer rejected the command framing. Nothing it had already done changed.",
        ));
    }
    let body: Value = serde_json::from_slice(&body).map_err(|_| {
        uncertain(
            Cause::InvalidReply,
            "The native debugger peer reply was not JSON. Whether the command ran is unknown.",
        )
    })?;
    if !body.is_object() {
        return Err(malformed());
    }
    Ok(Reply {
        status: response.status,
        paused: response.paused,
        resumed: response.resumed,
        body,
    })
}

struct ResponseHeader {
    id: u64,
    status: Status,
    paused: bool,
    resumed: bool,
    payload_len: usize,
}

fn decode_response(bytes: &[u8; RESPONSE_HEADER]) -> Option<ResponseHeader> {
    let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let version = u16::from_le_bytes(bytes[4..6].try_into().ok()?);
    let status = Status::from_code(u16::from_le_bytes(bytes[6..8].try_into().ok()?))?;
    let id = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let paused = match bytes[16] {
        0 => false,
        1 => true,
        _ => return None,
    };
    let flags = u16::from_le_bytes(bytes[18..20].try_into().ok()?);
    let payload_len = u32::from_le_bytes(bytes[20..24].try_into().ok()?) as usize;
    let tail = u64::from_le_bytes(bytes[24..32].try_into().ok()?);
    if magic != MAGIC
        || version != VERSION
        || id == 0
        || bytes[17] != 0
        || flags > 1
        || tail != 0
        || payload_len > MAX_RESPONSE_PAYLOAD
    {
        return None;
    }
    Some(ResponseHeader {
        id,
        status,
        paused,
        resumed: flags == 1,
        payload_len,
    })
}

/// Same checks as the live Wasm socket: a user-only socket in a user-only
/// directory, neither of them a symlink.
fn trusted_socket(path: &Path) -> Result<()> {
    let uid = unsafe { libc::getuid() };
    let parent = path
        .parent()
        .ok_or_else(|| unavailable("The native debugger socket is not in a private directory."))?;
    let directory = std::fs::symlink_metadata(parent)
        .map_err(|_| unavailable("The native debugger socket is not available."))?;
    let socket = std::fs::symlink_metadata(path)
        .map_err(|_| unavailable("The native debugger socket is not available."))?;
    if !directory.is_dir()
        || directory.uid() != uid
        || directory.permissions().mode() & 0o077 != 0
        || socket.file_type().is_symlink()
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || socket.permissions().mode() & 0o777 != 0o600
    {
        return Err(unavailable(
            "The native debugger socket is not a private user socket. Nothing was sent.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
