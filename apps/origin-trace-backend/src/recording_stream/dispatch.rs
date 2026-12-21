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
//! characters has the same form as an interpreter's. Nothing here knows the
//! numbers of the bytecode, so two numbers that run one handler are one handler
//! in the answer.
use super::{
    dispatch_tree,
    error::{Reason, Result, StreamError},
    js_code::{JClass, JsCode},
    query::{FnDesc, Scan, describe, describe_with_text},
    reader::StreamReader,
    walk::{Flow, Frame, FuncKey, Leave, Sink, Walker},
    wasm_map::WKind,
    words::Pos,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};

/// Handlers a place must have reached to be a candidate. Two is any branch.
const MIN_HANDLERS: usize = 3;
/// Functions looked at for candidates, the busiest first.
const MAX_FUNCTIONS: usize = 1024;
/// Handlers listed per candidate, the most frequent first.
pub const MAX_HANDLERS: usize = 128;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_position: Option<u32>,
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
    pub form: &'static str,
    pub choices: Vec<Choice>,
    pub next_after_step: Option<u64>,
    pub exhausted: bool,
    pub index_complete: bool,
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
}

impl Plan {
    fn form(&self) -> &'static str {
        if self.leaves.is_empty() {
            "call"
        } else {
            "branch"
        }
    }
}

/// One function's places and the counts of the index for them.
struct Places {
    key: FuncKey,
    offsets: Vec<u32>,
    plans: Vec<Plan>,
    outcomes: HashMap<(u32, u32), u64>,
    callees: BTreeMap<u32, Vec<(FuncKey, u64)>>,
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
        let Some(insn) = code.insns.get(at as usize) else {
            continue;
        };
        if std::mem::replace(&mut seen[at as usize], true) {
            continue;
        }
        match insn.class {
            JClass::Plain | JClass::TraceEnter => open.push(at + 1),
            JClass::Jump | JClass::JumpLoop => open.push(insn.a),
            JClass::JumpIf => open.extend([at + 1, insn.a]),
            JClass::Switch => {
                open.push(at + 1);
                open.extend((0..insn.b).filter_map(|index| code.switch_target(at, index).ok()));
            }
            _ => {}
        }
    }
    false
}

