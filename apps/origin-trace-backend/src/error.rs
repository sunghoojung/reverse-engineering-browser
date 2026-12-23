use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::Value;
use std::io::ErrorKind;

/// Stable reasons are assigned where the failure is known, never from prose.
/// Unspecified deliberately preserves uncertainty in unmigrated legacy paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Unspecified,
    InvalidRequest,
    StateConflict,
    ProtocolError,
    StaleGeneration,
    TargetUnavailable,
    DependencyUnavailable,
    ResourceLimit,
    Timeout,
    Cancelled,
    CommandOutcomeUnknown,
    ApplicationFailed,
    IdleBackend,
    /// A live backend whose native capture broker is disconnected. `reb-api
    /// --require-live` reports it; the HTTP routes do not.
    NativeCaptureUnavailable,
    DebuggerUnavailable,
    /// Retained bytes that no longer match the size or SHA-256 in their
    /// manifest record. Rereading cannot fix them, unlike a failed read.
    ArtifactIntegrity,
    /// A file of the session is missing, cannot be read or is not the plain
    /// file a capture stores. The same request is answered once it is back.
    EvidenceUnavailable,
    /// An index made from the stores is behind them, or could not be used.
    /// The evidence is whole.
    IndexUnavailable,
    /// A file this app keeps for itself, such as a saved document or an
    /// answer too large for memory, could not be read or written.
    StorageFailed,
    /// What the request names needs a confirmation that only the stored
    /// state shows, such as a sensitive artifact. `details.confirmation`
    /// names the field the researcher must set to true before a retry.
    ConfirmationRequired,
    /// A dialog the page opened waits for an answer and blocks the page.
    DialogOpen,
    /// The session's backend is closing, so nothing here answers any more.
    SessionEnded,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    RequestBody,
    Worker,
    CommandExchange,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Timeout,
    Disconnected,
    TransportFailure,
    InvalidReply,
}
/// A request field that confirms what the stored state requires.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confirmation {
    ConfirmedSensitive,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionReason {
    StaleCapture,
    RequestNotRetained,
    AmbiguousRequest,
}
// No arbitrary strings, identifiers, JSON, or diagnostics can enter details.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<Phase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection_reason: Option<SelectionReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cause: Option<Cause>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    confirmation: Option<Confirmation>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    action_guidance: Option<Box<crate::action_guidance::ActionGuidance>>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Reason {
    pub code: Code,
    details: Details,
}
impl Reason {
    pub fn action(guidance: crate::action_guidance::ActionGuidance) -> Self {
        Self {
            code: Code::InvalidRequest,
            details: Details {
                action_guidance: Some(Box::new(guidance)),
                ..Details::default()
            },
        }
    }
    pub fn with_cause(mut self, cause: Cause) -> Self {
        self.details.cause = Some(cause);
        self
    }
    pub fn cause(&self) -> Option<Cause> {
        self.details.cause
    }
    pub fn new(code: Code) -> Self {
        Self {
            code,
            details: Details::default(),
        }
    }
    pub fn selection(code: Code, selection_reason: SelectionReason) -> Self {
        Self {
            code,
            details: Details {
                selection_reason: Some(selection_reason),
                ..Details::default()
            },
        }
    }
    pub fn at(code: Code, phase: Phase) -> Self {
        Self {
            code,
            details: Details {
                phase: Some(phase),
                ..Details::default()
            },
        }
    }
    pub fn uncertain(cause: Cause) -> Self {
        Self {
            code: Code::CommandOutcomeUnknown,
            details: Details {
                phase: Some(Phase::CommandExchange),
                cause: Some(cause),
                ..Details::default()
            },
        }
    }
    pub fn confirmation(confirmation: Confirmation) -> Self {
        Self {
            code: Code::ConfirmationRequired,
            details: Details {
                confirmation: Some(confirmation),
                ..Details::default()
            },
        }
    }
    pub fn stale(expected: u64, current: u64) -> Self {
        Self {
            code: Code::StaleGeneration,
            details: Details {
                expected_generation: Some(expected),
                current_generation: Some(current),
                ..Details::default()
            },
        }
    }
    /// Add the same bounded reason to an existing application failure envelope.
    /// Keep that envelope's human text, outcome and HTTP transport unchanged.
    pub fn annotate(self, value: &mut Value) {
        value["code"] = serde_json::to_value(self.code).expect("error code");
        value["details"] = serde_json::to_value(self.details).expect("error details");
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Error {
    #[serde(skip)]
    pub status: u16,
    #[serde(rename = "error")]
    pub message: String,
    #[serde(flatten)]
    pub reason: Reason,
}
pub type Result<T> = std::result::Result<T, Error>;
impl Error {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            reason: Reason::new(Code::Unspecified),
        }
    }
    pub fn with_code(mut self, code: Code) -> Self {
        self.reason = Reason::new(code);
        self
    }
    pub fn with_reason(mut self, reason: Reason) -> Self {
        self.reason = reason;
        self
    }
    /// The same failure with one more fact at the end of its message.
    pub fn with_note(mut self, note: &str) -> Self {
        self.message.push_str(note);
        self
    }
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(400, message).with_code(Code::InvalidRequest)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(409, message).with_code(Code::StateConflict)
    }
    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(422, message).with_code(Code::ProtocolError)
    }
    /// A file this app keeps for itself could not be read or written; the
    /// message says which and what to do.
    pub fn storage(message: impl Into<String>) -> Self {
        Self::new(500, message).with_code(Code::StorageFailed)
    }
    /// This backend is closing. `sent` says that the call may have changed
    /// something, which nobody is left to say.
    pub fn session_ended(sent: bool) -> Self {
        let outcome = if sent {
            " The action was under way, so what it did is not known."
        } else {
            ""
        };
        Self::new(
            503,
            format!(
                "This session has ended: its backend is closing and gives no more answers.{outcome} What was recorded is kept."
            ),
        )
        .with_code(Code::SessionEnded)
    }
    /// The request that started this work went away. An analysis polls its
    /// flag where a deadline once stopped it, so a large input runs for as
    /// long as it needs and an abandoned one ends promptly.
    pub fn cancelled(what: &str) -> Self {
        Self::new(499, format!("{what} request was cancelled")).with_code(Code::Cancelled)
    }
}

