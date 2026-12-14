//! Refusals that name the caller's next step: a session_id that no longer
//! names the open connection, a connection already open, and a document that
//! went stale or that this connection never selected.
use super::session::Session;
use crate::error::{Code, Reason};
use serde_json::{Value, json};

pub(super) const SESSION_CHANGED: &str = "Native console session changed: session_id does not name the open Console connection. \
     Read get_native_console for the current session_id. No command was sent.";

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
        "Selected document changed: document {target} was replaced or closed (navigation, reload or frame removal), which ended its authorization. Read get_native_console for current ids, then send stop and connect_live with the new document's id. Nothing was run."
    )
}

pub(super) fn stale_document(session: &str, target: u64) -> Value {
    let mut result = json!({
        "contract_version": 2,
        "session_id": session,
        "state": "ready",
        "status": "stale_target",
        "type": "undefined",
        "text": stale_message(target),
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
