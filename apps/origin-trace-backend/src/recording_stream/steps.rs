//! The steps a stream executed, a page at a time from any place, forward or
//! backward.
use super::{
    error::Result,
    index::Checkpoint,
    query::{FnDesc, describe, frame_site, limit_of, outcome_or_none},
    reader::{Place, StreamReader},
    walk::{Flow, Frame, FrameKind, Leave, Prog, Sink, Walker},
    words::Pos,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Calls and the ways a frame left.
    Call,
    /// Those, and every decision.
    Branch,
    /// Every instruction, with its decision.
    Instruction,
}

impl Detail {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "call" => Some(Detail::Call),
            "branch" => Some(Detail::Branch),
            "instruction" => Some(Detail::Instruction),
            _ => None,
        }
    }
}

/// One thing a page reports.
#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub step: u64,
    /// Where the walker stood in the stream.
    pub word: u64,
    pub bits: u32,
    /// `instruction`, `branch`, `call`, `return`, `unwind` or `tail_call`.
    pub kind: &'static str,
    /// Frames on the stack when it happened, the new frame included for a
    /// call.
    pub depth: u32,
    pub function: FnDesc,
    /// Wasm: the instance. Absent for JavaScript.
    pub instance: Option<u32>,
    /// Module offset or bytecode offset of the instruction.
    pub offset: Option<u32>,
    /// JavaScript: the source position of the bytecode.
    pub source_position: Option<u32>,
    /// A branch's decision: 0 or 1, a `br_table` index, a switch index.
    #[serde(serialize_with = "outcome_or_none")]
    pub outcome: Option<u32>,
    /// A call: the function it called.
    pub callee: Option<FnDesc>,
}

/// Where the next page of a forward walk starts: a step, and how many of the
/// items that share it were already returned (a return and the next call
/// both stand at one step).
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Cursor {
    pub step: u64,
    pub skip: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    /// Where the next page starts, when there is one.
    pub next: Option<Cursor>,
    /// Where the page before this one ends, when it does not start at the
    /// start of the stream. Pass it as the `before` cursor.
    pub previous: Option<Cursor>,
    /// The walk stopped at the last word the stream holds now.
    pub at_end: bool,
    /// The page was cut short by its time budget and holds fewer items than
    /// were asked for; `next` continues it.
    pub budget_exhausted: bool,
}

struct PageSink {
    detail: Detail,
    place: Place,
    /// A backward page reports only what stands before this step, and at
    /// the step itself only the first `cap` items.
    upper: Option<(u64, usize)>,
    /// The index each ring item had among the items of its step.
    ring_index: VecDeque<usize>,
    /// Items wanted; one more is read to know where the next page starts.
    limit: usize,
    ring: bool,
    items: VecDeque<Item>,
    /// A word place has been reached.
    started: bool,
    /// Items at the first step that an earlier page returned already.
    skip: usize,
    /// The last step seen and how many items stood at it.
    last: (u64, usize),
    next: Option<Cursor>,
    deadline: Option<Instant>,
    budget_hit: bool,
    done: bool,
}

impl PageSink {
    fn new(detail: Detail, place: Place, limit: usize) -> Self {
        Self {
            detail,
            place,
            upper: None,
            ring_index: VecDeque::new(),
            limit,
            ring: false,
            items: VecDeque::new(),
            started: false,
            skip: 0,
            last: (u64::MAX, 0),
            next: None,
            deadline: None,
            budget_hit: false,
            done: false,
        }
    }

    /// How many of the items at `step` were passed.
    fn seen(&self, step: u64) -> usize {
        if self.last.0 == step { self.last.1 } else { 0 }
    }

    /// Whether an item at `step` is wanted. Asked once for each item.
    fn wants(&mut self, w: &Walker, step: u64) -> bool {
        if self.done {
            return false;
        }
        if let Some((at, cap)) = self.upper {
            if step > at {
                self.done = true;
                return false;
            }
            if step == at && self.seen(step) >= cap {
                return false;
            }
        }
        match self.place {
            Place::Step(from) => step >= from,
            Place::Word(word) => {
                if !self.started {
                    if w.pos() < Pos::new(word, 0) {
                        // An item that shares its step with the first one
                        // wanted stands before it.
                        self.last = (step, self.seen(step) + 1);
                        return false;
                    }
                    self.started = true;
                }
                true
            }
        }
    }

    /// The place the walk stands at, after the items it passed.
    fn here(&self, w: &Walker) -> Cursor {
        Cursor {
            step: w.step,
            skip: self.seen(w.step),
        }
    }

