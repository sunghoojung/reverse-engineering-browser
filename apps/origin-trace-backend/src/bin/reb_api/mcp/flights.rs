//! Which calls of a connection run now and which wait. A client may send
//! several at once: reads run side by side, effects keep the order they were
//! sent in, and what stops another call passes it. `x-reb-mcp.calls` states
//! the rules and holds their numbers and lists.
use super::schema::PART;
use super::session::START_TOOL;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) struct Rules {
    reads: usize,
    waiting: usize,
    waiting_bytes: usize,
    own_order: BTreeSet<String>,
    at_once: BTreeMap<String, BTreeSet<String>>,
}

impl Rules {
    pub(super) fn of(spec: &Value, message_limit: usize) -> Result<Self, String> {
        let policy = &spec["x-reb-mcp"]["calls"];
        let count = |name: &str, most: u64| {
            policy[name]
                .as_u64()
                .filter(|count| (1..=most).contains(count))
                .map(|count| count as usize)
                .ok_or(format!("Unsupported MCP calls.{name}"))
        };
        let names = |list: &Value| {
            list.as_array()?
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Option<BTreeSet<_>>>()
        };
        Ok(Self {
            reads: count("reads_in_flight", 64)?,
            waiting: count("waiting_calls", 4096)?,
            waiting_bytes: message_limit,
            own_order: names(&policy["own_order"]).ok_or("Unsupported MCP calls.own_order")?,
            at_once: policy["at_once"]
                .as_object()
                .and_then(|operations| {
                    operations
                        .iter()
                        .map(|(operation, actions)| Some((operation.clone(), names(actions)?)))
                        .collect()
                })
                .ok_or("Unsupported MCP calls.at_once")?,
        })
    }

    /// `effects` says whether the call's operation has any.
    fn lane(&self, message: &Value, effects: bool) -> Lane {
        let Some(name) = tool(message) else {
            return Lane::Read;
        };
        if name == START_TOOL {
            return Lane::Start;
        }
        if effects && reads_kept(message) {
            return Lane::Kept;
        }
        if ends_session(message) {
            return Lane::End;
        }
        if !effects {
            return Lane::Read;
        }
        let action = action(message);
        if self
            .at_once
            .get(name)
            .is_some_and(|actions| actions.contains(action))
        {
            Lane::AtOnce
        } else if self.own_order.contains(name) {
            Lane::Own(name.to_owned())
        } else {
            Lane::Effect
        }
    }
}

/// The tool a message calls.
pub(super) fn tool(message: &Value) -> Option<&str> {
    (message["method"] == "tools/call")
        .then(|| message["params"]["name"].as_str())
        .flatten()
}

fn action(message: &Value) -> &str {
    message["params"]["arguments"]["body"]["action"]
        .as_str()
        .unwrap_or("")
}

pub(super) fn ends_session(message: &Value) -> bool {
    tool(message) == Some("session_action") && action(message) == "end" && !reads_kept(message)
}

#[derive(Clone, Debug, PartialEq)]
enum Lane {
    Read,
    /// Reads on in an answer that is kept here, and sends nothing.
    Kept,
    /// In order with every call that has effects.
    Effect,
    /// In order with the calls of this operation alone.
    Own(String),
    AtOnce,
    /// `start_live_session` and `session_action` end change the session of the
    /// calls after them, so those wait for it.
    Start,
    End,
}

impl Lane {
    fn has_effects(&self) -> bool {
        !matches!(self, Self::Read | Self::Kept)
    }
    fn changes_session(&self) -> bool {
        matches!(self, Self::Start | Self::End)
    }
}

/// Whether a call with effects only reads on in the answer of an earlier one.
fn reads_kept(message: &Value) -> bool {
    message["params"]["arguments"][PART].is_string()
}

pub(super) struct Call {
    /// Counts up in the order the calls were sent.
    pub(super) number: u64,
    pub(super) id: Value,
    pub(super) message: Value,
    bytes: usize,
    lane: Lane,
}

impl Call {
    pub(super) fn reads_kept(&self) -> bool {
        self.lane == Lane::Kept
    }
}

/// What stands for a call once it runs.
struct Running<H> {
    number: u64,
    id: Value,
    lane: Lane,
    handle: H,
    cancelled: bool,
}

/// What a cancellation has to do with the call it names.
#[derive(Debug, PartialEq)]
pub(super) enum Cancelled<H> {
    /// It waited, or there is no such call: nothing is left to do.
    Settled,
    /// It only reads, so it may be dropped.
    Drop(H),
    /// It has effects, which go on without it, so it runs to its end and holds
    /// the calls behind it until then. Only its answer is dropped.
    Finish(H),
}