impl StreamReader {
    fn places(&self, key: FuncKey) -> Result<Places> {
        let reg = self.registry()?;
        let ordinal_of = |offset: Option<u32>| {
            offset.ok_or_else(|| {
                StreamError::new(
                    Reason::Index,
                    "a counted site is no instruction of its function",
                )
            })
        };
        let sites = self.with_index(|i| i.sites(key))?;
        let calls = self.with_index(|i| i.call_sites(key))?;
        let mut outcomes = HashMap::new();
        let mut callees: BTreeMap<u32, Vec<(FuncKey, u64)>> = BTreeMap::new();
        let mut plans = Vec::new();
        let offsets: Vec<u32>;
        if key.wasm {
            let code = self.codes.wasm(&self.files, &reg, key.id, key.func)?;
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
                    plans.push(Plan {
                        root: at as u32,
                        leaves: code
                            .table_of(op)
                            .iter()
                            .enumerate()
                            .map(|(i, to)| ((at as u32, i as u32), Target::Place(*to)))
                            .collect(),
                        calls: Vec::new(),
                    });
                }
            }
        } else {
            let code = self.codes.js(&self.files, &reg, key.id)?;
            let table = self.codes.table(&self.files, &reg)?;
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
                });
            }
        }
        for at in callees.keys() {
            plans.push(Plan {
                root: *at,
                leaves: HashMap::new(),
                calls: vec![*at],
            });
        }
        Ok(Places {
            key,
            offsets,
            plans,
            outcomes,
            callees,
        })
    }

    fn position(&self, key: FuncKey, ordinal: u32, exact_place: bool) -> Result<Option<u32>> {
        if key.wasm {
            return Ok(None);
        }
        let reg = self.registry()?;
        let code = self.codes.js(&self.files, &reg, key.id)?;
        let Some(insn) = code.insns.get(ordinal as usize) else {
            return Ok(None);
        };
        // A place control jumps to is the start of a statement, whose position
        // stands at one of its first bytecodes and not before it.
        let found = if exact_place {
            let at = code.positions.partition_point(|p| p.offset < insn.offset);
            code.positions.get(at).copied()
        } else {
            code.position_at(insn.offset)
        };
        Ok(found.map(|p| p.position))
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

    fn dispatcher(&self, places: &Places, plan: &Plan) -> Result<Option<Dispatcher>> {
        let mut counts: BTreeMap<Target, u64> = BTreeMap::new();
        for (decision, target) in &plan.leaves {
            if let Some(count) = places.outcomes.get(decision)
                && !matches!(target, Target::Through(_))
            {
                *counts.entry(*target).or_default() += count;
            }
        }
        for at in &plan.calls {
            for (callee, count) in places.callees.get(at).into_iter().flatten() {
                *counts.entry(Target::Function(*callee)).or_default() += count;
            }
        }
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
        let reg = self.registry()?;
        let mut handlers = Vec::with_capacity(order.len());
        for (target, count) in order {
            let mut handler = Handler {
                handler: Self::name(target, &places.offsets),
                count,
                function: None,
                offset: None,
                source_position: None,
            };
            match target {
                Target::Function(key) => handler.function = Some(describe(&reg, key)),
                Target::Place(at) | Target::Through(at) => {
                    handler.offset = places.offsets.get(at as usize).copied();
                    handler.source_position = self.position(places.key, at, true)?;
                }
            }
            handlers.push(handler);
        }
        Ok(Some(Dispatcher {
            function: describe_with_text(&reg, places.key),
            offset: places.offsets[plan.root as usize],
            source_position: self.position(places.key, plan.root, false)?,
            form: plan.form(),
            executions,
            handler_count,
            effective_handlers: round(bits.exp2()),
            score: round(bits * (executions as f64).log2()),
            handlers_truncated: handler_count > handlers.len(),
            handlers,
        }))
    }

    /// The places that chose between many handlers, the likeliest dispatcher
    /// first. A call that a branch candidate goes on to is part of that
    /// candidate and not listed again.
    pub fn dispatchers(&self, limit: usize) -> Result<Vec<Dispatcher>> {
        let functions = self.with_index(|i| i.varied_functions(MIN_HANDLERS, MAX_FUNCTIONS))?;
        let mut found = Vec::new();
        for key in functions {
            let places = self.places(key)?;
            let mut part_of = Vec::new();
            let mut own = Vec::new();
            for plan in &places.plans {
                if let Some(d) = self.dispatcher(&places, plan)? {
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
        Ok(found)
    }

    /// What the dispatcher at `offset` of a function chose each time, in
    /// order, after `after_step`.
    pub fn dispatch_sequence(
        &self,
        key: FuncKey,
        offset: u32,
        after_step: Option<u64>,
        limit: usize,
        budget: Duration,
    ) -> Result<Sequence> {
        let progress = self.progress()?;
        let places = self.places(key)?;
        // A branch and a call never stand at one offset.
        let plan = places
            .plans
            .iter()
            .find(|p| places.offsets[p.root as usize] == offset)
            .ok_or_else(|| {
                StreamError::new(
                    Reason::Undefined,
                    format!(
                        "offset {offset} is no place of that function that chooses between handlers"
                    ),
                )
            })?;
        let mut sink = ChoiceSink {
            key,
            plan,
            after_step,
            stop_at: None,
            limit: limit.clamp(1, super::query::MAX_PAGE),
            hits: Vec::new(),
            called: None,
            full: false,
        };
        let next = self.scan(&mut sink, key, after_step, budget)?;
        if next.is_none() && !sink.full {
            // A call that is the last thing the stream shows of its frame.
            sink.settle(None);
        }
        let next = if sink.full { sink.last_step() } else { next };
        Ok(Sequence {
            function: describe(&*self.registry()?, key),
            offset,
            form: plan.form(),
            choices: sink
                .hits
                .into_iter()
                .map(|(step, depth, target)| Choice {
                    step,
                    depth,
                    handler: target.map(|t| Self::name(t, &places.offsets)),
                })
                .collect(),
            next_after_step: next,
            exhausted: next.is_none(),
            index_complete: progress.complete,
        })
    }
}

struct ChoiceSink<'p> {
    key: FuncKey,
    plan: &'p Plan,
    after_step: Option<u64>,
    stop_at: Option<Pos>,
    limit: usize,
    hits: Vec<(u64, u32, Option<Target>)>,
    /// A call of the plan that ran and has entered nothing yet: the step after
    /// it and the depth it ran at.
    called: Option<(u64, u32)>,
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
            if (from..to).contains(at) && self.mine(w, f) {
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
    fn stop_at(&mut self, place: Option<Pos>) {
        self.stop_at = place;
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
        match self.stop_at {
            Some(stop) if w.pos() >= stop => Flow::Stop,
            _ => Flow::Go,
        }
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
        let Some(caller) = caller else {
            return self.settle(None);
        };
        if !(self.plan.calls.contains(&caller.pc) && self.mine(w, caller)) {
            return self.settle(None);
        }
        let target = Some(Target::Function(w.func_key(callee)));
        let (step, depth) = self.called.take().unwrap_or((w.step, w.depth() - 1));
        // A call the frame made before this read began has the same step.
        self.hit(step, depth, target)
    }
    fn leave(&mut self, _w: &Walker, _f: &Frame, _how: Leave) -> Flow {
        self.settle(None)
    }
}
