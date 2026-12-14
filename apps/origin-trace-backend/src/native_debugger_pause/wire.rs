//! The socket framing both sides share: header sizes, payload bounds,
//! operation codes, statuses, and the write and SIGPIPE guards every
//! connection uses.

#[cfg(any(target_os = "macos", target_os = "ios"))]
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;

pub(super) const MAGIC: u32 = 0x4442_4552;
pub(super) const VERSION: u16 = 1;
pub(super) const REQUEST_HEADER: usize = 48;
pub(super) const RESPONSE_HEADER: usize = 32;
pub(super) const MAX_REQUEST_PAYLOAD: usize = 16_384;
pub(super) const MAX_RESPONSE_PAYLOAD: usize = 1_048_576;

pub(super) const OP_STATE: u16 = 1;
pub(super) const OP_SELECT_DOCUMENT: u16 = 2;
pub(super) const OP_RELEASE_DOCUMENT: u16 = 3;
pub(super) const OP_SET_BREAKPOINT: u16 = 4;
pub(super) const OP_REMOVE_BREAKPOINT: u16 = 5;
pub(super) const OP_PAUSE_ON_EXCEPTIONS: u16 = 6;
pub(super) const OP_PAUSE: u16 = 7;
pub(super) const OP_RESUME: u16 = 8;
pub(super) const OP_STEP_OVER: u16 = 9;
pub(super) const OP_STEP_INTO: u16 = 10;
pub(super) const OP_STEP_OUT: u16 = 11;
pub(super) const OP_RELEASE_LEASE: u16 = 12;
pub(super) const OP_EVALUATE_ON_FRAME: u16 = 13;
pub(super) const OP_GET_PROPERTIES: u16 = 14;

/// Action name to operation code. The peer echoes the action and the backend
/// refuses a reply that names another, so a routing mistake cannot look like
/// a different command's success.
pub(super) fn operation(action: &str) -> Option<u16> {
    Some(match action {
        "select_document" => OP_SELECT_DOCUMENT,
        "release_document" => OP_RELEASE_DOCUMENT,
        "set_breakpoint" => OP_SET_BREAKPOINT,
        "remove_breakpoint" => OP_REMOVE_BREAKPOINT,
        "pause_on_exceptions" => OP_PAUSE_ON_EXCEPTIONS,
        "pause" => OP_PAUSE,
        "resume" => OP_RESUME,
        "step_over" => OP_STEP_OVER,
        "step_into" => OP_STEP_INTO,
        "step_out" => OP_STEP_OUT,
        "release_lease" => OP_RELEASE_LEASE,
        "evaluate_on_frame" => OP_EVALUATE_ON_FRAME,
        "get_properties" => OP_GET_PROPERTIES,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Ok,
    Malformed,
    StaleDocument,
    NotAuthorized,
    NotPaused,
    StaleLease,
    UnknownBreakpoint,
    UnknownObject,
    Limit,
    InvalidInput,
    EvaluationError,
    Unsupported,
    Busy,
}

impl Status {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Malformed => "malformed",
            Self::StaleDocument => "stale_document",
            Self::NotAuthorized => "not_authorized",
            Self::NotPaused => "not_paused",
            Self::StaleLease => "stale_lease",
            Self::UnknownBreakpoint => "unknown_breakpoint",
            Self::UnknownObject => "unknown_object",
            Self::Limit => "limit",
            Self::InvalidInput => "invalid_input",
            Self::EvaluationError => "evaluation_error",
            Self::Unsupported => "unsupported",
            Self::Busy => "busy",
        }
    }
    pub(super) fn code(self) -> u16 {
        match self {
            Self::Ok => 0,
            Self::Malformed => 1,
            Self::StaleDocument => 2,
            Self::NotAuthorized => 3,
            Self::NotPaused => 4,
            Self::StaleLease => 5,
            Self::UnknownBreakpoint => 6,
            Self::UnknownObject => 7,
            Self::Limit => 8,
            Self::InvalidInput => 9,
            Self::EvaluationError => 10,
            Self::Unsupported => 11,
            Self::Busy => 12,
        }
    }
    pub(super) fn from_code(code: u16) -> Option<Self> {
        Some(match code {
            0 => Self::Ok,
            1 => Self::Malformed,
            2 => Self::StaleDocument,
            3 => Self::NotAuthorized,
            4 => Self::NotPaused,
            5 => Self::StaleLease,
            6 => Self::UnknownBreakpoint,
            7 => Self::UnknownObject,
            8 => Self::Limit,
            9 => Self::InvalidInput,
            10 => Self::EvaluationError,
            11 => Self::Unsupported,
            12 => Self::Busy,
            _ => return None,
        })
    }
}

pub(super) fn write_all(stream: &mut UnixStream, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    stream.write_all(bytes)?;
    stream.flush()
}

pub(super) fn silence_sigpipe(stream: &UnixStream) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let one: libc::c_int = 1;
        // SAFETY: a live socket descriptor and a correctly sized option value.
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                std::ptr::from_ref(&one).cast(),
                std::mem::size_of_val(&one) as libc::socklen_t,
            );
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let _ = stream;
}
