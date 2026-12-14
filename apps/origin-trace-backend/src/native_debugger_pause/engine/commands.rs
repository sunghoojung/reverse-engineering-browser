//! Commands from the socket, the identity guards in front of them, and the
//! outcome each one reports.

use super::{Breakpoint, BreakpointKind, Engine, Pause};
use crate::{
    native_debugger_pause::{
        BREAKPOINT_LIMIT, NAME_BYTES, PROPERTY_PAGE, VALUE_TEXT_BYTES,
        wire::{
            OP_EVALUATE_ON_FRAME, OP_GET_PROPERTIES, OP_PAUSE, OP_PAUSE_ON_EXCEPTIONS,
            OP_RELEASE_DOCUMENT, OP_RELEASE_LEASE, OP_REMOVE_BREAKPOINT, OP_RESUME,
            OP_SELECT_DOCUMENT, OP_SET_BREAKPOINT, OP_STEP_INTO, OP_STEP_OUT, OP_STEP_OVER, Status,
        },
    },
    validation,
};
use serde_json::{Value, json};

pub(in crate::native_debugger_pause) struct Outcome {
    pub(in crate::native_debugger_pause) status: Status,
    pub(in crate::native_debugger_pause) resumed: bool,
    pub(in crate::native_debugger_pause) breakpoint: Value,
    pub(in crate::native_debugger_pause) value: Value,
    pub(in crate::native_debugger_pause) properties: Value,
}

impl Outcome {
    fn new(status: Status) -> Self {
        Self {
            status,
            resumed: false,
            breakpoint: Value::Null,
            value: Value::Null,
            properties: Value::Null,
        }
    }
    fn ok() -> Self {
        Self::new(Status::Ok)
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
            return Outcome::new(Status::StaleDocument);
        }
        if op != OP_SELECT_DOCUMENT && self.authorized != Some(target) {
            return Outcome::new(Status::NotAuthorized);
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
                return Outcome::new(Status::NotPaused);
            };
            if pause.lease != lease {
                return Outcome::new(Status::StaleLease);
            }
        }
        let confirmed = body["confirm_pause"] == json!(true);
        match op {
            OP_SELECT_DOCUMENT => {
                if !confirmed {
                    return Outcome::new(Status::InvalidInput);
                }
                // Selecting a second document replaces the first, which is
                // resumed and fully disarmed before this one is armed. The
                // reply is the new selection's own state, which is what a
                // fresh session in the browser answers: nothing paused, no
                // lease, and `resumed` false. That the previous document was
                // let go is read from `last_clear`.
                // Selecting the document that is already selected is not a
                // replacement: the authorization, its breakpoints, the pause
                // and its lease all survive, and the reply describes that
                // session.
                if self.authorized == Some(target) {
                    return Outcome::ok();
                }
                if self.authorized.is_some() {
                    self.clear("replaced");
                }
                self.authorized = Some(target);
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
                    return Outcome::new(Status::InvalidInput);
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
                    None => Outcome::new(Status::UnknownBreakpoint),
                }
            }
            OP_PAUSE_ON_EXCEPTIONS => {
                if !confirmed {
                    return Outcome::new(Status::InvalidInput);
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
                    return Outcome::new(Status::InvalidInput);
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
            _ => Outcome::new(Status::Malformed),
        }
    }

    fn add_breakpoint(&mut self, body: &Value) -> Outcome {
        if self.breakpoints.len() >= BREAKPOINT_LIMIT {
            return Outcome::new(Status::Limit);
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
        // V8 takes any condition string and a condition it cannot evaluate
        // simply does not stop the page, so no condition is refused here
        // either. `should_pause` treats one this fixture cannot tokenize as
        // false, which is the same observable behaviour.
        let id = self.next_breakpoint;
        self.next_breakpoint += 1;
        let breakpoint = Breakpoint {
            id,
            kind,
            script_id: number("script_id").unwrap_or_default(),
            line: number("line").unwrap_or_default(),
            column: number("column").unwrap_or_default(),
            condition: text("condition"),
            log_message: text("log_message"),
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
            return Outcome::new(Status::Limit);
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
                let text = value.text();
                outcome.value = json!({
                    "kind": value.kind(),
                    "text": validation::truncate(&text, VALUE_TEXT_BYTES),
                    "truncated": text.len() > VALUE_TEXT_BYTES,
                    "object_id": Value::Null,
                    "threw": false,
                });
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
            return Outcome::new(Status::NotPaused);
        };
        let Some(object) = pause.objects.get(&id) else {
            return Outcome::new(Status::UnknownObject);
        };
        let total = object.properties.len();
        let page: Vec<Value> = object
            .properties
            .iter()
            .skip(offset)
            .take(PROPERTY_PAGE)
            .map(|(name, value, child)| {
                let text = value.text();
                json!({
                    "name": validation::truncate(name, NAME_BYTES),
                    "kind": value.kind(),
                    "text": validation::truncate(&text, VALUE_TEXT_BYTES),
                    "truncated": text.len() > VALUE_TEXT_BYTES,
                    "object_id": child.map(|id| id.to_string()),
                })
            })
            .collect();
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
