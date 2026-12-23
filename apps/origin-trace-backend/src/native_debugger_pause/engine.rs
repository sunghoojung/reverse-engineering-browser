//! The contract peer's fixture document.
//!
//! A deterministic fixture document that really pauses, steps and resumes, so
//! every status and bound in the contract is exercised without a browser. It
//! is not a JavaScript engine: it runs the fixed program in `program` over the
//! tiny expression evaluator in `expressions`, which is enough to make a
//! conditional breakpoint, a scope read and a step mean what they mean in the
//! contract.

use super::{
    LEASE_LIMIT_MS,
    wire::{Status, operation},
};
use program::{COLLECT, MAIN, PROGRAM, StackFrame, Val};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, time::Instant};

mod commands;
mod execution;
mod expressions;
mod pause_view;
mod program;

pub const FIXTURE_TARGET: u64 = 22;
pub const FIXTURE_CHILD_TARGET: u64 = 23;
pub const FIXTURE_SCRIPT_ID: u32 = 11;
pub const FIXTURE_SCRIPT_URL: &str = "https://fixture.test/app.js";
/// The length of the fixture's `heap`, as a WebAssembly memory view has it:
/// far more rows than one answer could hold.
pub const FIXTURE_HEAP: i64 = 1_000_000;
pub const FIXTURE_SOURCE: &str = "\
function add(a, b) {
  return a + b;
}
function collect(items) {
  let total = 0;
  for (const item of items) {
    total = add(total, item);
  }
  return total;
}
collect([1, 2, 3]);
";

/// The breakpoint kinds a V8 inspector session can serve. The DevTools XHR,
/// event listener, DOM and CSP breakpoints belong to Blink's DOMDebugger
/// domain, which an inspector session does not dispatch, so this contract
/// does not claim them; phase 1 records all four without pausing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BreakpointKind {
    Line,
    Conditional,
    Logpoint,
}

impl BreakpointKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Conditional => "conditional",
            Self::Logpoint => "logpoint",
        }
    }
}

struct Breakpoint {
    id: u64,
    kind: BreakpointKind,
    /// The URL it was set by. `script_id` is 0 until a script of it loads.
    url: Option<String>,
    script_id: u32,
    line: u32,
    column: u32,
    condition: Option<String>,
    log_message: Option<String>,
    /// The first error of the condition. It then did not stop the page.
    condition_error: Option<String>,
    hits: u64,
}

impl Breakpoint {
    fn value(&self) -> Value {
        let mut row = Map::new();
        row.insert("breakpoint_id".into(), json!(self.id.to_string()));
        row.insert("kind".into(), json!(self.kind.as_str()));
        row.insert("hits".into(), json!(self.hits));
        // V8 binds a breakpoint named by script id when it sets it. One
        // named by URL waits for a script of that URL.
        row.insert("resolved".into(), json!(self.script_id != 0));
        row.insert("url".into(), json!(self.url));
        row.insert("script_id".into(), json!(self.script_id));
        row.insert("line".into(), json!(self.line));
        row.insert("column".into(), json!(self.column));
        row.insert("condition_set".into(), json!(self.condition.is_some()));
        row.insert("condition_error".into(), json!(self.condition_error));
        row.insert("logpoint".into(), json!(self.log_message.is_some()));
        Value::Object(row)
    }
}

/// One row of an object, as `get_properties` lists it.
struct Row {
    slot: &'static str,
    name: String,
    value: Val,
    child: Option<u64>,
}

/// What an object id opens. An array makes only the rows it is asked for.
enum Object {
    Rows(Vec<Row>),
    Array(Vec<i64>),
}

impl Object {
    fn total(&self) -> usize {
        match self {
            Self::Rows(rows) => rows.len(),
            // Its elements, and its length.
            Self::Array(items) => items.len() + 1,
        }
    }
    fn page(&self, offset: usize, limit: usize) -> Vec<Value> {
        match self {
            Self::Rows(rows) => rows
                .iter()
                .skip(offset)
                .take(limit)
                .map(Row::value)
                .collect(),
            Self::Array(items) => (offset..self.total().min(offset.saturating_add(limit)))
                .map(|index| {
                    let (name, value) = match items.get(index) {
                        Some(item) => (index.to_string(), *item),
                        None => ("length".into(), items.len() as i64),
                    };
                    Row {
                        slot: "own",
                        name,
                        value: Val::Int(value),
                        child: None,
                    }
                    .value()
                })
                .collect(),
        }
    }
}

struct Pause {
    reason: &'static str,
    breakpoint_id: u64,
    lease: u64,
    /// Innermost first, as the contract numbers them.
    frames: Vec<Value>,
    objects: BTreeMap<u64, Object>,
}

