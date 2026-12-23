//! Questions put to one stream: every execution of one site, where an event
//! stands in the flow, and a function's summary. The steps of the execution are
//! in `steps`.
//!
//! Every answer is bounded: a page holds at most the limit it was asked for,
//! and a search that has not finished says where it stopped so the caller
//! asks again from there. Answers name code by module offset, function
//! index, function number, script and source position, which join with the
//! Wasm and source tools. They carry no source text, bytecode, disassembly
//! or values: those stay behind the content permission and are not here.
use super::{
    error::{Reason, Result, StreamError},
    index::{Checkpoint, Index},
    js_code::JClass,
    reader::{Indexed, Place, Progress, StreamReader},
    registry::{Registry, script_flag},
    stats::EventRow,
    verify::Verdict,
    walk::{Flow, Frame, FrameKind, FuncKey, Prog, Sink, Walker, counts_as_wasm},
    wasm_map::WKind,
    words::Pos,
};
use serde::{Serialize, Serializer};
use std::time::{Duration, Instant};

pub const MAX_PAGE: usize = 1000;
/// Stretches a search visits before it reports where it got to.
const MAX_STRETCHES: usize = 4096;

/// A function as the stream names it, with what a join needs.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct FnDesc {
    /// `wasm` or `js`.
    pub kind: &'static str,
    /// Wasm: the module number in the stream; JavaScript: the function number.
    pub id: u32,
    /// Wasm: the function index in the module. Absent for JavaScript, whose
    /// functions have only a number (`id`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<u32>,
    /// Wasm: the SHA-256 of the module's bytes, which joins with the module's
    /// artifact.
    pub module_sha256: Option<String>,
    pub script_id: Option<u32>,
    pub literal_id: Option<u32>,
    /// Source range of a JavaScript function.
    pub source_start: Option<u32>,
    pub source_end: Option<u32>,
    /// Where the text of the function's script is stored. Only the function
    /// reads of `get_recording_functions` say it; a step does not repeat it
    /// on every item. Named so that no MCP client mistakes it for content.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_location: Option<TextLocation>,
}

/// Where the source text of a script is in the stream: the blob that holds it
/// and its SHA-256, never the text. A script V8 had no text for says so. The
/// offsets are the raw origin of the record. This gives no file, line or
/// column of a position and does not look for a `sourceURL` comment: V8's
/// shown place follows the rules of the contract's "Scripts" paragraph, which
/// a consumer that shows one must apply itself.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct TextLocation {
    pub script_id: u32,
    /// The blob number of the whole source, or `None` when V8 had no text.
    pub blob: Option<u64>,
    pub sha256: Option<String>,
    /// The length the stream says, in UTF-16 units, which this reader checked
    /// against the bytes of the blob.
    pub utf16_units: u64,
    /// The blob of the name or URL, if the script has one.
    pub name_blob: Option<u64>,
    pub name_sha256: Option<String>,
    pub flags: u64,
    /// V8 had no text for the script, so the stream is not whole in its
    /// JavaScript.
    pub missing: bool,
    /// Lines before the text in its resource, from the fifth word of the
    /// record (a 32-bit two's complement number, so possibly negative).
    pub line_offset: i32,
    /// Columns before the text on its first line, from the same word.
    pub column_offset: i32,
}

