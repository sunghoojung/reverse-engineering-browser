//! Native debugger observations and the Console's document-start output.

use super::{App, Query};
use crate::{
    browser_page, capture,
    error::{Code, Error, Result},
    validation,
};
use serde_json::{Value, json};
use std::time::Duration;

/// How long a read of the debugger's state waits for the Console to list the
/// documents again. Past it the last list serves.
const CONSOLE_WAIT: Duration = Duration::from_secs(1);

/// Why the Console is held up, when a dialog is what holds it.
fn held_by(dialog: &Value) -> String {
    let kind = dialog["kind"].as_str().unwrap_or("browser");
    if kind == "browser" {
        let note = dialog["note"].as_str();
        let note = note.unwrap_or("Only the researcher can answer it.");
        return format!(" A dialog of the browser itself is open. {note}");
    }
    format!(
        " The page has a dialog open ({kind}): answer it (browser_action answer_dialog), and the Console answers again."
    )
}

/// Whether something of the capture browser is waited for, which a dialog in it
/// may be holding. The disposable browser of a session is another one.
fn waits_for_the_capture(state: &Value) -> bool {
    state["document_source"] == "live_capture"
        && (state["busy"] == true || state["command"].is_object())
}

/// The state with the open dialog in it, and in its message what the dialog
/// holds up.
fn with_dialog(mut state: Value, dialog: Value) -> Value {
    let message = state["message"].as_str().unwrap_or_default();
    let held = match dialog["kind"].as_str() {
        // The command went to one page, and the dialog may be another one's.
        Some(kind) if kind != "browser" && state["busy"] != true => format!(
            " A page has a dialog open ({kind}). A command for that page waits until the dialog is answered (browser_action answer_dialog)."
        ),
        _ => held_by(&dialog),
    };
    state["message"] = json!(format!("{message}{held}"));
    state["dialog"] = dialog;
    state
}

impl App {
    /// The Console's state, with the open dialog named while a command runs or
    /// the browser does not answer. Only then is one looked for: the search
    /// reads the browser's accessibility tree.
    pub(super) async fn native_console_route(&self) -> Value {
        let state = self.native_console.state().await;
        if !waits_for_the_capture(&state) {
            return state;
        }
        match self.live_browser.dialog().await {
            Some(dialog) => with_dialog(state, dialog),
            None => state,
        }
    }
    pub(super) async fn native_console_action(&self, request: &Value) -> Result<Value> {
        let error = match self.native_console.action(request).await {
            Err(error) if error.status == 504 => error,
            result => return result,
        };
        Err(match self.live_browser.dialog().await {
            Some(dialog) => {
                let from_page = dialog["kind"] != "browser";
                let error = error.with_note(&held_by(&dialog));
                // A command whose outcome is unknown stays that.
                if from_page && error.reason.code == Code::Timeout {
                    error.with_code(Code::DialogOpen)
                } else {
                    error
                }
            }
            None => error,
        })
    }
    /// One browser action, which says when the page is paused in the debugger:
    /// it runs nothing then, so an input waits for the page to go on.
    pub(super) async fn browser_action_route(&self, request: &Value) -> Result<Value> {
        validation::schema("BrowserAction", request, 400)?;
        self.live_only("No browser was changed.")?;
        let recording = self.lifecycle.state() == capture::State::Running;
        let mut result = self.live_browser.browser_action(request, recording).await?;
        if self.native_debugger_pause.is_on() {
            let pause = self.native_debugger_pause.clone();
            let state = tokio::task::spawn_blocking(move || pause.state()).await;
            if state.is_ok_and(|state| state["paused"] == true) {
                browser_page::note_paused(&mut result);
            }
        }
        Ok(result)
    }
    pub(super) async fn native_debugger_route(&self, q: Query) -> Result<Value> {
        let query = native_debugger_query(&q)?;
        // The peer exchange blocks, like the live Wasm read. It and the
        // Console's listing wait for the browser side by side: a page that
        // answers neither must not hold back what the debugger knows of it.
        let pause = self.native_debugger_pause.clone();
        let (console, pausing) = tokio::join!(
            self.native_console.state_within(CONSOLE_WAIT),
            tokio::task::spawn_blocking(move || pause.state()),
        );
        let pausing = pausing.map_err(|_| Error::new(500, "Native debugger state read failed"))?;
        let watch = self.native_console.watch();
        let (store, indexes) = (self.options.store.clone(), self.indexes.clone());
        tokio::task::spawn_blocking(move || {
            crate::native_debugger::state(&store, &indexes, &console, watch, &query, pausing)
        })
        .await
        .map_err(|_| Error::new(500, "Native debugger state read failed"))?
    }
    pub(super) async fn document_start_route(&self, q: Query) -> Result<Value> {
        if q.0.keys().any(|key| key != "after_sequence") {
            return Err(Error::bad(
                "Document-start reads take only an optional after_sequence cursor",
            ));
        }
        // A misspelled cursor must fail rather than silently replay the
        // whole retained page as if it were new output.
        let after = match q.one("after_sequence")? {
            Some(value) => {
                validation::canonical(&json!(value), 64, false, "Document-start output cursor")?
            }
            None => 0,
        };
        self.native_console.document_start(after).await
    }
}