pub(super) struct Lease {
    id: u64,
    state: &'static str,
    started: Instant,
    /// The deadline in force when the pause began, so a lease reports the
    /// same remaining time after the limit is changed for a test.
    limit_ms: u64,
}

impl Lease {
    pub(super) fn value(&self) -> Value {
        let remaining = if self.state == "active" {
            self.limit_ms
                .saturating_sub(self.started.elapsed().as_millis() as u64)
        } else {
            0
        };
        json!({"lease_id": self.id.to_string(), "state": self.state,
            "expires_in_ms": remaining})
    }
}

/// One document generation. A navigation retires an id and hands out a new
/// one, which is the only identity a command can name; the Console's own id
/// space works the same way, so the two never disagree.
struct Document {
    id: u64,
    child: bool,
}

pub struct Engine {
    documents: Vec<Document>,
    next_document: u64,
    quiet_mode: bool,
    /// The one authorized document, by id.
    pub(super) authorized: Option<u64>,
    /// The document whose authorization ended when this one was selected.
    replaced: Option<u64>,
    last_clear: Option<&'static str>,
    exceptions: &'static str,
    breakpoints: Vec<Breakpoint>,
    next_breakpoint: u64,
    next_lease: u64,
    pub(super) lease: Option<Lease>,
    lease_limit_ms: u64,
    pause: Option<Pause>,
    stack: Vec<StackFrame>,
    globals: BTreeMap<String, Val>,
    pause_on_next: bool,
    /// Set by a step command; the next boundary at or above this depth pauses.
    step: Option<(&'static str, usize)>,
    /// A resume or step has been answered and the page runs again on the next
    /// tick, never inside the command. The browser behaves the same way: the
    /// inspector unwinds the nested loop after the command returns, so a step
    /// reply cannot carry the pause it lands on.
    running: bool,
    finished: bool,
    logpoints: Vec<String>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let mut globals = BTreeMap::new();
        globals.insert("table".into(), Val::Arr((0..200).collect()));
        globals.insert("origin".into(), Val::Str("https://fixture.test".into()));
        globals.insert("heap".into(), Val::Arr((0..FIXTURE_HEAP).collect()));
        globals.insert("jar".into(), Val::Map(vec![("a", 1), ("b", 2)]));
        globals.insert("torn".into(), Val::Torn("x\u{fffd}", 1));
        globals.insert("later".into(), Val::Unavailable);
        Self {
            documents: vec![
                Document {
                    id: FIXTURE_TARGET,
                    child: false,
                },
                Document {
                    id: FIXTURE_CHILD_TARGET,
                    child: true,
                },
            ],
            next_document: FIXTURE_CHILD_TARGET + 1,
            quiet_mode: true,
            authorized: None,
            replaced: None,
            last_clear: None,
            exceptions: "none",
            breakpoints: Vec::new(),
            next_breakpoint: 1,
            next_lease: 1,
            lease: None,
            lease_limit_ms: LEASE_LIMIT_MS,
            pause: None,
            stack: Vec::new(),
            globals,
            pause_on_next: false,
            step: None,
            running: false,
            finished: false,
            logpoints: Vec::new(),
        }
    }

    /// The top document's current generation.
    pub fn target(&self) -> u64 {
        self.documents[0].id
    }
    /// A same-process iframe of it. Selecting one is ordinary: the inspector
    /// session belongs to the local root either way.
    pub fn child_target(&self) -> u64 {
        self.documents[1].id
    }
    /// The only test hook over the contract's 60 second deadline, so a test
    /// can watch the browser's own timer resume a page nobody is holding.
    pub fn set_lease_limit_ms(&mut self, limit: u64) {
        self.lease_limit_ms = limit.min(LEASE_LIMIT_MS);
    }
    pub fn is_paused(&self) -> bool {
        self.pause.is_some()
    }
    pub fn lease_id(&self) -> Option<u64> {
        self.lease.as_ref().map(|lease| lease.id)
    }
    pub fn logpoints(&self) -> &[String] {
        &self.logpoints
    }
    /// True once the fixture program ran to the end, so a test can tell a
    /// resume that finished the page from one that paused again.
    pub fn finished(&self) -> bool {
        self.finished
    }
    /// A page's own `debugger;` only pauses when the browser is not in quiet
    /// mode; the fixture starts quiet, as the packaged app does.
    pub fn set_quiet_mode(&mut self, quiet: bool) {
        self.quiet_mode = quiet;
    }

    /// The authorized document navigates: the renderer drops its session,
    /// every breakpoint it set, and the pause. The new generation is the only
    /// one a later command can name.
    pub fn navigate(&mut self) {
        let authorized = self.authorized;
        for document in &mut self.documents {
            document.id = self.next_document;
            self.next_document += 1;
        }
        if authorized.is_some() {
            self.clear("navigated");
        }
    }

