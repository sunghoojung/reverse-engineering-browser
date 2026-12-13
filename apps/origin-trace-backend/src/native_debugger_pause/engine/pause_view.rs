//! The pause, scope and state views a state read answers with.

use super::{
    Breakpoint, Engine, FIXTURE_SCRIPT_ID, Lease, Object, Pause,
    program::{Inst, PROGRAM, Val},
};
use crate::{
    native_debugger_pause::{
        ACTIVE_INDICATION, FRAME_LIMIT, NAME_BYTES, OBJECT_LIMIT, PROPERTY_LIMIT,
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

    /// One scope or array as a property list. An array property gets its own
    /// id so the interface can expand it; nothing deeper is allocated, which
    /// keeps the live-object count inside the contract's bound.
    fn object_of(
        &self,
        env: &BTreeMap<String, Val>,
        next_id: &mut u64,
        objects: &mut BTreeMap<u64, Object>,
    ) -> Object {
        let mut properties = Vec::new();
        for (name, value) in env {
            // Hidden loop cursors are this peer's bookkeeping, not page state.
            if name.starts_with('#') || properties.len() >= PROPERTY_LIMIT {
                continue;
            }
            let child = match value {
                Val::Arr(items) if objects.len() < OBJECT_LIMIT => {
                    let id = *next_id;
                    *next_id += 1;
                    let mut rows: Vec<(String, Val, Option<u64>)> = items
                        .iter()
                        .take(PROPERTY_LIMIT - 1)
                        .enumerate()
                        .map(|(index, item)| (index.to_string(), Val::Int(*item), None))
                        .collect();
                    rows.push(("length".into(), Val::Int(items.len() as i64), None));
                    objects.insert(id, Object { properties: rows });
                    Some(id)
                }
                _ => None,
            };
            properties.push((name.clone(), value.clone(), child));
        }
        Object { properties }
    }

    fn pause_value(&self) -> Value {
        let Some(pause) = &self.pause else {
            return Value::Null;
        };
        json!({
            "reason": pause.reason,
            "breakpoint_id": (pause.breakpoint_id != 0)
                .then(|| pause.breakpoint_id.to_string()),
            "lease_id": pause.lease.to_string(),
            "frames_recorded": pause.frames.len(),
            "async_frames": 0,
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
            "exceptions": self.exceptions,
            "breakpoints": self.breakpoints.iter().map(Breakpoint::value)
                .collect::<Vec<Value>>(),
            "lease": self.lease.as_ref().map(Lease::value),
            "paused": self.pause.is_some(),
            "pause": self.pause_value(),
        })
    }
}
