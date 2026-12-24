//! The session a connection is bound to: the one it was opened on, or the one
//! it started, which it goes on reading when it is over. Each call is checked
//! against it before it is sent, and what a call finds out about the session is
//! applied here.
use super::admission::{Admission, admitted};
use super::arguments;
use super::ended::{Ended, Refused};
use super::flights::{Call, ends_session, tool};
use super::kept::Kept;
use super::listing::binary_response;
use super::polled::Poll;
use super::results::tool_message;
use super::schema::input_schema;
use super::session::{
    After, NOT_STARTED_HERE, Over, START_TOOL, Session, StartOptions, UNBOUND, end_started,
    is_gone, say_next, session_operations, start_options, start_session,
};
use super::transport::{rpc_error, rpc_result};
use super::{Catalog, Connection, dispatch};
use crate::endpoint::{McpEndpointGuard, probe_mcp_health};
use crate::exchange::NO_BACKEND;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// What an answer says when its session is ending: the backend goes soon, and
/// its endpoint file with it.
const CLOSING: [&str; 3] = [
    "The capture browser is not running",
    "session_ended",
    NO_BACKEND,
];

const SESSION_OVER: &str = "This connection was opened on that session, so it ends too. Reconnect the MCP server on a running session, or open the stored one in Origin Trace.";

/// A connection's API root, endpoint file and backend instance.
type Binding = (String, Option<std::path::PathBuf>, Option<String>);

pub(super) struct Link {
    catalog: Arc<Catalog>,
    admission: Admission,
    timeout: f64,
    kept: Arc<Kept>,
    /// The operations that act only on a session this connection started.
    gated: Vec<String>,
    base: Option<String>,
    guard: McpEndpointGuard,
    /// True while the bound session is one this connection started.
    started_here: bool,
    /// The session this connection was opened on. Ending a session it started
    /// returns it there, so an in-app agent goes back to the researcher's
    /// evidence. Every later call is checked against that binding again.
    home: Option<Binding>,
    /// The session started last, and the answer while there is none.
    session: Option<Arc<Session>>,
    unbound: String,
    /// Set while the connection reads that session after its end. It has no API
    /// root then: a call opens one over the files.
    reading: Option<Arc<Ended>>,
    /// What became of the session before this one, for the calls it left.
    gone: String,
    /// Counts the sessions this connection was bound to, one after another.
    binding: u64,
    /// The first call that is not for the session before this one.
    since: u64,
}

/// What becomes of a call that is about to start.
pub(super) enum Admit {
    Answer(Value),
    /// The connection can serve no call any more.
    Retire(Value),
    Run(Task),
}

/// One call, with all it needs to run on its own.
pub(super) enum Task {
    Call(Box<CallTask>),
    Start(Box<StartTask>),
}

pub(super) struct CallTask {
    catalog: Arc<Catalog>,
    kept: Arc<Kept>,
    admission: Admission,
    timeout: f64,
    base: Option<String>,
    guard: McpEndpointGuard,
    started_here: bool,
    /// The session that is over and read, instead of a running one.
    ended: Option<Arc<Ended>>,
    binding: u64,
    number: u64,
    id: Value,
    message: Value,
}

pub(super) struct StartTask {
    timeout: f64,
    /// The session this connection started before, which ends first.
    previous: Option<(String, Option<String>)>,
    cancelled: Arc<AtomicBool>,
    id: Value,
    options: StartOptions,
}

/// What a call left behind.
pub(super) struct Done {
    response: Value,
    outcome: Outcome,
    /// What the call was sent to, unless it was a start.
    sent: Option<Sent>,
    /// The Console poll it was.
    pub(super) polled: Option<Poll>,
}

struct Sent {
    number: u64,
    binding: u64,
    started_here: bool,
}