    fn push(&mut self, item: Item) -> Flow {
        let already = self.seen(item.step);
        if self.ring {
            // A backward page keeps the last `limit` items it passes.
            self.last = (item.step, already + 1);
            if self.items.len() == self.limit {
                self.items.pop_front();
                self.ring_index.pop_front();
            }
            self.items.push_back(item);
            self.ring_index.push_back(already);
            return Flow::Go;
        }
        if self.skip > 0 && matches!(self.place, Place::Step(from) if from == item.step) {
            self.skip -= 1;
            self.last = (item.step, already + 1);
            return Flow::Go;
        }
        if self.items.len() == self.limit {
            self.next = Some(Cursor {
                step: item.step,
                skip: already,
            });
            self.done = true;
            return Flow::Stop;
        }
        self.last = (item.step, already + 1);
        self.items.push_back(item);
        Flow::Go
    }

    fn item(&self, w: &Walker, f: &Frame, step: u64, kind: &'static str) -> Item {
        let pos = w.pos();
        let (offset, source_position) = frame_site(w, f);
        let key = w.func_key(f);
        Item {
            step,
            word: pos.word,
            bits: pos.bits,
            kind,
            depth: w.depth(),
            function: describe(&w.reg, key),
            instance: (f.kind == FrameKind::Wasm).then_some(f.id),
            offset,
            source_position,
            outcome: None,
            callee: None,
        }
    }
}

impl Sink for PageSink {
    fn boundary(&mut self, w: &Walker) -> Flow {
        if self.done {
            return Flow::Stop;
        }
        if self.deadline.is_some_and(|d| Instant::now() >= d) && !self.ring {
            // The walk has gone on long enough without filling a page: say
            // where it is, and let the caller ask again from there.
            self.next = Some(self.here(w));
            self.budget_hit = true;
            self.done = true;
            return Flow::Stop;
        }
        Flow::Go
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        if self.detail != Detail::Instruction {
            return Flow::Go;
        }
        for ordinal in from..to {
            let step = w.step + (ordinal - from) as u64;
            if !self.wants(w, step) {
                if self.done {
                    return Flow::Stop;
                }
                continue;
            }
            let at = Frame { pc: ordinal, ..*f };
            let item = self.item(w, &at, step, "instruction");
            if self.push(item) == Flow::Stop {
                return Flow::Stop;
            }
        }
        Flow::Go
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        if self.detail != Detail::Instruction || !self.wants(w, w.step) {
            return if self.done { Flow::Stop } else { Flow::Go };
        }
        let item = self.item(w, f, w.step, "instruction");
        self.push(item)
    }
    fn outcome(&mut self, w: &Walker, f: &Frame, outcome: u32) -> Flow {
        match self.detail {
            Detail::Instruction => {
                // The decision belongs to the instruction just reported.
                if let Some(last) = self.items.back_mut()
                    && last.step == w.step
                {
                    last.outcome = Some(outcome);
                }
                Flow::Go
            }
            Detail::Branch => {
                if !self.wants(w, w.step) {
                    return if self.done { Flow::Stop } else { Flow::Go };
                }
                let mut item = self.item(w, f, w.step, "branch");
                item.outcome = Some(outcome);
                self.push(item)
            }
            Detail::Call => Flow::Go,
        }
    }
    fn enter(&mut self, w: &Walker, caller: Option<&Frame>, callee: &Frame) -> Flow {
        if self.detail == Detail::Instruction || !self.wants(w, w.step) {
            return if self.done { Flow::Stop } else { Flow::Go };
        }
        let mut item = self.item(w, caller.unwrap_or(callee), w.step, "call");
        item.callee = Some(describe(&w.reg, w.func_key(callee)));
        if caller.is_none() {
            item.function = describe(&w.reg, w.func_key(callee));
            item.offset = None;
            item.instance = (callee.kind == FrameKind::Wasm).then_some(callee.id);
            item.callee = None;
        }
        self.push(item)
    }
    fn leave(&mut self, w: &Walker, f: &Frame, how: Leave) -> Flow {
        if self.detail == Detail::Instruction || !self.wants(w, w.step) {
            return if self.done { Flow::Stop } else { Flow::Go };
        }
        let kind = match how {
            Leave::Return => "return",
            Leave::Unwind => "unwind",
            Leave::Replaced => "tail_call",
        };
        let item = self.item(w, f, w.step, kind);
        self.push(item)
    }
}

