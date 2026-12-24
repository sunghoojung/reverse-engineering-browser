//! Which place of a recorded program picks what to do next, and what it picked
//! each time.
//!
//! An interpreter written in a page is a loop that chooses a handler for each
//! number of its bytecode. The recording holds every decision and every
//! function entry, so the choice shows whatever the source looks like: one
//! place that runs often and ends in many different ways. Such a place is a
//! *dispatcher* here, in one of two forms:
//!
//! - `call`: one call instruction that entered many different functions. The
//!   handler is the function entered.
//! - `branch`: one `br_table`, one `switch`, or tests that decide one thing
//!   together ([`super::dispatch_tree`]). The handler is the place the code
//!   went on at. When a handler does nothing but call many functions from one
//!   place of its own, the function entered is the handler instead.
//!
//! Candidates are ranked, never declared: a tokenizer's `switch` over
//! characters has the same form as an interpreter's, and so has the one V8 puts
//! at the start of a generator or an async function to go on where it stopped. Nothing here knows the
//! numbers of the bytecode, so two numbers that run one handler are one handler
//! in the answer.
//!
//! What one place chooses between is read from what ran so far: whether a
//! branch goes on to a call that chooses depends on the functions that call has
//! entered. So a page of a sequence names the reading it was made with, and a
//! page made with another is refused.
use super::{
    dispatch_tree,
    error::{Reason, Result, StreamError},
    js_code::{JClass, JsCode},
    js_place,
    query::{FnDesc, Scan, Stop, describe, describe_with_text},
    reader::{Indexed, Progress, StreamReader},
    registry::Registry,
    script_text::SourceRange,
    walk::{CALLED, Flow, Frame, FuncKey, Leave, Sink, Walker},
    wasm_map::WKind,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    time::{Duration, Instant},
};

/// Handlers a place must have reached to be a candidate. Two is any branch.
const MIN_HANDLERS: usize = 3;
/// Functions looked at for candidates, the busiest first.
const MAX_FUNCTIONS: usize = 1024;
/// Handlers listed per candidate, the most frequent first.
pub const MAX_HANDLERS: usize = 128;
/// Choices one page of a sequence holds in its compact form; the full form
/// holds `query::MAX_PAGE`.
pub const MAX_CHOICES: usize = 10_000;

const KEYS_RECORDED: &str =
    "recorded: selected_by lists the br_table index or switch case that led to each handler";
const KEYS_TESTS: &str =
    "not known: the recording holds the outcome of each test, not the value it compared";
const KEYS_CALL: &str = "not proven: the recording holds which function was entered, not the key it was read with; written_at only says where the source writes it";

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Handler {
    /// `js:<function number>`, `wasm:<module>:<function index>`, or
    /// `at:<offset>` for a place in the dispatcher's own function. The
    /// sequence names handlers by it.
    pub handler: String,
    pub count: u64,
    /// The function, when the handler is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<FnDesc>,
    /// Module or bytecode offset the code goes on at, when it is a place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u32>,
    /// Where the text of the code it goes on with stands, when it is a place in
    /// JavaScript and the bytecode says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_position: Option<u32>,
    /// A JavaScript function: where its text stands in its script.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_range: Option<SourceRange>,
    /// Why there is no range, or no position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_unavailable: Option<&'static str>,
    /// The recorded key that led here, when the choice is one `br_table` or
    /// `switch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_by: Option<SelectedBy>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SelectedBy {
    /// `br_table_index`, `switch_case` or `generator_resume_point`.
    pub kind: &'static str,
    pub values: Vec<i64>,
    /// The default of the table or switch led here too.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Dispatcher {
    pub function: FnDesc,
    /// Module or bytecode offset of the call, or of the first test.
    pub offset: u32,
    pub source_position: Option<u32>,
    /// `call` or `branch`.
    pub form: &'static str,
    /// Times it chose.
    pub executions: u64,
    pub handler_count: usize,
    /// How evenly the handlers were chosen: the number of equally likely
    /// handlers that would be as hard to foretell.
    pub effective_handlers: f64,
    /// What candidates are ordered by: the bits one choice tells, times the
    /// base-2 logarithm of the times it chose.
    pub score: f64,
    pub handlers: Vec<Handler>,
    pub handlers_truncated: bool,
    /// What is known of the key that selected each handler, and how.
    pub handler_keys: &'static str,
    /// The place is a part of a `switch` whose other tests are elsewhere.
    #[serde(skip)]
    pub apart: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_range: Option<SourceRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_unavailable: Option<&'static str>,
}