enum Outcome {
    /// The session is as it was.
    Same,
    /// The session this connection started is gone.
    Lost,
    /// `session_action` end was answered.
    Ended,
    /// The session that is over cannot be read, for this reason.
    Unreadable(String),
    /// A start brought no session up.
    NotStarted,
    /// The backend is another instance than the one that was selected.
    Changed,
    #[cfg(unix)]
    Started(Box<origin_trace_backend::session_launch::Started>),
}

impl Link {
    pub(super) fn new(
        catalog: Arc<Catalog>,
        base: Option<String>,
        admission: Admission,
        timeout: f64,
        guard: McpEndpointGuard,
    ) -> Self {
        Self {
            gated: session_operations(&catalog.spec),
            catalog,
            admission,
            timeout,
            kept: Arc::new(Kept::new()),
            home: base
                .clone()
                .map(|base| (base, guard.endpoint_file.clone(), guard.instance_id.clone())),
            base,
            guard,
            started_here: false,
            session: None,
            unbound: UNBOUND.to_owned(),
            reading: None,
            gone: String::new(),
            binding: 0,
            since: 0,
        }
    }

    /// Checks a call against the session it is for and takes what it needs to
    /// run. `next` is the number of the call that is sent next.
    pub(super) fn admit(&mut self, call: &Call, cancelled: Arc<AtomicBool>, next: u64) -> Admit {
        let (id, message) = (&call.id, &call.message);
        let tool = tool(message);
        let starts = self.admission.allow_effects && self.admission.allow_session_start;
        if let Some(name) = tool
            && self.gated.iter().any(|gated| gated == name)
        {
            if !starts {
                return Admit::Answer(rpc_error(
                    id.clone(),
                    -32602,
                    "Operation is outside this connection's projection. No request was sent",
                ));
            }
            if call.number >= self.since
                && let Some(ended) = self.reading.clone()
            {
                if !ends_session(message) {
                    let refusal = ended.session.drives_nothing(name);
                    return Admit::Answer(rpc_result(id, tool_message(refusal, true)));
                }
                // Ended once more, the connection leaves it.
                let left = ended.session.left(self.home.is_some());
                self.leave(left.clone(), call.number + 1);
                return Admit::Answer(rpc_result(id, tool_message(left, false)));
            }
            if call.number >= self.since && self.base.is_some() && !self.started_here {
                return Admit::Answer(rpc_result(
                    id,
                    tool_message(format!("{name} {NOT_STARTED_HERE}"), true),
                ));
            }
        }
        if starts && tool == Some(START_TOOL) {
            // Checked before the session it replaces is given up: a misspelled
            // option starts nothing and must not end anything either.
            let options = match start_options(&self.catalog.spec, &message["params"]) {
                Ok(options) => options,
                Err(mut refusal) => {
                    if self.started_here {
                        refusal.truncate(refusal.trim_end_matches('.').len());
                        refusal.push_str(". The session this connection started goes on.");
                    }
                    return Admit::Answer(rpc_result(id, tool_message(refusal, true)));
                }
            };
            let previous = self
                .started_here
                .then(|| Some((self.base.clone()?, self.guard.instance_id.clone())))
                .flatten();
            if previous.is_some() {
                self.lose(Over::Replaced, call.number + 1);
                self.unbound = UNBOUND.to_owned();
            }
            // A start that fails leaves the connection where this puts it.
            return Admit::Run(Task::Start(Box::new(StartTask {
                timeout: self.timeout,
                previous,
                cancelled,
                id: id.clone(),
                options,
            })));
        }
        // The answer it reads on in is kept here, so it needs no session.
        if call.reads_kept() {
            return Admit::Run(self.task(call, None));
        }
        let operation = tool.is_some_and(|name| self.catalog.ops.contains_key(name));
        // It waited for a session that is over, so it is never sent to another.
        if operation && call.number < self.since {
            return Admit::Answer(rpc_result(id, tool_message(&*self.unbound, true)));
        }
        if operation && self.reading.is_some() {
            return Admit::Run(self.task(call, None));
        }
        // The session this connection started is its own to lose: a browser
        // closed by hand ends the session and never the connection.
        if self.started_here
            && let Some(current) = self.base.clone()
            && self.guard.verify_endpoint(&current).is_err()
        {
            self.lose(Over::Stopped, next);
            if operation {
                return Admit::Answer(rpc_result(id, tool_message(&*self.unbound, true)));
            }
        }
        match self.base.as_deref() {
            None if operation => {
                return Admit::Answer(rpc_result(id, tool_message(&*self.unbound, true)));
            }
            None => {}
            Some(current) => {
                if let Err(error) = self.guard.verify_endpoint(current) {
                    return Admit::Retire(refused(id, message, error));
                }
            }
        }
        Admit::Run(self.task(call, self.base.clone()))
    }