/// `Error::cancelled` once the request behind `flag` went away.
pub fn check_cancelled(flag: &std::sync::atomic::AtomicBool, what: &str) -> Result<()> {
    if flag.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(Error::cancelled(what));
    }
    Ok(())
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        // The helpers that name a file (`evidence::named`) keep an `Error`
        // with its code in the I/O error, whose kind their callers match.
        error
            .downcast::<Self>()
            .unwrap_or_else(|error| match error.kind() {
                ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                    Self::storage(format!("{error}. Free disk space, then repeat the call."))
                }
                _ => Self::new(500, error.to_string()),
            })
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::bad(error.to_string())
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            Json(self),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reason_codes_match_the_embedded_offline_contract() {
        let codes = [
            Code::Unspecified,
            Code::InvalidRequest,
            Code::StateConflict,
            Code::ProtocolError,
            Code::StaleGeneration,
            Code::TargetUnavailable,
            Code::DependencyUnavailable,
            Code::ResourceLimit,
            Code::Timeout,
            Code::Cancelled,
            Code::CommandOutcomeUnknown,
            Code::ApplicationFailed,
            Code::IdleBackend,
            Code::NativeCaptureUnavailable,
            Code::DebuggerUnavailable,
            Code::ArtifactIntegrity,
            Code::EvidenceUnavailable,
            Code::IndexUnavailable,
            Code::StorageFailed,
            Code::ConfirmationRequired,
            Code::DialogOpen,
            Code::SessionEnded,
        ];
        assert_eq!(
            serde_json::to_value(codes).unwrap(),
            crate::validation::SPEC["components"]["schemas"]["ErrorCode"]["enum"]
        );
    }
    #[test]
    fn legacy_text_and_status_do_not_classify_reasons() {
        let error = Error::new(408, "secret: cancelled stale target timed out");
        assert_eq!(error.status, 408);
        assert_eq!(
            error.to_string(),
            "secret: cancelled stale target timed out"
        );
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            json!({
                "error":"secret: cancelled stale target timed out", "code":"unspecified", "details":{}
            })
        );
    }
    #[test]
    fn an_io_error_keeps_the_kind_and_the_code_it_was_given() {
        use std::{io, path::Path};
        let kept = crate::evidence::named(
            Path::new("/session/artifacts/blobs/a.bin"),
            io::ErrorKind::NotFound.into(),
        );
        assert_eq!(kept.kind(), io::ErrorKind::NotFound);
        let error = Error::from(kept);
        assert_eq!(error.status, 500);
        assert_eq!(error.reason.code, Code::EvidenceUnavailable);
        assert!(error.message.starts_with("blobs/a.bin is missing."));
        // Without a file only a full disk is something to put right.
        let full = Error::from(io::Error::from(io::ErrorKind::StorageFull));
        assert_eq!(full.reason.code, Code::StorageFailed);
        assert!(full.message.contains("Free disk space"), "{full}");
        let other = Error::from(io::Error::other("a broken pipe"));
        assert_eq!(other.reason.code, Code::Unspecified);
        assert_eq!(other.message, "a broken pipe");
    }
    #[test]
    fn cause_annotation_preserves_existing_public_error_code() {
        for cause in [Cause::Timeout, Cause::Disconnected] {
            let error = Error::conflict("private diagnostic")
                .with_reason(Reason::new(Code::StateConflict).with_cause(cause));
            assert_eq!(error.status, 409);
            assert_eq!(error.reason.code, Code::StateConflict);
            let value = serde_json::to_value(error).unwrap();
            assert_eq!(value["code"], "state_conflict");
            assert!(value["details"]["cause"].is_string());
            assert!(value["details"].get("phase").is_none());
        }
    }
    #[test]
    fn details_are_bounded_and_separate_from_human_text() {
        let error =
            Error::conflict("private diagnostic").with_reason(Reason::uncertain(Cause::Timeout));
        let value = serde_json::to_value(error).unwrap();
        assert_eq!(
            value["details"],
            json!({"phase":"command_exchange","cause":"timeout"})
        );
        assert_eq!(value["code"], "command_outcome_unknown");
        assert!(value.get("retryable").is_none());
        assert!(!value["details"].to_string().contains("private"));
    }
}