/// The ranking, and how much it rests on.
#[derive(Clone, Debug)]
pub struct Ranking {
    pub dispatchers: Vec<Dispatcher>,
    /// Functions that went on in enough different ways to be looked at.
    pub candidate_functions: usize,
    /// How many of them were, the busiest first.
    pub examined_functions: usize,
    /// The time ran out before all of them were.
    pub budget_exhausted: bool,
    /// Every candidate was looked at and the counts are the whole stream's.
    pub complete: bool,
    /// Where the parts stand of each `switch` that ran and is no one place here.
    pub apart: Vec<(FnDesc, Vec<u32>)>,
    /// The index the counts were read from.
    pub progress: Progress,
}

/// Where a page of a sequence goes on, and how the place was read for the pages
/// before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageCursor {
    step: u64,
    reading: u64,
}

impl PageCursor {
    pub fn parse(text: &str) -> Option<Self> {
        let (step, reading) = text.split_once('.')?;
        let digits = |t: &str, radix| t.chars().all(|c| c.is_digit(radix));
        if reading.len() != 16 || !digits(step, 10) || !digits(reading, 16) {
            return None;
        }
        Some(Self {
            step: step.parse().ok()?,
            reading: u64::from_str_radix(reading, 16).ok()?,
        })
    }
}

impl fmt::Display for PageCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:016x}", self.step, self.reading)
    }
}

/// Where a read of a sequence begins.
#[derive(Clone, Copy, Debug)]
pub enum From {
    Start,
    /// Only choices after this step.
    Step(u64),
    /// Where an earlier page ended.
    Page(PageCursor),
}

#[derive(Clone, Debug, Serialize)]
pub struct Choice {
    /// Steps of the stream before the handler begins.
    pub step: u64,
    /// Frames on the stack, the dispatcher's own included: a handler that runs
    /// the interpreter again chooses at a greater depth.
    pub depth: u32,
    /// `None` when the call entered no function the stream records: one of
    /// V8's own, or a host function.
    pub handler: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Sequence {
    pub function: FnDesc,
    pub offset: u32,
    /// `None` when the function is not in the index, and can still come.
    pub form: Option<&'static str>,
    pub choices: Vec<Choice>,
    /// Choices of the whole stream that reached a handler, as the index counts
    /// them; a call that entered no recorded function is listed with a null
    /// handler and is not counted.
    #[serde(skip)]
    pub total_choices: u64,
    /// Where the next page goes on.
    pub next_cursor: Option<String>,
    pub exhausted: bool,
    /// The page ended before its limit and before the end, because one call
    /// reads no more than its time budget.
    #[serde(skip)]
    pub budget_exhausted: bool,
    /// The place is a part of a `switch` whose other tests are elsewhere.
    #[serde(skip)]
    pub apart: bool,
    pub index_complete: bool,
    #[serde(skip)]
    pub progress: Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Target {
    Function(FuncKey),
    /// Ordinal in the dispatcher's own function.
    Place(u32),
    /// A leaf that goes on to a call site, by the site's ordinal.
    Through(u32),
}

/// A place that chooses, as ordinals of its function.
#[derive(Clone, Debug)]
struct Plan {
    root: u32,
    /// Decisions that end the choice.
    leaves: HashMap<(u32, u32), Target>,
    /// Call instructions whose callees are handlers.
    calls: Vec<u32>,
    /// Other tests of the same `switch` are not part of it.
    apart: bool,
}

impl Plan {
    fn form(&self) -> &'static str {
        if self.leaves.is_empty() {
            "call"
        } else {
            "branch"
        }
    }

    /// Which decisions and calls are the choice and what each stands for: two
    /// pages with one reading name handlers alike.
    fn reading(&self) -> u64 {
        let mut leaves: Vec<_> = self.leaves.iter().collect();
        leaves.sort_unstable();
        let mut calls = self.calls.clone();
        calls.sort_unstable();
        let digest = Sha256::digest(format!("{}:{leaves:?}:{calls:?}", self.root));
        u64::from_be_bytes(digest[..8].try_into().expect("a digest has 32 bytes"))
    }
}

/// One function's places and the counts of the index for them.
struct Places {
    key: FuncKey,
    offsets: Vec<u32>,
    plans: Vec<Plan>,
    outcomes: HashMap<(u32, u32), u64>,
    callees: BTreeMap<u32, Vec<(FuncKey, u64)>>,
    /// The instructions whose outcome is a key: what it is, the value of
    /// outcome 0, and the outcome of the default.
    keyed: HashMap<u32, (&'static str, i64, u32)>,
    /// Which ordinals of a JavaScript function other code comes to, once asked.
    joins: OnceCell<Vec<bool>>,
}

impl Places {
    /// How often each handler of a plan was chosen.
    fn counts(&self, plan: &Plan) -> BTreeMap<Target, u64> {
        let mut counts: BTreeMap<Target, u64> = BTreeMap::new();
        for (decision, target) in &plan.leaves {
            if let Some(count) = self.outcomes.get(decision)
                && !matches!(target, Target::Through(_))
            {
                *counts.entry(*target).or_default() += count;
            }
        }
        for at in &plan.calls {
            for (callee, count) in self.callees.get(at).into_iter().flatten() {
                *counts.entry(Target::Function(*callee)).or_default() += count;
            }
        }
        counts
    }