    fn task(&self, call: &Call, base: Option<String>) -> Task {
        Task::Call(Box::new(CallTask {
            catalog: self.catalog.clone(),
            kept: self.kept.clone(),
            admission: self.admission,
            timeout: self.timeout,
            base,
            guard: self.guard.clone(),
            started_here: self.started_here,
            ended: self.reading.clone(),
            binding: self.binding,
            number: call.number,
            id: call.id.clone(),
            message: call.message.clone(),
        }))
    }

    /// Applies what a call found out. Returns its answer, and whether the
    /// connection can serve no call any more. `next` is the number of the call
    /// that is sent next.
    pub(super) fn settle(&mut self, done: Done, next: u64) -> (Value, bool) {
        let Done {
            mut response,
            outcome,
            sent,
            polled: _,
        } = done;
        if let Some(sent) = &sent
            && sent.binding != self.binding
        {
            // Another call has found out before this one what became of the
            // session they were both for.
            if sent.started_here && response["result"]["isError"] == true {
                note(&mut response, &self.gone);
            }
            return (response, false);
        }
        match outcome {
            Outcome::Same => {}
            Outcome::Changed => return (response, true),
            #[cfg(unix)]
            Outcome::Started(started) => {
                // To the exact instance this call started.
                self.base = Some(started.endpoint.clone());
                self.guard
                    .rebind(started.endpoint_file.clone(), started.instance_id.clone());
                self.session = Some(Arc::new(Session::of(*started)));
                self.reading = None;
                self.started_here = true;
                self.binding += 1;
            }
            Outcome::NotStarted => {
                if let Some(ended) = &self.reading {
                    let after = ended.session.after(self.home.is_some());
                    note(&mut response, &ended.session.stays(after));
                }
            }
            Outcome::Unreadable(why) => self.leave(why, next),
            Outcome::Lost => {
                self.lose(Over::Stopped, next);
                note(&mut response, &self.gone);
            }
            // An ended session's backend is about to stop. Never send it more
            // work: wait for a new start, or retire the connection.
            Outcome::Ended if self.admission.allow_session_start => {
                self.lose(Over::Ended, sent.map_or(next, |sent| sent.number + 1));
                say_next(&mut response["result"], &self.gone);
            }
            Outcome::Ended => self.guard.retired = true,
        }
        (response, false)
    }

    /// The poll's answer was written, or nobody wanted it any more.
    pub(super) fn polled(&self, poll: &Poll, written: bool) {
        self.kept.polled.landed(poll, written);
    }

    /// The session this connection started is over: the calls before `since`
    /// that still wait were for it, and are answered so.
    fn lose(&mut self, why: Over, since: u64) {
        self.go_home(since);
        let Some(session) = self.session.clone() else {
            (self.gone, self.unbound) = (UNBOUND.to_owned(), UNBOUND.to_owned());
            return;
        };
        let after = session.after(self.home.is_some());
        self.gone = session.over(why, after);
        self.unbound = format!("{} No request was sent.", self.gone);
        if matches!(after, After::Reading { .. }) {
            self.base = None;
            self.reading = Some(Arc::new(Ended::of(session)));
        }
    }