    /// The authorized document is stored into the back-forward cache. The
    /// authorization ends the same way a navigation ends it, because the
    /// document stopped running, but the id is not retired: a restored
    /// document keeps the id it had, so selecting it again can succeed.
    pub fn store_in_back_forward_cache(&mut self) {
        if self.authorized.is_some() {
            self.clear("navigated");
        }
    }

    /// The authorized frame is detached. The document is gone with it, so its
    /// id names nothing afterwards and the authorization ended `navigated`:
    /// the document went away, this peer's connection did not.
    pub fn detach_child(&mut self) {
        let child = self.documents.iter().position(|document| document.child);
        if let Some(index) = child {
            let id = self.documents[index].id;
            self.documents.remove(index);
            if self.authorized == Some(id) {
                self.clear("navigated");
            }
        }
    }

    /// The browser's own deadline fires. The page runs again and the lease
    /// says why, which is what the interface shows.
    pub fn expire_lease(&mut self) {
        if self.pause.is_none() {
            return;
        }
        self.resume_execution();
        if let Some(lease) = &mut self.lease {
            lease.state = "expired";
        }
    }

    /// The deadline the browser holds, enforced with no client in sight. The
    /// peer's own thread calls this, so nothing a client does or stops doing
    /// can keep a page paused past it.
    pub fn enforce_lease(&mut self) -> bool {
        let overdue = self.pause.is_some()
            && self.lease.as_ref().is_some_and(|lease| {
                lease.state == "active"
                    && lease.started.elapsed().as_millis() as u64 >= lease.limit_ms
            });
        if overdue {
            self.expire_lease();
        }
        overdue
    }

    /// One command by action name, for a caller outside this module: the
    /// operation codes and the socket framing stay private. Returns the
    /// status as this contract names it.
    pub fn command_by_action(&mut self, target: u64, lease: u64, body: &Value) -> &'static str {
        let Some(op) = operation(body["action"].as_str().unwrap_or_default()) else {
            return Status::Malformed.as_str();
        };
        self.command(op, target, lease, body).status.as_str()
    }

    /// Runs the page on once a resume or a step has been answered. The
    /// browser's nested loop unwinds after the reply the same way.
    pub fn pump(&mut self) -> bool {
        if !self.running || self.pause.is_some() {
            return false;
        }
        self.running = false;
        let running = self
            .stack
            .last()
            .is_some_and(|frame| PROGRAM[frame.function].code.get(frame.pc).is_some());
        if !running {
            // A synthetic handler frame has no program to continue into.
            self.stack.clear();
            self.finished = true;
            self.step = None;
            return true;
        }
        self.execute();
        self.advance();
        true
    }

    fn clear(&mut self, reason: &'static str) {
        self.authorized = None;
        self.replaced = None;
        self.breakpoints.clear();
        self.pause = None;
        self.stack.clear();
        self.step = None;
        self.pause_on_next = false;
        self.running = false;
        self.finished = false;
        self.exceptions = "none";
        if let Some(lease) = &mut self.lease
            && lease.state == "active"
        {
            lease.state = "released";
        }
        self.last_clear = Some(reason);
    }

    /// Runs the fixture document from the top until it pauses or finishes.
    pub fn run(&mut self) {
        if self.pause.is_some() {
            return;
        }
        let mut env = BTreeMap::new();
        env.insert("items".into(), Val::Arr(vec![1, 2, 3]));
        self.stack = vec![StackFrame {
            function: MAIN,
            pc: 0,
            env,
        }];
        self.finished = false;
        self.advance();
    }

    /// One throw in the page. It pauses only in the mode the researcher set.
    pub fn throw(&mut self, caught: bool) -> bool {
        if self.pause.is_some()
            || self.exceptions == "none"
            || (self.exceptions == "uncaught" && caught)
        {
            return false;
        }
        self.pause_synthetic("exception", 0, "handleError", 7);
        true
    }

    /// A `debugger;` statement the page runs. Quiet mode swallows it.
    pub fn debugger_statement(&mut self) -> bool {
        if self.quiet_mode || self.pause.is_some() {
            return false;
        }
        self.pause_synthetic("debugger_statement", 0, "collect", 7);
        true
    }

    /// A pause with one handler frame, for a stop the fixture program did
    /// not reach itself. The frame carries a local scope so a scope read and
    /// a watch expression work the same way they do at a line breakpoint.
    fn pause_synthetic(
        &mut self,
        reason: &'static str,
        breakpoint_id: u64,
        function: &'static str,
        line: u32,
    ) {
        let mut env = BTreeMap::new();
        env.insert("handled".into(), Val::Int(1));
        self.stack = vec![StackFrame {
            function: COLLECT,
            pc: usize::MAX,
            env,
        }];
        self.finished = false;
        self.enter_pause(reason, breakpoint_id, Some((function, line)));
    }
}

#[cfg(test)]
mod tests;
