//! The pause, scope and state views a state read answers with.

use super::{
    Breakpoint, Engine, FIXTURE_SCRIPT_ID, Lease, Object, Pause, Row,
    program::{Inst, PROGRAM, Val},
};
use crate::{
    native_debugger_pause::{
        ACTIVE_INDICATION, FRAME_LIMIT, NAME_BYTES, OBJECT_LIMIT, VALUE_TEXT_BYTES,
    },
    validation,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

impl Engine {
    pub(super) fn enter_pause(
        &mut self,
        reason: &'static str,
        breakpoint_id: u64,
        synthetic: Option<(&'static str, u32)>,
    ) {
        let lease = self.next_lease;
        self.next_lease += 1;
        // The lease starts here, at the pause, not when a client first asks.
        self.lease = Some(Lease {
            id: lease,
            state: "active",
            started: Instant::now(),
            limit_ms: self.lease_limit_ms,
        });
        let (frames, objects) = self.build_pause(synthetic);
        self.pause = Some(Pause {
            reason,
            breakpoint_id,
            lease,
            frames,
            objects,
        });
    }

    pub(super) fn build_pause(
        &self,
        synthetic: Option<(&'static str, u32)>,
    ) -> (Vec<Value>, BTreeMap<u64, Object>) {
        let mut objects: BTreeMap<u64, Object> = BTreeMap::new();
        let mut next_id = 1u64;
        let global_id = next_id;
        next_id += 1;
        let global = self.object_of(&self.globals, &mut next_id, &mut objects);
        objects.insert(global_id, global);

        let mut frames = Vec::new();
        for frame in self.stack.iter().rev() {
            // Both bounds are the contract's: a deeper stack is truncated and
            // said to be, and a frame past the live-object bound gets no
            // scope rather than an id the peer could not answer for.
            if frames.len() >= FRAME_LIMIT || objects.len() >= OBJECT_LIMIT {
                break;
            }
            let local_id = next_id;
            next_id += 1;
            let local = self.object_of(&frame.env, &mut next_id, &mut objects);
            objects.insert(local_id, local);
            let function = PROGRAM[frame.function].name;
            let (name, line) = match (frames.is_empty(), synthetic) {
                (true, Some((name, line))) => (name, line),
                _ => (
                    function,
                    PROGRAM[frame.function]
                        .code
                        .get(frame.pc)
                        .map_or(0, Inst::line),
                ),
            };
            frames.push(json!({
                "index": frames.len(),
                "function_name": validation::truncate(name, NAME_BYTES),
                "script_id": FIXTURE_SCRIPT_ID,
                "line": line,
                "column": 2,
                "this_object_id": Value::Null,
                "scopes": [
                    {"type": "local", "name": validation::truncate(function, NAME_BYTES),
                     "object_id": local_id.to_string()},
                    {"type": "global", "object_id": global_id.to_string()},
                ],
            }));
        }
        (frames, objects)
    }

    /// One scope as rows. A value that holds others gets its own id, so the
    /// interface can open it.
    fn object_of(
        &self,
        env: &BTreeMap<String, Val>,
        next_id: &mut u64,
        objects: &mut BTreeMap<u64, Object>,
    ) -> Object {
        let mut open = |object: Object| {
            let id = *next_id;
            *next_id += 1;
            objects.insert(id, object);
            id
        };
        let row = |slot, name: &str, value, child| Row {
            slot,
            name: name.to_owned(),
            value,
            child,
        };
        let mut rows = Vec::new();
        for (name, value) in env {
            // Hidden loop cursors are this peer's bookkeeping, not page state.
            if name.starts_with('#') {
                continue;
            }
            let child = match value {
                Val::Arr(items) => Some(open(Object::Array(items.clone()))),
                Val::Map(entries) => {
                    let listed = entries.iter().enumerate().map(|(index, (key, value))| {
                        let entry = Val::Str(format!("{key} => {value}"));
                        row("internal", &index.to_string(), entry, None)
                    });
                    let listed = open(Object::Rows(listed.collect()));
                    let entries = Val::Arr(entries.iter().map(|(_, value)| *value).collect());
                    let slot = row("internal", "[[Entries]]", entries, Some(listed));
                    Some(open(Object::Rows(vec![slot])))
                }
                _ => None,
            };
            rows.push(row("own", name, value.clone(), child));
        }
        Object::Rows(rows)
    }

    fn pause_value(&self) -> Value {
        let Some(pause) = &self.pause else {
            return Value::Null;
        };
        json!({
            "reason": pause.reason,
            "note": Value::Null,
            "breakpoint_id": (pause.breakpoint_id != 0)
                .then(|| pause.breakpoint_id.to_string()),
            "lease_id": pause.lease.to_string(),
            "frames_recorded": pause.frames.len(),
            // The fixture's program is called from a timer, as a page's is.
            "async_frames": 1,
            "async_truncated": false,
            "async_stack": [{"cause": "setTimeout", "function_name": "start",
                "script_id": FIXTURE_SCRIPT_ID, "line": 11, "column": 0}],
            "exception": (pause.reason == "exception").then(|| json!({
                "kind": "object", "text": "Error: fixture", "truncated": false,
                "object_id": Value::Null, "threw": true, "uncaught": true})),
            "frames_truncated": self.stack.len() > FRAME_LIMIT,
            // This fixture's stack is small enough to always fit the reply
            // bound; the browser leaves the frames out of a deep pause and
            // says so here.
            "frames_omitted": false,
            "frames": pause.frames,
        })
    }

    pub fn state_value(&self) -> Value {
        json!({
            // The page can always tell, so the state says so wherever it is on.
            "active_indication": self.authorized.map(|_| ACTIVE_INDICATION),
            "quiet_mode": self.quiet_mode,
            "document": self.authorized.and_then(|id| {
                self.documents.iter().find(|document| document.id == id).map(|document| {
                    json!({"target_id": id.to_string(),
                        "frame": if document.child { "child" } else { "top" }})
                })
            }),
            "last_clear": self.last_clear,
            "replaced_document": self.replaced.map(|id| id.to_string()),
            "renderer": self.authorized.map(|_| "answering"),
            "exceptions": self.exceptions,
            "breakpoints": self.breakpoints.iter().map(Breakpoint::value)
                .collect::<Vec<Value>>(),
            "lease": self.lease.as_ref().map(Lease::value),
            "paused": self.pause.is_some(),
            "pause_pending": self.pause_on_next,
            "stopped_elsewhere": false,
            "pause": self.pause_value(),
        })
    }
}

impl Row {
    pub(super) fn value(&self) -> Value {
        let mut row = value_of(&self.value);
        row["slot"] = json!(self.slot);
        row["name"] = json!(validation::truncate(&self.name, NAME_BYTES));
        if self.name.len() > NAME_BYTES {
            row["name_truncated"] = json!(true);
        }
        row["object_id"] = json!(self.child.map(|id| id.to_string()));
        row
    }
}

/// What a value and a row of an object say alike.
pub(super) fn value_of(value: &Val) -> Value {
    let text = value.text();
    let mut shown = json!({
        "kind": value.kind(),
        "text": validation::truncate(&text, VALUE_TEXT_BYTES),
        "truncated": text.len() > VALUE_TEXT_BYTES,
        "object_id": Value::Null,
    });
    if let Val::Torn(_, lone) = value {
        shown["lone_surrogates"] = json!(lone);
    }
    shown
}
