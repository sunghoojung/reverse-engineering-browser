//! Refusals that name the caller's next step: a session_id that no longer
//! names the open connection, a connection already open, and a document that
//! went stale or that this connection never selected.
use super::session::Session;
use crate::error::{Code, Reason};
use serde_json::{Value, json};

pub(super) const SESSION_CHANGED: &str = "Native console session changed: session_id does not name the open Console connection. \
     Read get_native_console for the current session_id. No command was sent.";

/// A disposable Console session that cannot start: what is missing, which
/// release has it and what works without it.
pub(super) const HELPER_MISSING: &str = "The Console helper is missing from this copy of Origin Trace. Releases from v0.3.0 on include it, so install \
     Origin Trace again (in a checkout, run make native-console-build). Captured evidence can be read without it.";
pub(super) const BROWSER_MISSING: &str = "The Console needs Brave Browser Development, and this window has none. Releases from v0.3.0 on include it: start a \
     live session from the app, or set REB_BRAVE_BINARY to it. Captured evidence can be read without it.";
/// The pipe to the browser broke.
pub(super) const BROWSER_LOST: &str = "The Console lost its browser: the browser or the Console helper closed. Connect again, or start a new capture if \
     this was its live Console; what was captured is kept. A browser that ends this way at once each time has no Console: \
     Brave Browser Development has one from v0.3.0 on.";

pub(super) fn already_open(open: &Session) -> String {
    if open.live {
        format!(
            "A live Console connection is already open (session_id {}, document {}). To use another document, send stop with that session_id, then connect_live with the new target_id.",
            open.id,
            open.live_target
                .map(|target| target.to_string())
                .unwrap_or_else(|| "none".into())
        )
    } else {
        format!(
            "A disposable Console session is already open (session_id {}). Send stop with that session_id first.",
            open.id
        )
    }
}

pub(super) fn stale_message(target: u64) -> String {
    format!(
        "Selected document changed: document {target} was replaced or closed (navigation, reload or frame removal), which ended its authorization. Read get_native_console for current ids, then send stop and connect_live with the new document's id."
    )
}

/// The same for a command that was sent. Only the browser knows whether it had
/// begun when its document went, so its own words follow.
pub(super) fn stale_answer(target: u64, said: &str) -> String {
    format!("{} The browser's answer: {said}.", stale_message(target))
}

pub(super) fn stale_document(session: &str, target: u64) -> Value {
    let mut result = json!({
        "contract_version": 2,
        "session_id": session,
        "state": "ready",
        "status": "stale_target",
        "type": "undefined",
        "text": format!("{} Nothing was run.", stale_message(target)),
    });
    Reason::new(Code::TargetUnavailable).annotate(&mut result);
    result
}

// A live connection runs commands only in the one document connect_live
// selected. Another id is refused before the wire, never remapped.
pub(super) fn not_selected(session: &Session, target: u64) -> Value {
    if session.live_target.is_none()
        && let Some(stale) = session.stale_target
    {
        return stale_document(&session.id, stale);
    }
    let mut result = json!({
        "contract_version": 2,
        "session_id": session.id,
        "state": "ready",
        "status": "stale_target",
        "type": "undefined",
        "text": format!(
            "Selected document changed: document {target} is not the document this connection selected ({}). Live commands run only in the connect_live document; to use {target}, send stop, then connect_live with target_id {target}. Nothing was run.",
            session.live_target.map(|id| id.to_string()).unwrap_or_else(|| "none".into())
        ),
    });
    Reason::new(Code::TargetUnavailable).annotate(&mut result);
    result
}