/// The calls of one connection. `H` is what the caller holds of a running one.
pub(super) struct Flights<H> {
    rules: Rules,
    sent: u64,
    waiting: VecDeque<Call>,
    waiting_bytes: usize,
    running: Vec<Running<H>>,
}

impl<H: Clone> Flights<H> {
    pub(super) fn new(rules: Rules) -> Self {
        Self {
            rules,
            sent: 0,
            waiting: VecDeque::new(),
            waiting_bytes: 0,
            running: Vec::new(),
        }
    }

    /// Whether another message is read now. A full queue leaves the rest in
    /// the client's pipe: nothing is refused for being one too many.
    pub(super) fn has_room(&self) -> bool {
        self.waiting.is_empty()
            || (self.waiting.len() < self.rules.waiting
                && self.waiting_bytes < self.rules.waiting_bytes)
    }

    pub(super) fn is_idle(&self) -> bool {
        self.waiting.is_empty() && self.running.is_empty()
    }

    /// The number the next call gets: every call so far has a lower one.
    pub(super) fn next_number(&self) -> u64 {
        self.sent
    }

    pub(super) fn send(&mut self, id: Value, message: Value, effects: bool, bytes: usize) {
        let lane = self.rules.lane(&message, effects);
        self.waiting_bytes += bytes;
        self.waiting.push_back(Call {
            number: self.sent,
            id,
            message,
            bytes,
            lane,
        });
        self.sent += 1;
    }

    /// Takes the next call that may start now.
    pub(super) fn next(&mut self) -> Option<Call> {
        let index = self.startable()?;
        let call = self.waiting.remove(index)?;
        self.waiting_bytes -= call.bytes;
        Some(call)
    }

    fn startable(&self) -> Option<usize> {
        if self.running.iter().any(|call| call.lane.changes_session()) {
            return None;
        }
        let run = |lane: Lane| self.running.iter().filter(|call| call.lane == lane).count();
        let (reads, at_once) = (run(Lane::Read), run(Lane::AtOnce));
        // The effects that are not answered yet, with the number of each call.
        let mut effects = self
            .running
            .iter()
            .filter(|call| call.lane.has_effects())
            .map(|call| (call.number, &call.lane))
            .collect::<Vec<_>>();
        for (index, call) in self.waiting.iter().enumerate() {
            let mut earlier = effects
                .iter()
                .filter(|(number, _)| *number < call.number)
                .map(|(_, lane)| *lane);
            let starts = match &call.lane {
                Lane::Read => reads < self.rules.reads,
                Lane::Effect => earlier.next().is_none(),
                Lane::Own(_) => !earlier.any(|lane| *lane == call.lane),
                Lane::Kept => true,
                Lane::AtOnce => at_once < self.rules.reads,
                Lane::End => true,
                Lane::Start => index == 0 && earlier.next().is_none(),
            };
            if starts {
                return Some(index);
            }
            if call.lane.changes_session() {
                return None;
            }
            if call.lane.has_effects() {
                effects.push((call.number, &call.lane));
            }
        }
        None
    }

    pub(super) fn started(&mut self, call: &Call, handle: H) {
        self.running.push(Running {
            number: call.number,
            id: call.id.clone(),
            lane: call.lane.clone(),
            handle,
            cancelled: false,
        });
    }

    /// The call that `is_it` names is over: its request id, unless the answer
    /// is not wanted any more.
    pub(super) fn landed(&mut self, is_it: impl Fn(&H) -> bool) -> Option<Value> {
        let index = self.running.iter().position(|call| is_it(&call.handle))?;
        let call = self.running.swap_remove(index);
        (!call.cancelled).then_some(call.id)
    }

    pub(super) fn cancel(&mut self, id: &Value) -> Cancelled<H> {
        if let Some(index) = self.waiting.iter().position(|call| call.id == *id) {
            if let Some(call) = self.waiting.remove(index) {
                self.waiting_bytes -= call.bytes;
            }
            return Cancelled::Settled;
        }
        let Some(call) = self
            .running
            .iter_mut()
            .find(|call| call.id == *id && !call.cancelled)
        else {
            return Cancelled::Settled;
        };
        call.cancelled = true;
        if call.lane.has_effects() {
            Cancelled::Finish(call.handle.clone())
        } else {
            Cancelled::Drop(call.handle.clone())
        }
    }

    /// Every call that has no answer yet, first those that run.
    pub(super) fn abandon(&mut self) -> (Vec<Value>, Vec<Value>) {
        self.waiting_bytes = 0;
        (
            self.running
                .drain(..)
                .filter(|call| !call.cancelled)
                .map(|call| call.id)
                .collect(),
            self.waiting.drain(..).map(|call| call.id).collect(),
        )
    }
}
