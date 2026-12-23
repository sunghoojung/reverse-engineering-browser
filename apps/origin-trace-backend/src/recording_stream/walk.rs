//! The walker: stored code plus a stream, rebuilt into the execution.
//!
//! The walker keeps the frame stack of the isolate's thread, JavaScript and
//! Wasm frames in one stack, and reads the stream the way the writer wrote it:
//! it runs each frame's code and asks the stream only what the code cannot
//! say. A conditional jump takes one decision from the stream; a call-out
//! shows as an entry or a record that names the instruction it stands at;
//! straight-line code is crossed in one piece without being looked at. When
//! the words and the code disagree the walker stops with the place and the
//! reason. It never guesses past a disagreement.
//!
//! Readers hang on the walker through a [`Sink`]: the index counts, a page
//! lists steps, a search looks for one site. All of them see the same
//! execution because there is one decoder.
//!
//! A frame's `pc` is the ordinal of the instruction it is at. `EMITTED`
//! says its step was already reported, so a frame that waits for a callee or
//! for a decision is not reported twice.
use super::{
    code_cache::CodeCache,
    cursor::{Cursor, Item, Record},
    error::{Reason, Result, StreamError},
    inputs::Inputs,
    js_code::JsCode,
    registry::Registry,
    source::WordSource,
    wasm_map::WasmFn,
    words::{Pos, kind, kind_name},
};
use crate::count_text::plural;
use std::{collections::BTreeMap, sync::Arc};

pub const EMITTED: u16 = 1;
/// A Wasm frame whose entry tick is not read yet.
pub const FRESH: u16 = 2;
/// A Wasm frame parked at a call.
pub const CALLING: u16 = 4;
/// The call is to a host function: more call-outs may follow.
pub const HOST: u16 = 8;
/// The call ends with a return bit.
pub const RET_BIT: u16 = 16;
/// A tail call to a host function: the frame leaves when it returns.
pub const TAIL: u16 = 32;
/// An exception is leaving the frame: only unwinding records can follow.
pub const FLIGHT: u16 = 64;
/// A JavaScript frame parked at a bytecode that does not run yet and that
/// something called out of first: its own decision (a jump, a return) comes
/// after the callee, as for any frame that waits at its call.
pub const PARKED: u16 = 128;
/// The instruction the frame is at has entered a function already. A builtin
/// or a host function it calls can call back many times, and a tail call puts
/// its target above the same caller: only the first entry is what the
/// instruction called. Gone as soon as the frame is at another instruction.
pub const CALLED: u16 = 256;

/// Whether a frame is one of V8's Wasm frames. The stand-in a tail call to a
/// host function leaves is not: it only holds the place of the host function
/// whose calls out follow, and it owns nothing else.
pub fn counts_as_wasm(f: &Frame) -> bool {
    f.kind == FrameKind::Wasm && f.flags & TAIL == 0
}

/// How a frame came to be: the contract's routes for JavaScript, and the
/// Wasm ways after them.
pub mod route {
    #![allow(dead_code)]
    pub const DIRECT: u8 = 0;
    pub const BUILTIN: u8 = 1;
    pub const HOST: u8 = 2;
    pub const WASM: u8 = 3;
    pub const WASM_CALL: u8 = 10;
    pub const WASM_INDIRECT: u8 = 11;
    pub const WASM_ENTER: u8 = 12;
    pub const WASM_TAIL: u8 = 13;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Wasm,
    Js,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub flags: u16,
    pub route: u8,
    /// Wasm: the instance number. JavaScript: the function number.
    pub id: u32,
    /// Wasm: the function index in its module. JavaScript: 0.
    pub func: u32,
    /// Ordinal of the instruction the frame is at.
    pub pc: u32,
    /// JavaScript: the debug context ID of the frame's realm.
    pub realm: u64,
}

/// What a function is, apart from which activation of it runs: Wasm by module
/// and function index, JavaScript by function number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FuncKey {
    pub wasm: bool,
    /// The module number, or the function number.
    pub id: u32,
    pub func: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Go,
    Stop,
}

/// Why `run` returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prog {
    Go,
    /// The stream holds no more words, or ends inside a record or a symbol.
    End,
    /// A sink stopped the walk.
    Halt,
}

/// What one micro-step of a JavaScript frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Micro {
    /// The frame stands at the bytecode it was asked to reach, which has run.
    Done,
    Progress,
    End,
    Halt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Return,
    Unwind,
    /// A tail call replaced the frame.
    Replaced,
}