    /// The one table of a plan, and where it goes for a key it does not hold.
    fn default_of(&self, plan: &Plan) -> Option<(u32, Target)> {
        let mut tables = plan.leaves.keys().map(|(at, _)| at);
        let table = tables.find(|at| self.keyed.contains_key(at))?;
        if tables.any(|at| at != table && self.keyed.contains_key(at)) {
            return None;
        }
        let default = self.keyed[table].2;
        Some((*table, *plan.leaves.get(&(*table, default))?))
    }

    fn handler_keys(&self, plan: &Plan) -> &'static str {
        // V8 tests a value before it looks in its table. What fails there is a
        // key the table does not hold, when it goes where such keys go.
        let default = self.default_of(plan).map(|(_, target)| target);
        let recorded = |at: &u32, to: &Target| self.keyed.contains_key(at) || Some(*to) == default;
        if !plan.calls.is_empty() {
            KEYS_CALL
        } else if plan.leaves.iter().all(|((at, _), to)| recorded(at, to)) {
            KEYS_RECORDED
        } else {
            KEYS_TESTS
        }
    }

    /// The recorded keys that led to a place, when they all come from one
    /// keyed instruction.
    fn selected_by(&self, plan: &Plan, target: Target) -> Option<SelectedBy> {
        let mut taken: Vec<(u32, u32)> = plan
            .leaves
            .iter()
            .filter(|(decision, to)| **to == target && self.outcomes.contains_key(decision))
            .map(|(decision, _)| *decision)
            .collect();
        taken.sort_unstable();
        let tested = taken.iter().any(|(at, _)| !self.keyed.contains_key(at));
        let at = if tested {
            let (table, default) = self.default_of(plan)?;
            taken.retain(|(at, _)| self.keyed.contains_key(at));
            (default == target).then_some(table)?
        } else {
            taken.first()?.0
        };
        if taken.iter().any(|(other, _)| *other != at) {
            return None;
        }
        let (kind, base, default) = *self.keyed.get(&at)?;
        Some(SelectedBy {
            kind,
            values: taken
                .iter()
                .filter(|(_, outcome)| *outcome != default)
                .map(|(_, outcome)| base + i64::from(*outcome))
                .collect(),
            default: tested || taken.iter().any(|(_, outcome)| *outcome == default),
        })
    }
}

/// Whether tests before a call that chooses are part of the choice: they end in
/// many ways themselves, or a way that does not go on to the call comes back to
/// choose again, as a handler written into the loop does. The condition of the
/// loop does neither: its other way leaves.
fn chooses(
    code: &JsCode,
    root: u32,
    leaves: &HashMap<(u32, u32), Target>,
    outcomes: &HashMap<(u32, u32), u64>,
) -> bool {
    let ran: BTreeSet<Target> = leaves
        .iter()
        .filter(|(decision, _)| outcomes.contains_key(decision))
        .map(|(_, target)| *target)
        .collect();
    ran.len() >= MIN_HANDLERS
        || ran
            .iter()
            .any(|target| matches!(target, Target::Place(at) if comes_to(code, *at, root)))
}

/// Whether control can come from one ordinal to another inside the function.
fn comes_to(code: &JsCode, from: u32, to: u32) -> bool {
    let mut seen = vec![false; code.insns.len()];
    let mut open = vec![from];
    while let Some(at) = open.pop() {
        if at == to {
            return true;
        }
        if (at as usize) >= seen.len() || std::mem::replace(&mut seen[at as usize], true) {
            continue;
        }
        code.next(at, &mut open);
    }
    false
}

impl StreamReader {
    fn places(&self, indexed: &Indexed, key: FuncKey) -> Result<Places> {
        let reg = &indexed.reg;
        let ordinal_of = |offset: Option<u32>| {
            offset.ok_or_else(|| {
                indexed
                    .index
                    .distrust("a counted site is no instruction of its function")
            })
        };
        let sites = indexed.index.sites(key)?;
        let calls = indexed.index.call_sites(key)?;
        let mut outcomes = HashMap::new();
        let mut callees: BTreeMap<u32, Vec<(FuncKey, u64)>> = BTreeMap::new();
        let mut plans = Vec::new();
        let offsets: Vec<u32>;
        let mut keyed = HashMap::new();
        if key.wasm {
            let code = self.codes.wasm(&self.files, reg, key.id, key.func)?;
            for (offset, outcome, count) in sites {
                outcomes.insert((ordinal_of(code.ordinal(offset))?, outcome), count);
            }
            for (offset, callee, count) in calls {
                callees
                    .entry(ordinal_of(code.ordinal(offset))?)
                    .or_default()
                    .push((callee, count));
            }
            offsets = code.offsets.clone();
            for (at, op) in code.ops.iter().enumerate() {
                if op.kind == WKind::BrTable {
                    let default = code.table_of(op).len().saturating_sub(1) as u32;
                    keyed.insert(at as u32, ("br_table_index", 0, default));
                    plans.push(Plan {
                        root: at as u32,
                        leaves: code
                            .table_of(op)
                            .iter()
                            .enumerate()
                            .map(|(i, to)| ((at as u32, i as u32), Target::Place(*to)))
                            .collect(),
                        calls: Vec::new(),
                        apart: false,
                    });
                }
            }
        } else {
            let code = self.codes.js(&self.files, reg, key.id)?;
            let table = self.codes.table(&self.files, reg)?;
            for (offset, outcome, count) in sites {
                outcomes.insert((ordinal_of(code.ordinal(offset))?, outcome), count);
            }
            for (offset, callee, count) in calls {
                callees
                    .entry(ordinal_of(code.ordinal(offset))?)
                    .or_default()
                    .push((callee, count));
            }
            offsets = code.insns.iter().map(|i| i.offset).collect();
            for (at, insn) in code.insns.iter().enumerate() {
                if insn.class == JClass::Switch {
                    let kind = if table.name(insn.opcode) == "SwitchOnGeneratorState" {
                        "generator_resume_point"
                    } else {
                        "switch_case"
                    };
                    keyed.insert(at as u32, (kind, i64::from(insn.case_base), u32::MAX));
                }
            }
            for tree in dispatch_tree::trees(&code, &table) {
                let mut calls = Vec::new();
                let leaves: HashMap<(u32, u32), Target> = tree
                    .leaves
                    .into_iter()
                    .map(|(decision, to)| {
                        // A leaf whose straight code calls many functions from
                        // one place goes on choosing there.
                        let mut at = to as usize;
                        while let Some(insn) = code.insns.get(at) {
                            match insn.class {
                                JClass::Plain => {
                                    if callees
                                        .get(&(at as u32))
                                        .is_some_and(|c| c.len() >= MIN_HANDLERS)
                                    {
                                        calls.push(at as u32);
                                        return (decision, Target::Through(at as u32));
                                    }
                                    at += 1;
                                }
                                JClass::Jump if insn.a as usize > at => at = insn.a as usize,
                                _ => break,
                            }
                        }
                        (decision, Target::Place(to))
                    })
                    .collect();
                calls.sort_unstable();
                calls.dedup();
                if !calls.is_empty() && !chooses(&code, tree.root, &leaves, &outcomes) {
                    // A loop's own condition before the call that chooses.
                    continue;
                }
                plans.push(Plan {
                    root: tree.root,
                    leaves,
                    calls,
                    apart: tree.apart,
                });
            }
        }
        for at in callees.keys() {
            plans.push(Plan {
                root: *at,
                leaves: HashMap::new(),
                calls: vec![*at],
                apart: false,
            });
        }
        Ok(Places {
            key,
            offsets,
            plans,
            outcomes,
            callees,
            keyed,
            joins: OnceCell::new(),
        })
    }