impl StreamReader {
    /// Steps from a place, forward. `place` picks the checkpoint to start
    /// from, so a place deep in a stream of gigabytes opens after reading
    /// at most one stretch. `skip` is the cursor's count of items at the
    /// first step that an earlier page returned.
    pub fn steps(
        &self,
        place: Place,
        skip: usize,
        detail: Detail,
        limit: usize,
        budget: Duration,
    ) -> Result<Page> {
        let limit = limit_of(limit);
        let start = self.page_start(place)?;
        let mut walker = self.walker_at(&start)?;
        let mut sink = PageSink::new(detail, place, limit);
        sink.skip = skip;
        sink.deadline = Some(Instant::now() + budget);
        let outcome = walker.run(&mut sink)?;
        let at_end = matches!(outcome, Prog::End);
        Ok(Page {
            items: sink.items.into_iter().collect(),
            at_end: at_end && sink.next.is_none(),
            budget_exhausted: sink.budget_hit,
            next: sink.next,
            previous: self.before_page(place, skip, detail)?,
        })
    }

    /// The checkpoint a forward page starts to walk from. One that stands at
    /// the word asked for can stand after a return at that word, so a page from
    /// a word starts before it.
    fn page_start(&self, place: Place) -> Result<Checkpoint> {
        self.start_for(match place {
            Place::Word(word) => Place::Word(word.saturating_sub(1)),
            step => step,
        })
    }

    /// Where the page before a forward page that began at `place` ends, or
    /// `None` when that page began at the start of the stream.
    fn before_page(&self, place: Place, skip: usize, detail: Detail) -> Result<Option<Cursor>> {
        let cursor = match place {
            Place::Step(step) => Cursor { step, skip },
            // The step and the count of the first item at or after the word.
            // Items of the checkpoint's own step may stand before the
            // checkpoint, so they are counted from the one before it.
            Place::Word(_) => {
                let start = self.start_for(Place::Step(self.page_start(place)?.step()))?;
                let mut walker = self.walker_at(&start)?;
                let mut sink = PageSink::new(detail, place, 0);
                walker.run(&mut sink)?;
                sink.next.unwrap_or_else(|| sink.here(&walker))
            }
        };
        Ok((cursor != Cursor { step: 0, skip: 0 }).then_some(cursor))
    }

    /// The number of the first step at or after a word: every step below it
    /// stands before that word. `None` while the index does not reach the word,
    /// which would then be looked for through the rest of the stream.
    pub fn step_at_word(&self, word: u64) -> Result<Option<u64>> {
        let progress = self.progress()?;
        if !progress.complete && progress.indexed_words <= word {
            return Ok(None);
        }
        let first = self.before_page(Place::Word(word), 0, Detail::Instruction)?;
        Ok(Some(first.map_or(0, |cursor| cursor.step)))
    }

    /// The last `limit` items that stand before `before`, oldest first. A
    /// cursor names a step and how many of that step's items come first, so
    /// a step with many items (a long unwinding) is read in parts.
    pub fn steps_before(
        &self,
        before: Cursor,
        detail: Detail,
        limit: usize,
        budget: Duration,
    ) -> Result<Page> {
        let limit = limit_of(limit);
        let began = Instant::now();
        // One more than a page, to know whether anything stands before it.
        let want = limit + 1;
        let mut items: VecDeque<(Item, usize)> = VecDeque::new();
        let mut cap = (before.step, before.skip);
        let mut upper = before.step + (before.skip > 0) as u64;
        let (mut exhausted, mut complete) = (false, false);
        while upper > 0 || cap.1 > 0 {
            if began.elapsed() > budget {
                exhausted = true;
                break;
            }
            let start = self.start_for(Place::Step(upper.saturating_sub(1)))?;
            let mut walker = self.walker_at(&start)?;
            let mut sink = PageSink::new(detail, Place::Step(start.step()), want);
            sink.upper = Some(cap);
            sink.ring = true;
            walker.run(&mut sink)?;
            let first = start.word() == 0;
            let mut found: VecDeque<(Item, usize)> =
                sink.items.into_iter().zip(sink.ring_index).collect();
            if !first {
                // Items at the checkpoint's own step may stand before the
                // checkpoint too: the next scan finds all of them.
                while found.front().is_some_and(|(i, _)| i.step <= start.step()) {
                    found.pop_front();
                }
            }
            found.extend(items.drain(..));
            items = found;
            while items.len() > want {
                items.pop_front();
            }
            if first {
                complete = true;
                break;
            }
            if items.len() > limit {
                break;
            }
            upper = start.step() + 1;
            cap = (start.step(), usize::MAX);
        }
        let _ = complete;
        let more = items.len() > limit;
        while items.len() > limit {
            items.pop_front();
        }
        let previous = if more || exhausted {
            Some(items.front().map_or(before, |(item, index)| Cursor {
                step: item.step,
                skip: *index,
            }))
        } else {
            None
        };
        Ok(Page {
            items: items.into_iter().map(|(item, _)| item).collect(),
            next: Some(before),
            previous,
            at_end: false,
            budget_exhausted: exhausted,
        })
    }
}