    /// Stops reading a session that is over. `why` is for the calls before `since`
    /// that still wait, and for every one while the connection has no session.
    fn leave(&mut self, why: String, since: u64) {
        self.reading = None;
        self.go_home(since);
        self.unbound = why;
    }

    /// Back to the session the connection was opened on, or to none.
    fn go_home(&mut self, since: u64) {
        let (root, file, instance) = match self.home.clone() {
            Some((root, file, instance)) => (Some(root), file, instance),
            None => (None, None, None),
        };
        self.base = root;
        self.guard.endpoint_file = file;
        self.guard.instance_id = instance;
        self.guard.retired = false;
        self.started_here = false;
        self.binding += 1;
        self.since = since;
    }

    /// Whether the selected backend is still there, for a request that is
    /// answered without it.
    pub(super) fn verify(&mut self, id: &Value, message: &Value) -> Result<(), Value> {
        match self.base.as_deref() {
            Some(current) if !self.started_here => self
                .guard
                .verify_endpoint(current)
                .map_err(|error| refused(id, message, error)),
            _ => Ok(()),
        }
    }
}

fn refused(id: &Value, message: &Value, error: String) -> Value {
    if message["method"] == "tools/call" {
        rpc_result(id, tool_message(error, true))
    } else {
        rpc_error(id.clone(), -32000, error)
    }
}

/// Says at the end of a failed answer what became of the session.
fn note(response: &mut Value, gone: &str) {
    let error = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    response["result"] = tool_message(format!("{error} {gone}"), true);
}

impl Task {
    pub(super) async fn run(self) -> Done {
        match self {
            Self::Call(call) => call.run().await,
            Self::Start(start) => start.run().await,
        }
    }
}

impl StartTask {
    async fn run(self) -> Done {
        if let Some((previous, instance)) = &self.previous {
            end_started(previous, instance.as_deref(), self.timeout).await;
        }
        let (result, started) = start_session(&self.options).await;
        #[cfg(unix)]
        let outcome = started.map_or(Outcome::NotStarted, |started| {
            Outcome::Started(Box::new(started))
        });
        #[cfg(not(unix))]
        let outcome = {
            let _ = started;
            Outcome::NotStarted
        };
        let mut done = Done {
            response: rpc_result(&self.id, result),
            outcome,
            sent: None,
            polled: None,
        };
        if self.cancelled.load(Ordering::Acquire) {
            done.abandon(self.timeout).await;
        }
        done
    }
}

impl Done {
    /// What a start leaves that brought this session up.
    #[cfg(all(test, unix))]
    pub(super) fn of_start(started: origin_trace_backend::session_launch::Started) -> Self {
        Self {
            response: Value::Null,
            outcome: Outcome::Started(Box::new(started)),
            sent: None,
            polled: None,
        }
    }

    /// Nobody is told of the session this call started, so it does not stay
    /// open.
    pub(super) async fn abandon(&mut self, timeout: f64) {
        #[cfg(unix)]
        if let Outcome::Started(started) = &self.outcome {
            end_started(&started.endpoint, Some(&started.instance_id), timeout).await;
            self.outcome = Outcome::NotStarted;
        }
    }
}

impl CallTask {
    async fn run(mut self) -> Done {
        let refused = self.open_ended().await;
        let polled = tool(&self.message).and_then(|tool| {
            let body = &self.message["params"]["arguments"]["body"];
            Poll::of(self.connection().backend(), tool, body)
        });
        let refused = match refused {
            Some(refused) => Some(refused),
            None => self.preflight().await,
        };
        let (response, outcome) = match refused {
            Some(refused) => refused,
            None => self.send().await,
        };
        Done {
            response,
            outcome,
            sent: Some(Sent {
                number: self.number,
                binding: self.binding,
                started_here: self.started_here,
            }),
            polled,
        }
    }