    fn name(target: Target, offsets: &[u32]) -> String {
        match target {
            Target::Function(k) if k.wasm => format!("wasm:{}:{}", k.id, k.func),
            Target::Function(k) => format!("js:{}", k.id),
            // Past the last instruction: a `br_table` that leaves the function.
            Target::Place(at) | Target::Through(at) => match offsets.get(at as usize) {
                Some(offset) => format!("at:{offset}"),
                None => "at:return".to_string(),
            },
        }
    }

    fn dispatcher(
        &self,
        reg: &Registry,
        places: &Places,
        plan: &Plan,
    ) -> Result<Option<Dispatcher>> {
        let counts = places.counts(plan);
        if counts.len() < MIN_HANDLERS {
            return Ok(None);
        }
        let executions: u64 = counts.values().sum();
        let bits: f64 = counts
            .values()
            .map(|c| {
                let p = *c as f64 / executions as f64;
                -p * p.log2()
            })
            .sum();
        let round = |x: f64| (x * 100.0).round() / 100.0;
        let mut order: Vec<(Target, u64)> = counts.into_iter().collect();
        order.sort_by_key(|(target, count)| (std::cmp::Reverse(*count), *target));
        let handler_count = order.len();
        order.truncate(MAX_HANDLERS);
        let script = if places.key.wasm {
            None
        } else {
            let code = self.codes.js(&self.files, reg, places.key.id)?;
            Some((code, self.codes.table(&self.files, reg)?))
        };
        let mut handlers = Vec::with_capacity(order.len());
        for (target, count) in order {
            let mut handler = Handler {
                handler: Self::name(target, &places.offsets),
                count,
                function: None,
                offset: None,
                source_position: None,
                source_range: None,
                source_unavailable: None,
                selected_by: None,
            };
            match target {
                Target::Function(key) => handler.function = Some(describe(reg, key)),
                Target::Place(at) | Target::Through(at) => {
                    handler.offset = places.offsets.get(at as usize).copied();
                    if let Some((code, table)) = &script {
                        let joins = places.joins.get_or_init(|| js_place::joins(code));
                        handler.source_position = js_place::source_position(code, table, joins, at);
                        if handler.source_position.is_none() {
                            handler.source_unavailable = Some(js_place::NO_POSITION);
                        }
                    }
                    handler.selected_by = places.selected_by(plan, target);
                }
            }
            handlers.push(handler);
        }
        Ok(Some(Dispatcher {
            function: describe_with_text(reg, places.key),
            offset: places.offsets[plan.root as usize],
            source_position: script
                .and_then(|(code, _)| code.position_at(places.offsets[plan.root as usize]))
                .map(|p| p.position),
            form: plan.form(),
            executions,
            handler_count,
            effective_handlers: round(bits.exp2()),
            score: round(bits * (executions as f64).log2()),
            handlers_truncated: handler_count > handlers.len(),
            handlers,
            handler_keys: places.handler_keys(plan),
            apart: plan.apart,
            source_range: None,
            source_unavailable: None,
        }))
    }

