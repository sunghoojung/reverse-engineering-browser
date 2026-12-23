//! Commands from the socket, the identity guards in front of them, and the
//! outcome each one reports.

use super::{
    Breakpoint, BreakpointKind, Engine, FIXTURE_SCRIPT_ID, FIXTURE_SCRIPT_URL, Pause, expressions,
    pause_view::value_of,
};
use crate::{
    native_debugger_pause::{
        BREAKPOINT_LIMIT, PROPERTY_PAGE, PROPERTY_PAGE_LIMIT, VALUE_TEXT_BYTES,
        wire::{
            OP_EVALUATE_ON_FRAME, OP_GET_PROPERTIES, OP_PAUSE, OP_PAUSE_ON_EXCEPTIONS,
            OP_RELEASE_DOCUMENT, OP_RELEASE_LEASE, OP_REMOVE_BREAKPOINT, OP_RESUME,
            OP_SELECT_DOCUMENT, OP_SET_BREAKPOINT, OP_STEP_INTO, OP_STEP_OUT, OP_STEP_OVER, Status,
        },
    },
    validation,
};
use serde_json::{Value, json};

const UNCONFIRMED: &str = "confirm_pause must be true.";

pub(in crate::native_debugger_pause) struct Outcome {
    pub(in crate::native_debugger_pause) status: Status,
    pub(in crate::native_debugger_pause) reason: Option<String>,
    pub(in crate::native_debugger_pause) resumed: bool,
    pub(in crate::native_debugger_pause) breakpoint: Value,
    pub(in crate::native_debugger_pause) value: Value,
    pub(in crate::native_debugger_pause) properties: Value,
}

impl Outcome {
    fn new(status: Status) -> Self {
        Self {
            status,
            reason: None,
            resumed: false,
            breakpoint: Value::Null,
            value: Value::Null,
            properties: Value::Null,
        }
    }
    fn ok() -> Self {
        Self::new(Status::Ok)
    }
    /// Refused, and why in words.
    fn refused(status: Status, reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
            ..Self::new(status)
        }
    }
}