/// What a reader sees of the execution. Every method has a default that does
/// nothing and continues. Only `boundary` may stop a walk that is meant to
/// continue later.
#[allow(unused_variables)]
pub trait Sink {
    /// Between two units of work, and between two annotation records, where a
    /// checkpoint is consistent.
    fn boundary(&mut self, w: &Walker) -> Flow {
        Flow::Go
    }
    /// A record that is not an instruction's own: an event, a task, a
    /// definition, an unwinding record.
    fn record(&mut self, w: &Walker, record: &Record) -> Flow {
        Flow::Go
    }
    /// Instructions `from..to` of the frame's function ran, one after the
    /// other, none of them taking a decision or leaving.
    fn run(&mut self, w: &Walker, frame: &Frame, from: u32, to: u32) -> Flow {
        Flow::Go
    }
    /// An instruction that takes a decision, calls, leaves, throws or traps
    /// starts. The frame's `pc` is its ordinal.
    fn insn(&mut self, w: &Walker, frame: &Frame) -> Flow {
        Flow::Go
    }
    /// The decision of the instruction at `frame.pc`: 0 or 1 for a branch,
    /// the clamped index for a `br_table`, the index or `u32::MAX` for a
    /// switch. A return has none: the bit it leaves in the stream says nothing.
    fn outcome(&mut self, w: &Walker, frame: &Frame, outcome: u32) -> Flow {
        Flow::Go
    }
    /// A frame was pushed. `caller` is the frame it was called from, which is
    /// parked at its call; its `CALLED` flag says that the call entered
    /// something before. After a tail call it is the frame below the one that
    /// left, which did not make the call.
    fn enter(&mut self, w: &Walker, caller: Option<&Frame>, callee: &Frame) -> Flow {
        Flow::Go
    }
    /// A frame left.
    fn leave(&mut self, w: &Walker, frame: &Frame, how: Leave) -> Flow {
        Flow::Go
    }
}

pub struct NoSink;
impl Sink for NoSink {}

macro_rules! halt_on {
    ($flow:expr) => {
        if $flow == $crate::recording_stream::walk::Flow::Stop {
            return Ok($crate::recording_stream::walk::Prog::Halt);
        }
    };
}
pub(super) use halt_on;

/// What a walker needs to start again where another stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub pos: Pos,
    pub step: u64,
    pub last_realm: u64,
    pub realm_named: bool,
    pub ended: Option<u64>,
    pub frames: Vec<Frame>,
    /// Wasm stacks a `wasm_suspend` set aside, by stack number: the frames of
    /// each, bottom first.
    pub suspended: Vec<(u64, Vec<Frame>)>,
    pub skipped: Skipped,
    pub inputs: Inputs,
}

impl Snapshot {
    /// The state before the first word.
    pub fn start() -> Self {
        Self {
            pos: Pos::new(0, 0),
            step: 0,
            last_realm: 0,
            realm_named: false,
            ended: None,
            frames: Vec::new(),
            suspended: Vec::new(),
            skipped: Skipped::default(),
            inputs: Inputs::default(),
        }
    }
}

/// Counts of what the walker passed over without decoding it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub records: u64,
    /// The first record this reader does not decode: its word, its kind, and
    /// for a kind it knows the sub-kind it does not.
    pub first: Option<(u64, u8, Option<u32>)>,
    /// The first `js_uncovered`: its word and its reason. From it on the
    /// stream does not describe all the JavaScript that ran, whatever
    /// `stream_begin` claimed.
    pub uncovered: Option<(u64, u64)>,
}

pub struct Walker<'a> {
    pub src: &'a dyn WordSource,
    pub codes: &'a CodeCache,
    pub cursor: Cursor<'a>,
    pub reg: Arc<Registry>,
    pub frames: Vec<Frame>,
    /// Instructions and bytecodes executed so far.
    pub step: u64,
    pub last_realm: u64,
    /// Whether a `js_realm` has been read: one stands before the first entry.
    pub realm_named: bool,
    /// Wasm frames on the stack. A stand-in for a tail-called host function
    /// is not one: V8 has no frame for it.
    pub wasm_frames: u32,
    /// Wasm stacks a `wasm_suspend` set aside until the `wasm_resume` of
    /// their number puts them back on top.
    pub suspended: BTreeMap<u64, Vec<Frame>>,
    /// Index of `stream_end`, once read.
    pub ended: Option<u64>,
    pub skipped: Skipped,
    /// Outside input records: entities, open crossings, values left out.
    pub inputs: Inputs,
    /// The step count when the walker last took a word from the stream. Steps
    /// after it ran on the code's word alone: straight code after the last
    /// stored decision, which a killed producer may never have executed.
    pub fed_step: u64,
    /// The last work was done with no word left to say that it happened. The
    /// next word can say that it did not: a call among the steps that entered
    /// a function, a trap. So this is no place to go on from when the stream
    /// grows.
    pub guessed: bool,
    /// Stop where the words end instead of guessing on: what an answer over a
    /// stream that still grows may say.
    pub settled_only: bool,
    /// Index of a record the stream ends inside.
    pub cut: Option<u64>,
    pub(super) rec: Box<Record>,
    pub(super) cur_wasm: Option<((u32, u32), Arc<WasmFn>)>,
    pub(super) cur_js: Option<(u32, Arc<JsCode>)>,
}