    /// Where the text of the dispatcher and of each handler function stands.
    fn add_source(&self, reg: &Registry, dispatcher: &mut Dispatcher) -> Result<()> {
        let range = |function: &FnDesc| -> Result<(Option<SourceRange>, Option<&'static str>)> {
            if function.kind != "js" {
                return Ok((None, None));
            }
            Ok(match self.function_text(reg, function.id)? {
                Ok((_, range)) => (Some(range), None),
                Err(why) => (None, Some(why)),
            })
        };
        (dispatcher.source_range, dispatcher.source_unavailable) = range(&dispatcher.function)?;
        for handler in &mut dispatcher.handlers {
            if let Some(function) = &handler.function {
                (handler.source_range, handler.source_unavailable) = range(function)?;
            }
        }
        Ok(())
    }

    /// The offsets of a function at which something chose between handlers.
    fn dispatching_offsets(places: &Places) -> Vec<u32> {
        let mut offsets: Vec<u32> = places
            .plans
            .iter()
            .filter(|plan| places.counts(plan).len() >= MIN_HANDLERS)
            .map(|plan| places.offsets[plan.root as usize])
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        offsets
    }

    /// The JavaScript functions the dispatcher at `offset` chose, by number,
    /// and the dispatcher itself when some handlers are places inside it, with
    /// how many handlers are Wasm functions.
    pub(super) fn dispatcher_functions(
        &self,
        indexed: &Indexed,
        key: FuncKey,
        offset: u32,
    ) -> Result<(Vec<(u32, &'static str)>, usize)> {
        let places = self.places(indexed, key)?;
        let plan = places
            .plans
            .iter()
            .find(|p| places.offsets[p.root as usize] == offset)
            .ok_or_else(|| Self::no_dispatcher(indexed, &places, offset))?;
        let mut wanted = BTreeMap::new();
        let mut wasm = 0;
        for target in places.counts(plan).into_keys() {
            match target {
                Target::Function(f) if !f.wasm => wanted.insert(f.id, "handler"),
                Target::Function(_) => {
                    wasm += 1;
                    None
                }
                Target::Place(_) | Target::Through(_) => wanted.insert(key.id, "dispatcher"),
            };
        }
        Ok((wanted.into_iter().collect(), wasm))
    }

    fn no_dispatcher(indexed: &Indexed, places: &Places, offset: u32) -> StreamError {
        let offsets = Self::dispatching_offsets(places);
        let there = if offsets.is_empty() {
            "no offset of that function does".to_string()
        } else {
            let listed: Vec<String> = offsets.iter().map(u32::to_string).collect();
            format!("the offsets that do are {}", listed.join(", "))
        };
        let so_far = if indexed.settled() { "" } else { " so far" };
        StreamError::new(
            Reason::Undefined,
            format!(
                "offset {offset} chooses between no handlers in that function{so_far}; {there}"
            ),
        )
    }

    /// The places that chose between many handlers, the likeliest dispatcher
    /// first. A call that a branch candidate goes on to is part of that
    /// candidate and not listed again. All counts are of one moment of the
    /// index. At least one function is looked at however short the budget is.
    pub fn dispatchers(&self, limit: usize, budget: Duration) -> Result<Ranking> {
        let began = Instant::now();
        let indexed = self.indexed()?;
        let functions = indexed.index.varied_functions(MIN_HANDLERS)?;
        let mut found = Vec::new();
        let mut apart = Vec::new();
        let mut examined = 0;
        let mut late = false;
        for key in functions.iter().copied().take(MAX_FUNCTIONS) {
            if examined > 0 && began.elapsed() >= budget {
                late = true;
                break;
            }
            examined += 1;
            let places = self.places(&indexed, key)?;
            let parts: Vec<u32> = places
                .plans
                .iter()
                .filter(|plan| plan.apart && !places.counts(plan).is_empty())
                .map(|plan| places.offsets[plan.root as usize])
                .collect();
            if !parts.is_empty() {
                apart.push((describe(&indexed.reg, key), parts));
            }
            let mut part_of = Vec::new();
            let mut own = Vec::new();
            for plan in &places.plans {
                if let Some(d) = self.dispatcher(&indexed.reg, &places, plan)? {
                    if plan.form() == "branch" {
                        part_of.extend(plan.calls.iter().map(|at| places.offsets[*at as usize]));
                    }
                    own.push(d);
                }
            }
            own.retain(|d| d.form == "branch" || !part_of.contains(&d.offset));
            found.append(&mut own);
            // Only the best are kept while many functions are looked at.
            found.sort_by(|a, b| b.score.total_cmp(&a.score));
            found.truncate(limit);
        }
        for dispatcher in &mut found {
            self.add_source(&indexed.reg, dispatcher)?;
        }
        let progress = indexed.progress;
        Ok(Ranking {
            dispatchers: found,
            candidate_functions: functions.len(),
            examined_functions: examined,
            budget_exhausted: late,
            complete: progress.complete
                && progress.error.is_none()
                && examined == functions.len()
                && apart.is_empty(),
            apart,
            progress,
        })
    }

    /// What the dispatcher at `offset` of a function chose each time, in
    /// order.
    pub fn dispatch_sequence(
        &self,
        key: FuncKey,
        offset: u32,
        from: From,
        limit: usize,
        budget: Duration,
    ) -> Result<Sequence> {
        let indexed = self.indexed()?;
        if !self.defines(&indexed, key)? {
            return Ok(Sequence {
                function: describe(&indexed.reg, key),
                offset,
                form: None,
                choices: Vec::new(),
                total_choices: 0,
                next_cursor: None,
                exhausted: false,
                budget_exhausted: false,
                apart: false,
                index_complete: indexed.progress.complete,
                progress: indexed.progress,
            });
        }
        let places = self.places(&indexed, key)?;
        // A branch and a call never stand at one offset.
        let plan = places
            .plans
            .iter()
            .find(|p| places.offsets[p.root as usize] == offset);
        let after_step = match from {
            From::Start => None,
            From::Step(step) => Some(step),
            From::Page(cursor) => {
                if plan.is_none_or(|p| p.reading() != cursor.reading) {
                    return Err(StreamError::new(
                        Reason::Changed,
                        format!(
                            "more of the recording is indexed now, and the place at offset {offset} chooses between other handlers than the pages before this one say; read its sequence again from the start"
                        ),
                    ));
                }
                Some(cursor.step)
            }
        };
        let plan = plan.ok_or_else(|| Self::no_dispatcher(&indexed, &places, offset))?;
        let mut sink = ChoiceSink {
            key,
            plan,
            after_step,
            stop: Stop::default(),
            limit: limit.clamp(1, MAX_CHOICES),
            hits: Vec::new(),
            called: None,
            tail: None,
            full: false,
        };
        let next = self.scan(&indexed, &mut sink, key, after_step, budget)?;
        if next.is_none() && !sink.full && !indexed.growing {
            // A call that is the last thing the stream shows of its frame.
            // While words can still come, the next one may name its handler.
            sink.settle(None);
        }
        let full = sink.full;
        let next = if full { sink.last_step() } else { next };
        Ok(Sequence {
            function: describe(&indexed.reg, key),
            offset,
            form: Some(plan.form()),
            total_choices: places.counts(plan).values().sum(),
            choices: sink
                .hits
                .into_iter()
                .map(|(step, depth, target)| Choice {
                    step,
                    depth,
                    handler: target.map(|t| Self::name(t, &places.offsets)),
                })
                .collect(),
            exhausted: next.is_none(),
            budget_exhausted: next.is_some() && !full,
            apart: plan.apart,
            next_cursor: next.map(|step| {
                let reading = plan.reading();
                PageCursor { step, reading }.to_string()
            }),
            index_complete: indexed.progress.complete,
            progress: indexed.progress,
        })
    }
}

struct ChoiceSink<'p> {
    key: FuncKey,
    plan: &'p Plan,
    after_step: Option<u64>,
    stop: Stop,
    limit: usize,
    hits: Vec<(u64, u32, Option<Target>)>,
    /// A call of the plan that ran and has entered nothing yet: the step after
    /// it and the depth it ran at.
    called: Option<(u64, u32)>,
    /// The tail call whose target is about to be entered.
    tail: Option<(FuncKey, u32)>,
    full: bool,
}

impl ChoiceSink<'_> {
    fn mine(&self, w: &Walker, f: &Frame) -> bool {
        w.func_key(f) == self.key
    }
    fn hit(&mut self, step: u64, depth: u32, target: Option<Target>) -> Flow {
        if self.after_step.is_some_and(|after| step <= after) {
            return Flow::Go;
        }
        if self.hits.len() == self.limit {
            self.full = true;
            return Flow::Stop;
        }
        self.hits.push((step, depth, target));
        Flow::Go
    }
    /// Something else happened: the call that waited entered `target`, or no
    /// function of the stream.
    fn settle(&mut self, target: Option<Target>) -> Flow {
        match self.called.take() {
            Some((step, depth)) => self.hit(step, depth, target),
            None => Flow::Go,
        }
    }
    fn ran(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        for at in &self.plan.calls {
            // A bytecode that jumps or returns calls out first and runs after.
            let entered = *at == f.pc && f.flags & CALLED != 0;
            if (from..to).contains(at) && !entered && self.mine(w, f) {
                let step = w.step + (*at - from) as u64 + 1;
                if self.called.is_some() && self.settle(None) == Flow::Stop {
                    return Flow::Stop;
                }
                self.called = Some((step, w.depth()));
            }
        }
        Flow::Go
    }
}