/// `describe` for a function read, which adds where its script's text is.
pub fn describe_with_text(reg: &Registry, key: FuncKey) -> FnDesc {
    let mut desc = describe(reg, key);
    if let Some(script) = desc.script_id.and_then(|id| reg.script(id)) {
        let sha = |number: u64| reg.blob(number).map(|b| hex(&b.sha256));
        desc.text_location = Some(TextLocation {
            script_id: script.id,
            blob: (script.blob != 0).then_some(script.blob),
            sha256: sha(script.blob),
            utf16_units: script.units,
            name_blob: (script.name_blob != 0).then_some(script.name_blob),
            name_sha256: sha(script.name_blob),
            flags: script.flags,
            missing: script.flags & script_flag::NO_SOURCE != 0,
            line_offset: script.origin.line_offset,
            column_offset: script.origin.column_offset,
        });
    }
    desc
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn describe(reg: &Registry, key: FuncKey) -> FnDesc {
    if key.wasm {
        FnDesc {
            kind: "wasm",
            id: key.id,
            function: Some(key.func),
            module_sha256: reg.module(key.id).map(|m| hex(&m.sha256)),
            script_id: None,
            literal_id: None,
            source_start: None,
            source_end: None,
            text_location: None,
        }
    } else {
        let f = reg.function(key.id);
        FnDesc {
            kind: "js",
            id: key.id,
            function: None,
            module_sha256: None,
            script_id: f.map(|f| f.script_id),
            literal_id: f.map(|f| f.literal_id),
            source_start: f.map(|f| f.start),
            source_end: f.map(|f| f.end),
            text_location: None,
        }
    }
}

/// The outcome of a switch that found no case and went on to the next
/// bytecode, as the walker reports it. An answer writes it as `none`, so that
/// it is not read as a case of that number.
const NO_CASE: u32 = u32::MAX;

fn outcome_value(outcome: u32) -> serde_json::Value {
    match outcome {
        NO_CASE => "none".into(),
        taken => taken.into(),
    }
}

pub(super) fn outcome_or_none<S: Serializer>(
    outcome: &Option<u32>,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    outcome.map(outcome_value).serialize(s)
}

fn counted_outcomes<S: Serializer>(
    outcomes: &[(u32, u64)],
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_seq(outcomes.iter().map(|(o, count)| (outcome_value(*o), count)))
}

/// The place a frame is at, as offsets.
pub(super) fn frame_site(w: &Walker, f: &Frame) -> (Option<u32>, Option<u32>) {
    match f.kind {
        FrameKind::Wasm => (
            w.wasm_fn(f.id, f.func)
                .ok()
                .and_then(|c| c.offsets.get(f.pc as usize).copied()),
            None,
        ),
        FrameKind::Js => match w.js_fn(f.id) {
            Ok(code) => match code.insns.get(f.pc as usize) {
                Some(insn) => (
                    Some(insn.offset),
                    code.position_at(insn.offset).map(|p| p.position),
                ),
                None => (None, None),
            },
            Err(_) => (None, None),
        },
    }
}

/// Executions of one site.
struct SiteSink {
    key: FuncKey,
    ordinal: u32,
    after_step: Option<u64>,
    stop: Stop,
    limit: usize,
    hits: Vec<SiteHit>,
    full: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SiteHit {
    pub step: u64,
    pub word: u64,
    pub bits: u32,
    pub depth: u32,
    /// The decision the site took, when it takes one.
    #[serde(serialize_with = "outcome_or_none")]
    pub outcome: Option<u32>,
}

impl SiteSink {
    fn hit(&mut self, w: &Walker, step: u64) -> Flow {
        if self.after_step.is_some_and(|after| step <= after) {
            return Flow::Go;
        }
        if self.hits.len() == self.limit {
            self.full = true;
            return Flow::Stop;
        }
        let pos = w.pos();
        self.hits.push(SiteHit {
            step,
            word: pos.word,
            bits: pos.bits,
            depth: w.depth(),
            outcome: None,
        });
        Flow::Go
    }
    fn mine(&self, w: &Walker, f: &Frame) -> bool {
        w.func_key(f) == self.key
    }
}

/// A sink that looks for the executions of something in one function, and that
/// `StreamReader::scan` drives over the stretches the function ran in.
pub(super) trait Scan: Sink {
    /// When to stop, besides at the end.
    fn stop_at(&mut self, stop: Stop);
    /// It holds as many hits as were asked for, and there is one more.
    fn full(&self) -> bool;
    /// The step of the last hit it holds.
    fn last_step(&self) -> Option<u64>;
}

/// When a walk stops at a boundary: at a place, as its position and step, or
/// at a time.
#[derive(Clone, Copy, Default)]
pub(super) struct Stop {
    place: Option<(Pos, u64)>,
    time: Option<Instant>,
}

impl Stop {
    pub(super) fn flow(&self, w: &Walker) -> Flow {
        let there = self.place.is_some_and(|place| (w.pos(), w.step) >= place);
        if there || self.time.is_some_and(|time| Instant::now() >= time) {
            return Flow::Stop;
        }
        Flow::Go
    }
}

impl Scan for SiteSink {
    fn stop_at(&mut self, stop: Stop) {
        self.stop = stop;
    }
    fn full(&self) -> bool {
        self.full
    }
    fn last_step(&self) -> Option<u64> {
        self.hits.last().map(|h| h.step)
    }
}

impl Sink for SiteSink {
    fn boundary(&mut self, w: &Walker) -> Flow {
        self.stop.flow(w)
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        if self.ordinal >= from && self.ordinal < to && self.mine(w, f) {
            return self.hit(w, w.step + (self.ordinal - from) as u64);
        }
        Flow::Go
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        if f.pc == self.ordinal && self.mine(w, f) {
            return self.hit(w, w.step);
        }
        Flow::Go
    }
    fn outcome(&mut self, w: &Walker, f: &Frame, outcome: u32) -> Flow {
        if f.pc == self.ordinal
            && self.mine(w, f)
            && let Some(last) = self.hits.last_mut()
            && last.step == w.step
        {
            last.outcome = Some(outcome);
        }
        Flow::Go
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SitePage {
    pub function: FnDesc,
    pub offset: u32,
    pub hits: Vec<SiteHit>,
    /// Ask again with this `after_step` for more. `None` too when the function
    /// is `not_yet` there: the same question is the one to ask again.
    pub next_after_step: Option<u64>,
    /// Every stretch of the stream the index says the function ran in was
    /// read.
    pub exhausted: bool,
    /// The index covers the whole stream, so the stretches skipped were
    /// skipped with reason.
    pub index_complete: bool,
    /// The function is not in the index, and can still come.
    #[serde(skip)]
    pub not_yet: bool,
    #[serde(skip)]
    pub progress: Progress,
}

#[derive(Clone, Debug, Serialize)]
pub struct Located {
    pub event: EventFacts,
    pub step: u64,
    pub word: u64,
    pub bits: u32,
    /// The frames at that place, outermost first.
    pub stack: Vec<StackFrame>,
}

#[derive(Clone, Debug, Serialize)]
pub struct EventFacts {
    pub process_id: u32,
    pub thread_id: u32,
    pub sequence: u64,
    pub category: u16,
    pub kind: u16,
    pub time_ns: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct StackFrame {
    pub function: FnDesc,
    pub instance: Option<u32>,
    pub offset: Option<u32>,
    pub source_position: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BranchSite {
    pub offset: u32,
    /// Outcome and how many times it was taken.
    #[serde(serialize_with = "counted_outcomes")]
    pub outcomes: Vec<(u32, u64)>,
    /// The site jumps back: its taken count is the loop's iterations.
    pub loop_site: bool,
    pub source_position: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Edge {
    /// `None` is the host or the top of the stack.
    pub function: Option<FnDesc>,
    pub count: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct FunctionSummary {
    pub function: FnDesc,
    pub entered: u64,
    pub steps: u64,
    pub branches: Vec<BranchSite>,
    pub callers: Vec<Edge>,
    pub callees: Vec<Edge>,
    /// The counts cover the stream up to this word.
    pub indexed_words: u64,
}

pub const NOT_RUN: &str = "The stream does not show that function running";

pub(super) fn limit_of(limit: usize) -> usize {
    limit.clamp(1, MAX_PAGE)
}

impl StreamReader {
    /// Whether the indexed part of the stream defines a function. One it does
    /// not define can still come while the index or the stream grows; after
    /// that, naming it is the request's mistake, and what the decoder says
    /// about a missing definition is about a stream that runs one.
    pub(super) fn defines(&self, indexed: &Indexed, key: FuncKey) -> Result<bool> {
        let reg = &indexed.reg;
        let defined = if key.wasm {
            reg.module(key.id).is_some()
                && self
                    .codes
                    .module(&self.files, reg, key.id)?
                    .defines(key.func)
        } else {
            reg.function(key.id).is_some()
        };
        if defined || !indexed.settled() {
            return Ok(defined);
        }
        Err(StreamError::new(Reason::Undefined, NOT_RUN))
    }

    /// Every execution of the instruction at `offset` of one function, in
    /// order, after `after_step`.
    pub fn site(
        &self,
        key: FuncKey,
        offset: u32,
        after_step: Option<u64>,
        limit: usize,
        budget: Duration,
    ) -> Result<SitePage> {
        let limit = limit_of(limit);
        let indexed = self.indexed()?;
        let reg = indexed.reg.clone();
        if !self.defines(&indexed, key)? {
            return Ok(SitePage {
                function: describe(&reg, key),
                offset,
                hits: Vec::new(),
                next_after_step: None,
                exhausted: false,
                index_complete: indexed.progress.complete,
                not_yet: true,
                progress: indexed.progress,
            });
        }
        let ordinal = if key.wasm {
            self.codes
                .wasm(&self.files, &reg, key.id, key.func)?
                .ordinal(offset)
        } else {
            self.codes.js(&self.files, &reg, key.id)?.ordinal(offset)
        }
        .ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("offset {offset} is no instruction of that function"),
            )
        })?;
        let mut sink = SiteSink {
            key,
            ordinal,
            after_step,
            stop: Stop::default(),
            limit,
            hits: Vec::new(),
            full: false,
        };
        let next = self.scan(&indexed, &mut sink, key, after_step, budget)?;
        Ok(SitePage {
            function: describe(&reg, key),
            offset,
            hits: sink.hits,
            next_after_step: next,
            exhausted: next.is_none(),
            index_complete: indexed.progress.complete,
            not_yet: false,
            progress: indexed.progress,
        })
    }

    /// Walks the stretches of the stream that `key` ran in, after
    /// `after_step`, until the sink is full, the budget is spent or the stream
    /// ends. Returns the step to go on after, or `None` when every such stretch
    /// was read.
    pub(super) fn scan<S: Scan>(
        &self,
        indexed: &Indexed,
        sink: &mut S,
        key: FuncKey,
        after_step: Option<u64>,
        budget: Duration,
    ) -> Result<Option<u64>> {
        let began = Instant::now();
        let index = &indexed.index;
        let walker = |at: &Checkpoint| {
            Walker::resume(&self.files, &self.codes, indexed.reg.clone(), &at.snapshot)
        };
        let checkpoint = |word: u64| {
            index
                .checkpoint_before_word(word)?
                .ok_or_else(|| StreamError::new(Reason::Index, "a stretch has no checkpoint"))
        };
        let first = indexed.start_for(Place::Step(after_step.unwrap_or(0)))?;
        let words = index.checkpoint_words(first.word(), MAX_STRETCHES + 1)?;
        if words.is_empty() {
            // No stretch is indexed, so none is known to hold the function: the
            // read is over when the index will not grow, and else goes on later.
            return Ok((!indexed.progress.complete).then(|| after_step.unwrap_or(0)));
        }
        // The checkpoint every stretch before which was read or skipped.
        let mut passed = None;
        let mut exhausted = true;
        for pair in words.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            // A stretch of definitions runs nothing, and a read that stopped
            // after one would name the step it began at for ever.
            if let Some(place) = passed
                && began.elapsed() > budget
                && (sink.last_step().is_some()
                    || step_before(index, place)? > after_step.unwrap_or(0))
            {
                exhausted = false;
                break;
            }
            let bloom = index.bloom_at(a)?;
            if !bloom.is_some_and(|b| b.may_contain(key)) {
                passed = Some(b);
                continue;
            }
            // The stretch ends where the next begins, which can be in the
            // middle of a word of decisions.
            let end = checkpoint(b)?;
            sink.stop_at(Stop {
                place: Some((end.snapshot.pos, end.step())),
                time: None,
            });
            walker(&checkpoint(a)?)?.run(sink)?;
            if sink.full() {
                exhausted = false;
                break;
            }
            passed = Some(b);
        }
        if exhausted {
            // The tail after the last checkpoint is not in any filter.
            let tail = match words.last() {
                Some(&word) if words.len() <= MAX_STRETCHES => Some(word),
                _ => None,
            };
            if let Some(word) = tail {
                // What is left when the index will not grow is less than one
                // stretch, and it is read whole. Before that it is all the
                // builder has not reached, so it has what is left of the
                // budget; the next read starts where the builder is then.
                sink.stop_at(Stop {
                    place: None,
                    time: (!indexed.progress.complete).then(|| began + budget),
                });
                let mut walker = walker(&checkpoint(word)?)?;
                walker.settled_only = indexed.growing;
                if walker.run(sink)? == Prog::Halt || sink.full() {
                    exhausted = false;
                }
            } else {
                exhausted = false;
            }
        }
        if exhausted {
            return Ok(None);
        }
        if let Some(step) = sink.last_step() {
            return Ok(Some(step));
        }
        // Nothing was found in what there was time for: go on where the read
        // got to.
        let place = passed.unwrap_or_else(|| first.word());
        Ok(Some(
            step_before(index, place)?.max(after_step.unwrap_or(0)),
        ))
    }

    /// Where an event copy stands in the flow.
    pub fn locate(&self, process_id: u32, sequence: u64) -> Result<Option<Located>> {
        let Some(row) = self.with_index(|i| i.event(process_id, sequence))? else {
            return Ok(None);
        };
        let start = self.start_for(Place::Word(row.word))?;
        let mut walker = self.walker_at(&start)?;
        struct Stop(u64);
        impl Sink for Stop {
            fn boundary(&mut self, w: &Walker) -> Flow {
                if w.pos().word >= self.0 {
                    Flow::Stop
                } else {
                    Flow::Go
                }
            }
        }
        walker.run(&mut Stop(row.word))?;
        walker.settle_returned_wasm()?;
        let stack = walker
            .frames
            .iter()
            // The stand-in of a host function a tail call reached is no frame.
            .filter(|f| f.kind == FrameKind::Js || counts_as_wasm(f))
            .map(|f| {
                let (offset, source_position) = frame_site(&walker, f);
                StackFrame {
                    function: describe(&walker.reg, walker.func_key(f)),
                    instance: (f.kind == FrameKind::Wasm).then_some(f.id),
                    offset,
                    source_position,
                }
            })
            .collect();
        let pos = walker.pos();
        Ok(Some(Located {
            event: facts(&row),
            step: walker.step,
            word: pos.word,
            bits: pos.bits,
            stack,
        }))
    }

    /// What is known of a function that is not in the index and can still come.
    pub fn no_summary_yet(&self, key: FuncKey) -> Result<FunctionSummary> {
        let indexed = self.indexed()?;
        Ok(FunctionSummary {
            function: describe(&indexed.reg, key),
            entered: 0,
            steps: 0,
            branches: Vec::new(),
            callers: Vec::new(),
            callees: Vec::new(),
            indexed_words: indexed.progress.indexed_words,
        })
    }

    /// One function's counts, branch outcomes, loops and neighbours.
    pub fn function_summary(
        &self,
        key: FuncKey,
        edge_limit: usize,
    ) -> Result<Option<FunctionSummary>> {
        let Some(stat) = self.with_index(|i| i.fn_stat(key))? else {
            return Ok(None);
        };
        let reg = self.registry()?;
        let sites = self.with_index(|i| i.sites(key))?;
        let mut branches: Vec<BranchSite> = Vec::new();
        let code = if key.wasm {
            Code::Wasm(self.codes.wasm(&self.files, &reg, key.id, key.func)?)
        } else {
            Code::Js(self.codes.js(&self.files, &reg, key.id)?)
        };
        for (offset, outcome, count) in sites {
            match branches.last_mut() {
                Some(site) if site.offset == offset => site.outcomes.push((outcome, count)),
                _ => branches.push(BranchSite {
                    offset,
                    outcomes: vec![(outcome, count)],
                    loop_site: code.loops(offset, outcome),
                    source_position: code.position(offset),
                }),
            }
        }
        for site in &mut branches {
            site.loop_site = site
                .outcomes
                .iter()
                .any(|(o, _)| code.loops(site.offset, *o));
        }
        let edges = |callers: bool| -> Result<Vec<Edge>> {
            Ok(self
                .with_index(|i| i.edges(key, callers, limit_of(edge_limit)))?
                .into_iter()
                .map(|(other, count)| Edge {
                    function: other.map(|k| describe(&reg, k)),
                    count,
                })
                .collect())
        };
        let indexed = self
            .with_index(|i| i.last_checkpoint())?
            .map_or(0, |c| c.word());
        Ok(Some(FunctionSummary {
            function: describe_with_text(&reg, key),
            entered: stat.entered,
            steps: stat.steps,
            branches,
            callers: edges(true)?,
            callees: edges(false)?,
            indexed_words: indexed,
        }))
    }

    /// Functions the stream ran, in key order, after `after`.
    pub fn functions(
        &self,
        wasm: Option<bool>,
        id: Option<u32>,
        after: Option<FuncKey>,
        limit: usize,
    ) -> Result<Vec<(FnDesc, u64, u64)>> {
        let reg = self.registry()?;
        Ok(self
            .with_index(|i| i.functions(wasm, id, after, limit_of(limit)))?
            .into_iter()
            .map(|(key, stat)| (describe_with_text(&reg, key), stat.entered, stat.steps))
            .collect())
    }

    pub fn verdict_now(&self) -> Result<Verdict> {
        self.verdict(Some(Duration::ZERO))
    }
}

/// The step to go on after so that nothing from the checkpoint at `word` on is
/// missed: an instruction that runs first after it has the checkpoint's own
/// step.
fn step_before(index: &Index, word: u64) -> Result<u64> {
    Ok(index
        .checkpoint_before_word(word)?
        .map_or(0, |c| c.step().saturating_sub(1)))
}

fn facts(row: &EventRow) -> EventFacts {
    EventFacts {
        process_id: row.process_id,
        thread_id: row.thread_id,
        sequence: row.sequence,
        category: row.category,
        kind: row.kind,
        time_ns: row.time_ns,
    }
}

enum Code {
    Wasm(std::sync::Arc<super::wasm_map::WasmFn>),
    Js(std::sync::Arc<super::js_code::JsCode>),
}

impl Code {
    /// Whether taking `outcome` at `offset` goes back, so the count is the
    /// iterations of a loop.
    fn loops(&self, offset: u32, outcome: u32) -> bool {
        match self {
            Code::Wasm(code) => {
                let Some(at) = code.ordinal(offset) else {
                    return false;
                };
                let op = code.ops[at as usize];
                match op.kind {
                    // A `br` to a loop takes a tick of 1.
                    WKind::Br => op.b == 1 && outcome == 1,
                    WKind::BrIf => outcome == 1 && op.a <= at,
                    WKind::BrTable => code
                        .table_of(&op)
                        .get(outcome as usize)
                        .is_some_and(|t| *t <= at),
                    _ => false,
                }
            }
            Code::Js(code) => code
                .ordinal(offset)
                .is_some_and(|at| code.insns[at as usize].class == JClass::JumpLoop),
        }
    }
    fn position(&self, offset: u32) -> Option<u32> {
        match self {
            Code::Wasm(_) => None,
            Code::Js(code) => code.position_at(offset).map(|p| p.position),
        }
    }
}
