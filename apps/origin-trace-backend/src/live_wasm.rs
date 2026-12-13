//! Confirmed commands against the Wasm instance dispatch capture attached to.
//!
//! The HTTP API speaks a bounded local socket. This module's peer is the
//! contract implementation tests drive. A rebuilt Brave does not speak the
//! socket yet: without a peer the API reports the command unavailable and does
//! not invent memory bytes, return values, or dispatch samples. See
//! protocol/live-wasm-instance-v1.md.
mod body;
mod client;
mod engine;
mod peer;
#[cfg(test)]
mod tests;

use crate::{
    error::{Cause, Code, Error, Reason, Result},
    validation,
};
use client::{encode_action, exchange};
pub use engine::{Attachment, Engine};
pub use peer::Peer;
use serde_json::{Value, json};
use std::{
    os::unix::{io::AsRawFd, net::UnixStream},
    path::PathBuf,
    sync::atomic::AtomicU64,
    time::Duration,
};
use wasmparser::ValType;

/// Full samples per window, as `kNativeWasmDispatchSampleBudget`. Page script
/// and a live call share one window so neither stream grows a private budget.
pub const DISPATCH_BUDGET: u32 = 1024;
/// Full samples of one function per window, the browser's default
/// `kNativeWasmDefaultSamplesPerFunction`.
pub const SAMPLES_PER_FUNCTION: u32 = 64;
/// The sample window, as `kNativeWasmSampleWindowNs`. Each window starts the
/// counts again, so recording paces instead of stopping for the attachment.
const SAMPLE_WINDOW: Duration = Duration::from_secs(1);
/// The last sample ordinal. `u32::MAX` is the native no-sample value.
const LAST_SAMPLE_INDEX: u32 = u32::MAX - 1;
/// A call that is still running after this many instructions did not return.
/// The bound is what makes a non-terminating body observable in this peer.
const STEP_LIMIT: u32 = 64;
const MAX_MODULE_BYTES: usize = 65_536;
const MAX_FUNCTIONS: usize = 64;
const MAX_OPERATORS: usize = 256;
const MAX_MEMORY_PAGES: u64 = 16;
const MAX_NAME_BYTES: usize = 64;
const MAX_ARGS: usize = 16;
const MAX_PAYLOAD: usize = 8_192;
const MEMORY_SLICE: u32 = 4_096;
/// Newest dispatch rows kept on the attachment. Counters stay exact past this.
const OBSERVATION_WINDOW: usize = 32;
const REQUEST_HEADER: usize = 56;
const RESPONSE_HEADER: usize = 32;
const MAGIC: u32 = 0x3157_4C52;
const VERSION: u16 = 1;
const OP_LIST: u16 = 1;
const OP_READ: u16 = 2;
const OP_WRITE: u16 = 3;
const OP_CALL_EXPORT: u16 = 4;
const OP_CALL_FUNCTION: u16 = 5;

pub const FIXTURE_INSTANCE: u64 = 7;
pub const FIXTURE_DOCUMENT_HIGH: u64 = 11;
pub const FIXTURE_DOCUMENT_LOW: u64 = 13;
pub const FIXTURE_DOCUMENT_EPOCH: u64 = 1;

/// Small module the contract tests attach. Function 3 is the unexported
/// `br_table`. The byte at that instruction is checked, not assumed.
pub const FIXTURE_WAT: &str = r#"(module
  (memory (export "memory") 1)
  (func (export "add") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    i32.add)
  (func (export "trap") (result i32)
    unreachable)
  (func (export "hang") (param i32) (result i32)
    (loop
      br 0)
    local.get 0)
  (func (param i32) (result i32)
    (block
      (block
        local.get 0
        br_table 0 1))
    local.get 0)
  (func (param i64) (result i64)
    local.get 0))
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumType {
    I32,
    I64,
    F32,
    F64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Val {
    I32(u32),
    I64(u64),
    F32(u32),
    F64(u64),
}

impl Val {
    fn ty(self) -> NumType {
        match self {
            Self::I32(_) => NumType::I32,
            Self::I64(_) => NumType::I64,
            Self::F32(_) => NumType::F32,
            Self::F64(_) => NumType::F64,
        }
    }
    fn bits(self) -> u64 {
        match self {
            Self::I32(v) | Self::F32(v) => u64::from(v),
            Self::I64(v) | Self::F64(v) => v,
        }
    }
    fn zero(ty: NumType) -> Self {
        match ty {
            NumType::I32 => Self::I32(0),
            NumType::I64 => Self::I64(0),
            NumType::F32 => Self::F32(0),
            NumType::F64 => Self::F64(0),
        }
    }
}

fn num_name(ty: NumType) -> &'static str {
    match ty {
        NumType::I32 => "i32",
        NumType::I64 => "i64",
        NumType::F32 => "f32",
        NumType::F64 => "f64",
    }
}