/// `get_native_debugger` filters: one record type, one native frame
/// named by all three identities, and a backward byte cursor.
fn native_debugger_query(q: &Query) -> Result<crate::debugger_observation::Query> {
    use crate::debugger_observation::{
        PAGE, PAUSE_TYPES, Query as Observations, RECENT, TYPES, Thread, known,
    };
    q.only(
        &[
            "type",
            "session_id",
            "process_id",
            "frame_id",
            "before",
            "limit",
        ],
        &[],
    )?;
    let kind = match q.one("type")? {
        Some(kind) => Some(known(kind).ok_or_else(|| {
            Error::bad(format!(
                "type must be one of {}, {}",
                TYPES.join(", "),
                PAUSE_TYPES.join(", ")
            ))
        })?),
        None => None,
    };
    let thread = match ["session_id", "process_id", "frame_id"].map(|key| q.0.contains_key(key)) {
        [false, false, false] => None,
        [true, true, true] => Some(Thread {
            session: q.number("session_id", None, 64, true)?,
            process: q.number("process_id", None, 32, true)?,
            frame: q.number("frame_id", None, 64, true)?,
        }),
        _ => {
            return Err(Error::bad(
                "A thread scope names session_id, process_id and frame_id together",
            ));
        }
    };
    let before = match q.one("before")? {
        Some(_) => Some(q.number("before", None, 64, false)?),
        None => None,
    };
    Ok(Observations {
        kind,
        thread,
        before,
        limit: q.limit(RECENT, PAGE)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page's dialog holds a running command, and a reader of the state alone
    /// has to learn that from it.
    #[test]
    fn a_dialog_is_named_while_a_command_waits() {
        let told = "Commands run in the live capture.";
        let state = |more: Value| {
            let mut state = json!({"contract_version":2,"available":true,"state":"ready",
                "session_id":"5","document_source":"live_capture","message":told});
            state
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            state
        };
        let running = state(json!({"command":{"status":"running","request_id":"7"}}));
        let busy = state(json!({"busy":true}));
        assert!(waits_for_the_capture(&running));
        assert!(waits_for_the_capture(&busy));
        assert!(!waits_for_the_capture(&state(json!({}))));
        // The capture browser's dialog holds no command of a disposable one.
        let mut disposable = running.clone();
        disposable
            .as_object_mut()
            .unwrap()
            .remove("document_source");
        assert!(!waits_for_the_capture(&disposable));

        let confirm = json!({"kind":"confirm","blocks_input":true,"title":"a.test says"});
        let named = with_dialog(running.clone(), confirm.clone());
        validation::schema("NativeConsoleState", &named, 500).unwrap();
        assert_eq!(named["dialog"], confirm);
        assert_eq!(named["command"], running["command"]);
        assert_eq!(
            named["message"],
            format!(
                "{told} A page has a dialog open (confirm). A command for that page waits until the dialog is answered (browser_action answer_dialog)."
            )
        );
        let named = with_dialog(busy, confirm);
        let message = named["message"].as_str().unwrap();
        assert!(message.ends_with("answer_dialog), and the Console answers again."));
        // The browser's own dialog waits for the researcher.
        let own = json!({"kind":"browser","blocks_input":false});
        let named = with_dialog(running, own);
        let message = named["message"].as_str().unwrap();
        assert!(message.ends_with("Only the researcher can answer it."));
    }
}