impl Scan for ChoiceSink<'_> {
    fn stop_at(&mut self, stop: Stop) {
        self.stop = stop;
    }
    fn full(&self) -> bool {
        self.full
    }
    fn last_step(&self) -> Option<u64> {
        self.hits.last().map(|(step, _, _)| *step)
    }
}

impl Sink for ChoiceSink<'_> {
    fn boundary(&mut self, w: &Walker) -> Flow {
        self.stop.flow(w)
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        if self.settle(None) == Flow::Stop {
            return Flow::Stop;
        }
        self.ran(w, f, from, to)
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        if self.settle(None) == Flow::Stop {
            return Flow::Stop;
        }
        self.ran(w, f, f.pc, f.pc + 1)
    }
    fn outcome(&mut self, w: &Walker, f: &Frame, outcome: u32) -> Flow {
        match self.plan.leaves.get(&(f.pc, outcome)) {
            // The call it goes on to says which handler it is.
            None | Some(Target::Through(_)) => Flow::Go,
            Some(target) if self.mine(w, f) => self.hit(w.step + 1, w.depth(), Some(*target)),
            Some(_) => Flow::Go,
        }
    }
    fn enter(&mut self, w: &Walker, caller: Option<&Frame>, callee: &Frame) -> Flow {
        // The instruction that made the call, unless it has entered something
        // before: that was its choice.
        let site = self.tail.take().or_else(|| {
            let frame = caller.filter(|f| f.flags & CALLED == 0)?;
            Some((w.func_key(frame), frame.pc))
        });
        if !site.is_some_and(|(key, at)| key == self.key && self.plan.calls.contains(&at)) {
            return self.settle(None);
        }
        let target = Some(Target::Function(w.func_key(callee)));
        let (step, depth) = self.called.take().unwrap_or((w.step, w.depth() - 1));
        // A call the frame made before this read began has the same step.
        self.hit(step, depth, target)
    }
    fn leave(&mut self, w: &Walker, f: &Frame, how: Leave) -> Flow {
        if how == Leave::Replaced {
            // The entry of its target follows at once.
            self.tail = Some((w.func_key(f), f.pc));
            return Flow::Go;
        }
        self.settle(None)
    }
}