fn numeric(ty: ValType) -> Option<NumType> {
    match ty {
        ValType::I32 => Some(NumType::I32),
        ValType::I64 => Some(NumType::I64),
        ValType::F32 => Some(NumType::F32),
        ValType::F64 => Some(NumType::F64),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Malformed,
    StaleDocument,
    InstanceMismatch,
    UnknownExport,
    UnknownMemory,
    UnknownFunction,
    SignatureMismatch,
    Trap,
    DidNotReturn,
    OutOfBounds,
    Unavailable,
    Unsupported,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Malformed => "malformed",
            Self::StaleDocument => "stale_document",
            Self::InstanceMismatch => "instance_mismatch",
            Self::UnknownExport => "unknown_export",
            Self::UnknownMemory => "unknown_memory",
            Self::UnknownFunction => "unknown_function",
            Self::SignatureMismatch => "signature_mismatch",
            Self::Trap => "trap",
            Self::DidNotReturn => "did_not_return",
            Self::OutOfBounds => "out_of_bounds",
            Self::Unavailable => "unavailable",
            Self::Unsupported => "unsupported",
        }
    }
    fn code(self) -> u16 {
        match self {
            Self::Ok => 0,
            Self::Malformed => 1,
            Self::StaleDocument => 2,
            Self::InstanceMismatch => 3,
            Self::UnknownExport => 4,
            Self::UnknownMemory => 5,
            Self::UnknownFunction => 6,
            Self::SignatureMismatch => 7,
            Self::Trap => 8,
            Self::DidNotReturn => 9,
            Self::OutOfBounds => 10,
            Self::Unavailable => 11,
            Self::Unsupported => 12,
        }
    }
    fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => Self::Ok,
            1 => Self::Malformed,
            2 => Self::StaleDocument,
            3 => Self::InstanceMismatch,
            4 => Self::UnknownExport,
            5 => Self::UnknownMemory,
            6 => Self::UnknownFunction,
            7 => Self::SignatureMismatch,
            8 => Self::Trap,
            9 => Self::DidNotReturn,
            10 => Self::OutOfBounds,
            11 => Self::Unavailable,
            12 => Self::Unsupported,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    PageScript,
    LiveCall,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Self::PageScript => "page_script",
            Self::LiveCall => "live_call",
        }
    }
}

fn dec(value: u64) -> String {
    value.to_string()
}

fn write_msg(stream: &mut UnixStream, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let fd = stream.as_raw_fd();
        let mut rest = bytes;
        while !rest.is_empty() {
            let count =
                unsafe { libc::send(fd, rest.as_ptr().cast(), rest.len(), libc::MSG_NOSIGNAL) };
            if count < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "live wasm socket closed",
                ));
            }
            rest = &rest[count as usize..];
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        // SO_NOSIGPIPE is set on the socket before any write.
        std::io::Write::write_all(stream, bytes)
    }
}

fn silence_sigpipe(stream: &UnixStream) {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        let enabled: libc::c_int = 1;
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                std::ptr::from_ref(&enabled).cast(),
                libc::socklen_t::try_from(std::mem::size_of_val(&enabled)).unwrap_or(0),
            );
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
    {
        let _ = stream;
    }
}

fn same_user(stream: &UnixStream) -> bool {
    peer_uid(stream).is_some_and(|uid| uid == unsafe { libc::geteuid() })
}

fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let fd = stream.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>()).unwrap_or(0);
        let ok = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                std::ptr::from_mut(&mut cred).cast(),
                &mut len,
            )
        };
        (ok == 0).then_some(cred.uid)
    }
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        let ok = unsafe { libc::getpeereid(fd, &mut uid, &mut gid) };
        let _ = gid;
        (ok == 0).then_some(uid)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd"
    )))]
    {
        let _ = fd;
        None
    }
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct LiveWasm {
    socket: Option<PathBuf>,
}

impl LiveWasm {
    pub fn new(socket: Option<PathBuf>) -> Self {
        Self { socket }
    }

    pub fn state(&self) -> Result<Value> {
        let Some(socket) = &self.socket else {
            return checked(
                "LiveWasmState",
                json!({
                    "protocol_version": 1,
                    "availability": "unsupported",
                    "reason": "browser_command_unsupported",
                    "budget": Value::Null,
                    "dispatch_samples_used": Value::Null,
                    "dispatch_gaps": Value::Null,
                    "observations_truncated": false,
                    "observations": [],
                    "attachments": [],
                }),
            );
        };
        match exchange(socket, OP_LIST, 0, 0, 0, 0, &[]) {
            Ok(value) => checked("LiveWasmState", value),
            Err(error) if error.status == 503 => checked(
                "LiveWasmState",
                json!({
                    "protocol_version": 1,
                    "availability": "unsupported",
                    "reason": "peer_unavailable",
                    "budget": Value::Null,
                    "dispatch_samples_used": Value::Null,
                    "dispatch_gaps": Value::Null,
                    "observations_truncated": false,
                    "observations": [],
                    "attachments": [],
                }),
            ),
            Err(error) => Err(error),
        }
    }

    pub fn action(&self, value: &Value) -> Result<Value> {
        validation::schema("LiveWasmAction", value, 400)?;
        let Some(socket) = &self.socket else {
            return Err(Error::new(
                503,
                "No live Wasm command peer is configured. No memory was read or written and no function was entered.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        let action = value["action"].as_str().unwrap_or("");
        let instance = validation::canonical(&value["instance_id"], 64, true, "Instance ID")?;
        let high =
            validation::canonical(&value["document_token_high"], 64, false, "Document token")?;
        let low = validation::canonical(&value["document_token_low"], 64, false, "Document token")?;
        let epoch = validation::canonical(&value["document_epoch"], 64, true, "Document epoch")?;
        let (op, payload) = encode_action(action, value)?;
        let result = exchange(socket, op, instance, high, low, epoch, &payload)?;
        if result["action"] != action {
            return Err(uncertain(
                Cause::InvalidReply,
                "The live Wasm command peer reply did not match the action. Whether the command ran is unknown.",
            ));
        }
        checked("LiveWasmResult", result)
    }
}

fn checked(name: &str, value: Value) -> Result<Value> {
    validation::schema(name, &value, 500)?;
    Ok(value)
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