    /// Opens the session that is over, when the call reads one, with the call's
    /// answer when that cannot be done.
    async fn open_ended(&mut self) -> Option<(Value, Outcome)> {
        let ended = self.ended.clone()?;
        let (why, outcome) = match ended.open(&mut self.guard).await {
            Ok(base) => {
                self.base = Some(base);
                return None;
            }
            #[cfg(unix)]
            Err(Refused::Ending(why)) => (why, Outcome::Same),
            Err(Refused::Failed(why)) => (why.clone(), Outcome::Unreadable(why)),
        };
        Some((rpc_result(&self.id, tool_message(why, true)), outcome))
    }

    fn connection(&self) -> Connection<'_> {
        Connection {
            base: self.base.as_deref().unwrap_or(""),
            admission: self.admission,
            timeout: self.timeout,
            expected_instance: self.guard.instance_id.as_deref(),
            kept: &self.kept,
        }
    }

    /// The check of `--require-live` before a call, with its answer when it
    /// refuses. Preflight rejection for unknown, hidden, binary and invalid
    /// tools is left to the call itself: live checks must not turn those into
    /// HTTP calls.
    async fn preflight(&mut self) -> Option<(Value, Outcome)> {
        let current = self.base.as_deref()?;
        let name = tool(&self.message)?;
        let (spec, ops) = (&self.catalog.spec, &self.catalog.ops);
        let (_, _, definition) = ops.get(name)?;
        // The session that is over is read on purpose, and said to be over, so it
        // is no idle backend taken for a live one.
        if !self.guard.require_live
            || self.ended.is_some()
            || !admitted(spec, self.admission, name, definition)
            || binary_response(definition)
        {
            return None;
        }
        let schema = input_schema(spec, definition).ok()?;
        let empty = json!({});
        let given = self.message["params"].get("arguments").unwrap_or(&empty);
        if !arguments::refusal(&schema, &arguments::accepted(&schema, given))
            .is_ok_and(|error| error.is_none())
        {
            return None;
        }
        // Instance identity is checked before live admission so a same-port
        // replacement is retired instead of classified as idle.
        let health = match probe_mcp_health(current, self.timeout).await {
            Ok(health) => health,
            Err(error) => {
                let refusal = tool_message(error.to_string(), true);
                return Some((rpc_result(&self.id, refusal), Outcome::Same));
            }
        };
        if let Err(error) = self.guard.verify_instance(current, health.instance_id) {
            let refusal = tool_message(error, true);
            return Some((rpc_result(&self.id, refusal), Outcome::Changed));
        }
        // Ending must stay possible after capture expires or stops, or an
        // unrecorded browser would be left open.
        if name == "get_session_context" || ends_session(&self.message) {
            return None;
        }
        let refusal = health.live_refusal?;
        let mut payload = tool_message(refusal.message.clone(), true);
        payload["structuredContent"] = json!({
            "code": refusal.code,
            "error": refusal.message,
            "details": {
                "capture_mode": refusal.capture_mode,
                "broker_connected": refusal.broker_connected
            }
        });
        Some((rpc_result(&self.id, payload), Outcome::Same))
    }

    async fn send(&mut self) -> (Value, Outcome) {
        let mut response = dispatch(
            &self.catalog.spec,
            &self.catalog.ops,
            self.connection(),
            &mut true,
            &self.message,
        )
        .await;
        if response["result"]["isError"] == false {
            let ended = ends_session(&self.message);
            return (response, if ended { Outcome::Ended } else { Outcome::Same });
        }
        // A session can end while a call is under way, too: its browser is
        // closed by hand, or another client ends it.
        if response["result"]["isError"] == true
            && self.ended.is_none()
            && let Some(current) = self.base.as_deref()
        {
            let closing = response["result"]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| CLOSING.iter().any(|said| text.contains(said)));
            let patience = std::time::Duration::from_secs(if closing { 5 } else { 0 });
            if is_gone(&mut self.guard, current, patience).await {
                let outcome = if self.started_here {
                    Outcome::Lost
                } else {
                    note(&mut response, SESSION_OVER);
                    Outcome::Changed
                };
                return (response, outcome);
            }
        }
        (response, Outcome::Same)
    }
}