pub(super) fn desync(w: &Walker, message: impl Into<String>) -> StreamError {
    StreamError::at(Reason::Desync, w.cursor.pos(), message)
}

/// The next decision, if the stream holds it.
pub(super) enum Bit {
    Got(bool),
    /// The stream holds nothing more yet.
    End,
    /// The next item is not a decision.
    Other,
}

impl<'a> Walker<'a> {
    pub fn new(src: &'a dyn WordSource, codes: &'a CodeCache) -> Self {
        Self::with_registry(src, codes, Arc::new(Registry::default()))
    }

    pub fn with_registry(
        src: &'a dyn WordSource,
        codes: &'a CodeCache,
        reg: Arc<Registry>,
    ) -> Self {
        Self {
            src,
            codes,
            cursor: Cursor::new(src),
            reg,
            frames: Vec::new(),
            step: 0,
            last_realm: 0,
            realm_named: false,
            wasm_frames: 0,
            suspended: BTreeMap::new(),
            ended: None,
            skipped: Skipped::default(),
            inputs: Inputs::default(),
            fed_step: 0,
            guessed: false,
            settled_only: false,
            cut: None,
            rec: Box::new(Record::empty()),
            cur_wasm: None,
            cur_js: None,
        }
    }

    /// Starts again where a snapshot was taken. `reg` may hold more
    /// definitions than the snapshot's place has seen: records before its
    /// `applied_to` are not applied twice.
    pub fn resume(
        src: &'a dyn WordSource,
        codes: &'a CodeCache,
        reg: Arc<Registry>,
        snapshot: &Snapshot,
    ) -> Result<Self> {
        let mut walker = Self::with_registry(src, codes, reg);
        walker.cursor.seek(snapshot.pos)?;
        walker.step = snapshot.step;
        walker.last_realm = snapshot.last_realm;
        walker.realm_named = snapshot.realm_named;
        walker.ended = snapshot.ended;
        walker.skipped = snapshot.skipped.clone();
        walker.inputs = snapshot.inputs.clone();
        walker.frames = snapshot.frames.clone();
        walker.suspended = snapshot.suspended.iter().cloned().collect();
        walker.wasm_frames = walker.frames.iter().filter(|f| counts_as_wasm(f)).count() as u32;
        Ok(walker)
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            pos: self.cursor.pos(),
            step: self.step,
            last_realm: self.last_realm,
            realm_named: self.realm_named,
            ended: self.ended,
            frames: self.frames.clone(),
            suspended: self
                .suspended
                .iter()
                .map(|(number, frames)| (*number, frames.clone()))
                .collect(),
            skipped: self.skipped.clone(),
            inputs: self.inputs.clone(),
        }
    }

    /// The frames V8 would show: the stand-in a tail call to a host function
    /// leaves holds the place of a host function and is none of them.
    pub fn depth(&self) -> u32 {
        self.frames
            .iter()
            .filter(|f| f.kind == FrameKind::Js || counts_as_wasm(f))
            .count() as u32
    }

    pub fn pos(&self) -> Pos {
        self.cursor.pos()
    }

    /// The module and function of a Wasm frame, or the function of a
    /// JavaScript one.
    pub fn func_key(&self, f: &Frame) -> FuncKey {
        match f.kind {
            FrameKind::Wasm => FuncKey {
                wasm: true,
                id: self.reg.instance(f.id).map_or(0, |i| i.module),
                func: f.func,
            },
            FrameKind::Js => FuncKey {
                wasm: false,
                id: f.id,
                func: 0,
            },
        }
    }

    pub fn wasm_fn(&self, instance: u32, func: u32) -> Result<Arc<WasmFn>> {
        let module = self
            .reg
            .instance(instance)
            .ok_or_else(|| {
                StreamError::new(
                    Reason::Undefined,
                    format!("instance {instance} was never defined"),
                )
            })?
            .module;
        self.codes.wasm(self.src, &self.reg, module, func)
    }

    pub fn js_fn(&self, function: u32) -> Result<Arc<JsCode>> {
        self.codes.js(self.src, &self.reg, function)
    }

    pub(super) fn wasm_code(&mut self, f: &Frame) -> Result<Arc<WasmFn>> {
        if let Some((key, code)) = &self.cur_wasm
            && *key == (f.id, f.func)
        {
            return Ok(code.clone());
        }
        let code = self
            .wasm_fn(f.id, f.func)
            .map_err(|e| e.with_pos(self.cursor.pos()))?;
        self.cur_wasm = Some(((f.id, f.func), code.clone()));
        Ok(code)
    }

    pub(super) fn js_code(&mut self, f: &Frame) -> Result<Arc<JsCode>> {
        if let Some((id, code)) = &self.cur_js
            && *id == f.id
        {
            return Ok(code.clone());
        }
        let code = self
            .js_fn(f.id)
            .map_err(|e| e.with_pos(self.cursor.pos()))?;
        self.cur_js = Some((f.id, code.clone()));
        Ok(code)
    }

    pub(super) fn set_top(&mut self, mut f: Frame) {
        let top = self.frames.last_mut().expect("a frame is on the stack");
        if top.pc != f.pc {
            f.flags &= !CALLED;
        }
        *top = f;
    }

    pub(super) fn bit(&mut self) -> Result<Bit> {
        Ok(match self.cursor.take_bit()? {
            Some(b) => Bit::Got(b),
            None if self.cursor.peek()? == Item::End => Bit::End,
            None => Bit::Other,
        })
    }

    /// Walks until the stream has nothing more, a sink stops it, or the words
    /// and the code disagree.
    pub fn run<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        loop {
            halt_on!(s.boundary(self));
            let before = self.cursor.pos();
            let result = match self.skip_annotations(s) {
                Ok(Prog::Go) => self.advance_and_judge(s),
                other => other,
            };
            if self.cursor.pos() != before {
                self.fed_step = self.step;
            }
            match result {
                Ok(Prog::Go) => {}
                Ok(Prog::End) => {
                    // A record whose layout wants words the stream does not
                    // hold is cut, as a record that names more words than
                    // the stream has is.
                    if self.cut.is_none() {
                        self.cut = self.inputs.unfinished();
                    }
                    return Ok(Prog::End);
                }
                Ok(other) => return Ok(other),
                Err(e) if e.reason == Reason::CutRecord => {
                    self.cut = e.pos.map(|p| p.word);
                    return Ok(Prog::End);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// As `advance`, and says whether the walk now rests on a guess. An
    /// annotation settles nothing: a definition stands between a call and the
    /// entry of the function it defines. A decision, an entry or an exception
    /// that fits does.
    fn advance_and_judge<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let at_end = self.cursor.peek()? == Item::End;
        if at_end && !self.guessed {
            // The last place the words settle: the sink may keep it.
            halt_on!(s.boundary(self));
        }
        if at_end && self.settled_only {
            return Ok(Prog::End);
        }
        let before = self.cursor.pos();
        let result = self.advance(s);
        if self.cursor.pos() != before {
            self.guessed = self.guessed && result.is_err();
        } else if at_end {
            // Even a walk that says it is at the end may have moved a frame
            // past the call it stood at.
            self.guessed = true;
        }
        result
    }

    /// One unit of work where no annotation stands.
    fn advance<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let item = self.cursor.peek()?;
        if let Some(end) = self.ended
            && item != Item::End
        {
            return Err(StreamError::at(
                Reason::BadWord,
                self.cursor.pos(),
                format!("words follow the stream_end at {end}"),
            ));
        }
        if let Some(top) = self.frames.last().copied()
            && top.flags & TAIL != 0
            && !self.stand_in_owns(item)?
        {
            // The tail-called host function returned: whatever comes next is
            // the frame below's.
            self.pop(s, Leave::Return)?;
            return Ok(Prog::Go);
        }
        if let Item::Record(h, _) = item {
            match h.kind {
                kind::WASM_UNWIND | kind::WASM_LAND | kind::JS_UNWIND | kind::JS_CATCH => {
                    return self.exception(s);
                }
                kind::WASM_SUSPEND | kind::WASM_RESUME => return self.switch_stack(s, h.kind),
                _ => {}
            }
        }
        if let Some(c) = self.peek_callout(item)? {
            return self.call_out(s, c);
        }
        match self.frames.last() {
            None => match item {
                Item::End => Ok(Prog::End),
                Item::Bits => Err(desync(self, "decisions with no frame to take them")),
                _ => Err(desync(
                    self,
                    "a record that needs a frame stands with no frame",
                )),
            },
            Some(f) if f.kind == FrameKind::Wasm => self.wasm_step(s),
            Some(_) => self.js_step(s),
        }
    }

    /// Takes the records that stand anywhere between instructions: events,
    /// tasks, definitions. A reader that gets to the end inside one stops
    /// there and says so.
    fn skip_annotations<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        loop {
            let item = self.cursor.peek()?;
            if let Some(end) = self.ended
                && item != Item::End
            {
                return Err(StreamError::at(
                    Reason::BadWord,
                    self.cursor.pos(),
                    format!("words follow the stream_end at {end}"),
                ));
            }
            if self.reg.blob_open() {
                match item {
                    Item::Record(h, _) if h.kind == kind::BLOB_DATA || h.kind == kind::BLOB_END => {
                    }
                    Item::End => return Ok(Prog::End),
                    _ => {
                        return Err(StreamError::at(
                            Reason::BadBlob,
                            self.cursor.pos(),
                            "something other than blob data stands inside a blob",
                        ));
                    }
                }
            }
            if self.reg.begin.is_none() && self.ended.is_none() {
                match item {
                    Item::Record(h, _) if h.kind == kind::STREAM_BEGIN => {}
                    Item::End => return Ok(Prog::End),
                    _ => {
                        return Err(StreamError::at(
                            Reason::BadStart,
                            self.cursor.pos(),
                            "the stream does not begin with stream_begin",
                        ));
                    }
                }
            }
            let Item::Record(h, _) = item else {
                // A decision or an entry: it ends any outside input record
                // that a `host_more` could still continue. The end of the
                // words does not: more may still be written.
                if item != Item::End {
                    if self.reg.begin.is_some_and(|b| b.light()) {
                        return Err(self.step_in_light_stream("a decision or an entry"));
                    }
                    self.inputs.interrupt(self.cursor.pos().word)?;
                }
                return Ok(Prog::Go);
            };
            if self
                .reg
                .begin
                .is_some_and(|b| b.light() && !in_light_stream(h.kind, b.names_wasm()))
            {
                return Err(self.step_in_light_stream(kind_name(h.kind)));
            }
            if !is_annotation(h.kind) {
                self.inputs.interrupt(self.cursor.pos().word)?;
                return Ok(Prog::Go);
            }
            self.cursor.take_record(&mut self.rec)?;
            self.note()?;
            halt_on!(s.record(self, &self.rec));
            // A stream may hold nothing but annotations for a long stretch
            // (events, outside inputs): the sink must be able to stop or
            // checkpoint inside it, and the state here is consistent.
            halt_on!(s.boundary(self));
        }
    }

    /// A light stream holds no step. One that does is not what it says it is,
    /// and a reader that went on would show an execution with holes.
    fn step_in_light_stream(&self, what: &str) -> StreamError {
        StreamError::at(
            Reason::BadWord,
            self.cursor.pos(),
            format!("{what} stands in a light stream, which says that it holds no step"),
        )
    }

    /// What one annotation record means to the walker itself.
    fn note(&mut self) -> Result<()> {
        let (k, index, payload, count) = {
            let r = &self.rec;
            (r.header.kind, r.index, r.header.payload, r.count)
        };
        let fixed = |n: usize| -> Result<()> {
            if count == n {
                Ok(())
            } else {
                Err(StreamError::at_word(
                    Reason::BadWord,
                    index,
                    format!(
                        "{} names {}, not {n}",
                        super::words::kind_name(k),
                        plural(count, "word", "words")
                    ),
                ))
            }
        };
        if index >= self.reg.applied_to {
            Arc::make_mut(&mut self.reg).apply(&self.rec)?;
        }
        // Reserved fields are 0 and refused when they are not.
        let payload_zero = |what: &str| -> Result<()> {
            if payload == 0 {
                Ok(())
            } else {
                Err(StreamError::at_word(
                    Reason::BadWord,
                    index,
                    format!("{what} names a payload and has none"),
                ))
            }
        };
        match k {
            kind::TIME => {
                fixed(1)?;
                payload_zero("time")?;
            }
            kind::TASK_BEGIN | kind::TASK_END => {
                fixed(if k == kind::TASK_BEGIN { 1 } else { 0 })?;
                if !(1..=10).contains(&payload) {
                    // A task kind later than this reader: stepped over and
                    // shown by its number.
                    self.skipped.records += 1;
                    self.skipped
                        .first
                        .get_or_insert((index, k, Some(payload as u32)));
                }
            }
            kind::EVENT => {
                fixed(super::words::EVENT_WORDS)?;
                if payload != 0 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "an event record has a payload",
                    ));
                }
            }
            kind::CHECKPOINT => {
                fixed(2)?;
                payload_zero("a checkpoint")?;
                if self.rec.words[0] != index {
                    return Err(StreamError::at_word(
                        Reason::BadSelfIndex,
                        index,
                        format!("a checkpoint at {index} names index {}", self.rec.words[0]),
                    ));
                }
            }
            kind::HOST_PLACE if !self.reg.begin.is_some_and(|b| b.light()) => {
                self.skipped.records += 1;
                self.skipped.first.get_or_insert((index, k, None));
            }
            kind::HOST_ENTITY..=kind::HOST_PLACE => {
                self.inputs.apply(&self.rec, &self.reg, &mut self.skipped)?;
            }
            kind::STREAM_END => {
                fixed(1)?;
                self.inputs.interrupt(index)?;
                self.inputs.close_group(index)?;
                if self.rec.words[0] != index {
                    return Err(StreamError::at_word(
                        Reason::BadSelfIndex,
                        index,
                        format!("a stream_end at {index} names index {}", self.rec.words[0]),
                    ));
                }
                if payload != 1 && payload != 2 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "a stream_end names no reason",
                    ));
                }
                self.ended = Some(index);
            }
            kind::JS_REALM => {
                fixed(0)?;
                self.last_realm = payload;
                self.realm_named = true;
            }
            kind::JS_UNCOVERED => {
                fixed(0)?;
                // A reason this reader does not know still says the same.
                self.skipped.uncovered.get_or_insert((index, payload));
            }
            kind::WASM_GROW => fixed(2)?,
            kind::STREAM_BEGIN
            | kind::BLOB_BEGIN
            | kind::BLOB_DATA
            | kind::BLOB_END
            | kind::WASM_MODULE
            | kind::WASM_INSTANCE
            | kind::JS_FUNCTION => {}
            kind::JS_SCRIPT => {
                // A flag later than this reader knows: the record is read and
                // the stream is shown as not fully understood.
                let flags = self.rec.words.get(3).copied().unwrap_or(0);
                let unknown = flags & !super::registry::script_flag::KNOWN;
                if unknown != 0 {
                    self.skipped.records += 1;
                    self.skipped
                        .first
                        .get_or_insert((index, k, Some(unknown.trailing_zeros())));
                }
            }
            _ => {
                // A kind this reader does not decode: its words are stepped over
                // and the stream is reported as not fully understood.
                self.skipped.records += 1;
                self.skipped.first.get_or_insert((index, k, None));
            }
        }
        Ok(())
    }
}

/// The kinds a light stream may hold: what every stream has beside its steps,
/// the texts of scripts, the outside inputs and, from version 3, the Wasm
/// modules those name. A kind this reader does not know is stepped over and
/// reported, as in any stream.
pub fn in_light_stream(k: u8, names_wasm: bool) -> bool {
    !matches!(k, kind::TASK_BEGIN | kind::TASK_END)
        && !(kind::JS_FUNCTION..=kind::JS_UNCOVERED).contains(&k)
        && (names_wasm && k == kind::WASM_MODULE
            || !(kind::WASM_MODULE..=kind::WASM_RESUME).contains(&k))
}

/// Records that stand between instructions and say nothing about control.
pub fn is_annotation(k: u8) -> bool {
    !matches!(
        k,
        kind::JS_ENTRY_WIDE
            | kind::JS_SWITCH
            | kind::JS_UNWIND
            | kind::JS_CATCH
            | kind::WASM_ENTER
            | kind::WASM_CALLEE
            | kind::WASM_CALLEE_HOST
            | kind::WASM_TRAP
            | kind::WASM_LAND
            | kind::WASM_UNWIND
            | kind::WASM_STOP
            | kind::WASM_SUSPEND
            | kind::WASM_RESUME
    )
}