impl Engine {
    /// One command from the socket. `target` and `lease` come from the frame
    /// header; `body` is the action object the backend validated.
    ///
    /// The order of the two identity guards is the contract's: a document
    /// that no longer exists is `stale_document` whatever this connection
    /// selected, and only a document that still exists can be reported as
    /// not authorized. Looking a target up has no side effect, so this order
    /// costs nothing and answers the more specific thing.
    pub(in crate::native_debugger_pause) fn command(
        &mut self,
        op: u16,
        target: u64,
        lease: u64,
        body: &Value,
    ) -> Outcome {
        if !self.documents.iter().any(|document| document.id == target) {
            return Outcome::refused(
                Status::StaleDocument,
                "No page has a document with that id. List the documents again.",
            );
        }
        if op != OP_SELECT_DOCUMENT && self.authorized != Some(target) {
            let selected = if self.authorized.is_some() {
                "Another document is selected."
            } else {
                "No document is selected."
            };
            return Outcome::refused(Status::NotAuthorized, selected);
        }
        if op == OP_RESUME && lease == 0 {
            return self.take_pause_back();
        }
        let needs_pause = matches!(
            op,
            OP_RESUME
                | OP_STEP_OVER
                | OP_STEP_INTO
                | OP_STEP_OUT
                | OP_RELEASE_LEASE
                | OP_EVALUATE_ON_FRAME
                | OP_GET_PROPERTIES
        );
        if needs_pause {
            let Some(pause) = &self.pause else {
                let reason = if self.pause_on_next {
                    "The page is not paused. A pause is waiting: resume without a lease_id takes it back."
                } else {
                    "The page is not paused."
                };
                return Outcome::refused(Status::NotPaused, reason);
            };
            if pause.lease != lease {
                return Outcome::refused(
                    Status::StaleLease,
                    "That lease has ended. The page is paused again under another one.",
                );
            }
        }
        let confirmed = body["confirm_pause"] == json!(true);
        match op {
            OP_SELECT_DOCUMENT => {
                if !confirmed {
                    return Outcome::refused(Status::InvalidInput, UNCONFIRMED);
                }
                // Selecting a second document replaces the first, which is
                // resumed and fully disarmed before this one is armed. The
                // reply is the new selection's own state, which is what a
                // fresh session in the browser answers: nothing paused, no
                // lease, and `resumed` false. The state names the document
                // that was let go in `replaced_document`.
                // Selecting the document that is already selected is not a
                // replacement: the authorization, its breakpoints, the pause
                // and its lease all survive, and the reply describes that
                // session.
                if self.authorized == Some(target) {
                    return Outcome::ok();
                }
                let replaced = self.authorized;
                if replaced.is_some() {
                    self.clear("replaced");
                }
                self.authorized = Some(target);
                // The one trace a client of the first document finds: its
                // selection is gone because another took its place.
                self.replaced = replaced;
                // A fresh session: no lease, nothing ended. `last_clear`
                // describes the authorization being read, and this one has
                // not ended.
                self.lease = None;
                self.last_clear = None;
                Outcome::ok()
            }
            OP_RELEASE_DOCUMENT => {
                let was_paused = self.pause.is_some();
                self.clear("released");
                let mut outcome = Outcome::ok();
                outcome.resumed = was_paused;
                outcome
            }
            OP_SET_BREAKPOINT => {
                if !confirmed {
                    return Outcome::refused(Status::InvalidInput, UNCONFIRMED);
                }
                self.add_breakpoint(body)
            }
            OP_REMOVE_BREAKPOINT => {
                let id = body["breakpoint_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                match self
                    .breakpoints
                    .iter()
                    .position(|breakpoint| breakpoint.id.to_string() == id)
                {
                    Some(index) => {
                        // The row is gone; the reply says only that it was
                        // removed, which is what the browser answers.
                        self.breakpoints.remove(index);
                        Outcome::ok()
                    }
                    None => Outcome::refused(
                        Status::UnknownBreakpoint,
                        "This document has no breakpoint with that id.",
                    ),
                }
            }
            OP_PAUSE_ON_EXCEPTIONS => {
                if !confirmed {
                    return Outcome::refused(Status::InvalidInput, UNCONFIRMED);
                }
                self.exceptions = match body["mode"].as_str() {
                    Some("uncaught") => "uncaught",
                    Some("all") => "all",
                    _ => "none",
                };
                Outcome::ok()
            }
            OP_PAUSE => {
                if !confirmed {
                    return Outcome::refused(Status::InvalidInput, UNCONFIRMED);
                }
                self.pause_on_next = self.pause.is_none();
                Outcome::ok()
            }
            OP_RESUME => {
                self.resume_execution();
                let mut outcome = Outcome::ok();
                outcome.resumed = true;
                outcome
            }
            OP_STEP_OVER | OP_STEP_INTO | OP_STEP_OUT => {
                let depth = self.stack.len();
                self.step = Some(match op {
                    OP_STEP_INTO => ("into", 0),
                    OP_STEP_OUT => ("out", depth),
                    _ => ("over", depth),
                });
                self.resume_execution();
                let mut outcome = Outcome::ok();
                outcome.resumed = true;
                outcome
            }
            OP_RELEASE_LEASE => {
                self.pause = None;
                self.stack.clear();
                self.finished = true;
                self.step = None;
                if let Some(lease) = &mut self.lease {
                    lease.state = "released";
                }
                let mut outcome = Outcome::ok();
                outcome.resumed = true;
                outcome
            }
            OP_EVALUATE_ON_FRAME => self.evaluate_command(body),
            OP_GET_PROPERTIES => self.properties_command(body),
            _ => Outcome::refused(Status::Malformed, "This browser has no such command."),
        }
    }

    /// A `resume` that names no lease: only a pause that was asked for and has
    /// not stopped the page. The breakpoints stay.
    fn take_pause_back(&mut self) -> Outcome {
        if self.pause.is_some() {
            return Outcome::refused(
                Status::StaleLease,
                "The page has stopped. Name the lease of the stop.",
            );
        }
        if !std::mem::take(&mut self.pause_on_next) {
            return Outcome::refused(
                Status::NotPaused,
                "The page is not paused, and no pause is waiting.",
            );
        }
        let mut outcome = Outcome::ok();
        outcome.reason =
            Some("The waiting pause was taken back. The page had not stopped.".to_owned());
        outcome
    }

    fn add_breakpoint(&mut self, body: &Value) -> Outcome {
        if self.breakpoints.len() >= BREAKPOINT_LIMIT {
            return Outcome::refused(
                Status::Limit,
                format!(
                    "This document already has {BREAKPOINT_LIMIT} breakpoints. Remove one first."
                ),
            );
        }
        let text = |field: &str| body[field].as_str().map(str::to_owned);
        let number = |field: &str| u32::try_from(body[field].as_u64().unwrap_or_default()).ok();
        let kind = if body.get("log_message").is_some() {
            BreakpointKind::Logpoint
        } else if body.get("condition").is_some() {
            BreakpointKind::Conditional
        } else {
            BreakpointKind::Line
        };
        // V8 would take any condition, and one that cannot run simply never
        // stops the page. The browser asks it to compile the text first.
        if let Some(Err(error)) = text("condition").map(|source| expressions::compiles(&source)) {
            return Outcome::refused(Status::InvalidInput, format!("SyntaxError: {error}"));
        }
        let url = text("url");
        let script_id = match &url {
            None => number("script_id").unwrap_or_default(),
            Some(url) if url == FIXTURE_SCRIPT_URL => FIXTURE_SCRIPT_ID,
            // No script of that URL yet.
            Some(_) => 0,
        };
        let id = self.next_breakpoint;
        self.next_breakpoint += 1;
        let breakpoint = Breakpoint {
            id,
            kind,
            url,
            script_id,
            line: number("line").unwrap_or_default(),
            column: number("column").unwrap_or_default(),
            condition: text("condition"),
            log_message: text("log_message"),
            condition_error: None,
            hits: 0,
        };
        let mut outcome = Outcome::ok();
        outcome.breakpoint = breakpoint.value();
        self.breakpoints.push(breakpoint);
        outcome
    }

    /// Answers the command now and lets the page run on the next tick, which
    /// is why a step reply says the page resumed and carries no new pause.
    pub(super) fn resume_execution(&mut self) {
        self.pause = None;
        if let Some(lease) = &mut self.lease
            && lease.state == "active"
        {
            lease.state = "released";
        }
        self.running = true;
    }

    fn evaluate_command(&mut self, body: &Value) -> Outcome {
        let index = usize::try_from(body["call_frame_index"].as_u64().unwrap_or_default())
            .unwrap_or(usize::MAX);
        let frames = self.pause.as_ref().map_or(0, |pause| pause.frames.len());
        if index >= frames {
            return Outcome::refused(
                Status::Limit,
                format!("This pause has {frames} call frames."),
            );
        }
        let expression = body["expression"].as_str().unwrap_or_default().to_owned();
        let result = self.evaluate_in_frame(index, &expression, true);
        // An assignment changes the page, so the frames and scope objects are
        // rebuilt before the next read of them.
        if let Some(pause) = self.pause.take() {
            let (new_frames, objects) = self.build_pause(None);
            self.pause = Some(Pause {
                frames: new_frames,
                objects,
                ..pause
            });
        }
        let mut outcome = Outcome::ok();
        match result {
            Ok(value) => {
                outcome.value = value_of(&value);
                outcome.value["threw"] = json!(false);
            }
            Err(message) => {
                outcome.status = Status::EvaluationError;
                outcome.value = json!({
                    "kind": "error",
                    "text": validation::truncate(&message, VALUE_TEXT_BYTES),
                    "truncated": false,
                    "object_id": Value::Null,
                    "threw": true,
                });
            }
        }
        outcome
    }

    fn properties_command(&mut self, body: &Value) -> Outcome {
        let id: u64 = body["object_id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .unwrap_or_default();
        let offset =
            usize::try_from(body["offset"].as_u64().unwrap_or_default()).unwrap_or(usize::MAX);
        let Some(pause) = &self.pause else {
            return Outcome::refused(Status::NotPaused, "The page is not paused.");
        };
        let Some(object) = pause.objects.get(&id) else {
            return Outcome::refused(
                Status::UnknownObject,
                "No object of this pause has that id. Ids end with the pause they came from.",
            );
        };
        let limit = body["limit"]
            .as_u64()
            .and_then(|limit| usize::try_from(limit).ok())
            .unwrap_or(PROPERTY_PAGE)
            .clamp(1, PROPERTY_PAGE_LIMIT);
        let total = object.total();
        let page = object.page(offset, limit);
        let next = offset.saturating_add(page.len());
        let mut outcome = Outcome::ok();
        outcome.properties = json!({
            "object_id": id.to_string(),
            "offset": offset.min(total),
            "next_offset": (next < total).then(|| next.to_string()),
            "total": total,
            "items": page,
        });
        outcome
    }
}
