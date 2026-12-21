//! The index builder: one walk over the stream that counts, checkpoints and
//! stores, and that goes on from its last checkpoint when it is called again.
//!
//! A stream still being written is built up to the words it holds. The next
//! call starts from the last checkpoint, so the work is never done twice and
//! a builder that is stopped, or killed, loses at most one stretch.
use super::{
    code_cache::CodeCache,
    cursor::Record,
    error::{Reason, Result, StreamError},
    index::{Batch, CHECKPOINT_STEPS, CHECKPOINT_WORDS, Checkpoint, Index},
    inputs::InputSummary,
    registry::Registry,
    source::WordSource,
    stats::{Bloom, EventRow, Stats},
    walk::{CALLED, Flow, Frame, FrameKind, FuncKey, Leave, Prog, Sink, Snapshot, Walker},
    words::{Pos, kind},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Counters held before a checkpoint is forced: a program with a very large
/// code base must not grow the table without bound between two checkpoints.
const MAX_COUNTERS: usize = 400_000;
/// Event rows held before a checkpoint is forced.
const MAX_EVENTS: usize = 100_000;

/// What a build call found.
#[derive(Clone, Debug)]
pub struct BuildReport {
    /// Words the index covers: the position of its last checkpoint.
    pub indexed: Pos,
    pub step: u64,
    /// The walk reached the end of the words the stream holds.
    pub reached_end: bool,
    /// The decoder stopped for a reason the stream will not change.
    pub error: Option<StreamError>,
    /// Frames still on the stack at the end of the words.
    pub frames_left: usize,
    pub ended: Option<u64>,
    /// Index of a record the stream ends inside.
    pub cut: Option<u64>,
    pub skipped_records: u64,
    pub first_skipped: Option<(u64, u8, Option<u32>)>,
    /// The first `js_uncovered`: its word and reason.
    pub uncovered: Option<(u64, u64)>,
    /// The first `js_script` that has no source text: its word, the script
    /// and its flags.
    pub no_text: Option<(u64, u32, u64)>,
    /// Outside input records: counts, and the first value left out.
    pub inputs: InputSummary,
    /// Words the walk consumed, with the stream's length when it stopped.
    pub words_read: u64,
    /// How many words the stream held when the walk ended: a verdict from an
    /// index that has not seen as many is not about this stream yet.
    pub len_at_end: u64,
    /// The walk stood at the end of the stream with no word and no decision
    /// left over.
    pub drained: bool,
}

struct BuildSink<'i> {
    index: &'i mut Index,
    stats: Stats,
    bloom: Bloom,
    events: Vec<EventRow>,
    new_functions: Vec<u32>,
    /// Where the stretch being counted started.
    segment: u64,
    deadline: Option<Instant>,
    interval: u64,
    failed: Option<StreamError>,
    /// More words may come, so a place after guessed steps is none to go on
    /// from.
    growing: bool,
    committed: Pos,
    committed_step: u64,
    /// The tail call whose target is about to be entered: it made the call,
    /// and its frame is gone.
    tail: Option<(FuncKey, u32)>,
    /// The last frame key, so a run of one function hashes once.
    last: Option<(u32, u32, bool, FuncKey)>,
}

impl BuildSink<'_> {
    fn key(&mut self, w: &Walker, f: &Frame) -> FuncKey {
        let wasm = f.kind == FrameKind::Wasm;
        if let Some((id, func, was_wasm, key)) = self.last
            && id == f.id
            && func == f.func
            && was_wasm == wasm
        {
            return key;
        }
        let key = w.func_key(f);
        self.last = Some((f.id, f.func, wasm, key));
        key
    }

    /// Turns the counters of this stretch into what the index stores, and
    /// writes them with a checkpoint.
    fn flush(&mut self, w: &Walker) -> Result<()> {
        let snapshot = w.snapshot();
        let mut stats = Stats {
            funcs: std::mem::take(&mut self.stats.funcs),
            edges: std::mem::take(&mut self.stats.edges),
            ..Stats::default()
        };
        for ((key, ordinal, outcome), count) in self.stats.sites.drain() {
            let offset = site_offset(w, key, ordinal)?;
            *stats.sites.entry((key, offset, outcome)).or_default() += count;
        }
        for ((key, ordinal, callee), count) in self.stats.calls.drain() {
            let offset = site_offset(w, key, ordinal)?;
            *stats.calls.entry((key, offset, callee)).or_default() += count;
        }
        let batch = Batch {
            checkpoint: Checkpoint {
                snapshot: snapshot.clone(),
            },
            stats,
            segment: self.segment,
            bloom: std::mem::take(&mut self.bloom),
            events: std::mem::take(&mut self.events),
            new_functions: std::mem::take(&mut self.new_functions),
        };
        self.index.commit(&batch, &w.reg)?;
        self.segment = snapshot.pos.word;
        self.committed = snapshot.pos;
        self.committed_step = snapshot.step;
        self.last = None;
        Ok(())
    }
}

/// The offset a site is stored under.
fn site_offset(w: &Walker, key: FuncKey, ordinal: u32) -> Result<u32> {
    if key.wasm {
        let code = w.codes.wasm(w.src, &w.reg, key.id, key.func)?;
        code.offsets
            .get(ordinal as usize)
            .copied()
            .ok_or_else(|| StreamError::new(Reason::Inconsistent, "a counted site has no offset"))
    } else {
        let code = w.js_fn(key.id)?;
        code.insns
            .get(ordinal as usize)
            .map(|i| i.offset)
            .ok_or_else(|| StreamError::new(Reason::Inconsistent, "a counted site has no offset"))
    }
}

impl Sink for BuildSink<'_> {
    fn boundary(&mut self, w: &Walker) -> Flow {
        if w.reg.blob_open() {
            return Flow::Go;
        }
        let now = w.pos();
        let late = self.deadline.is_some_and(|d| Instant::now() >= d);
        // Straight code after the last word is walked without knowing whether
        // it ran. The place before it is the last one the stream confirms, and
        // the walk is at its end a few steps later.
        if self.growing && w.guessed {
            return if late { Flow::Stop } else { Flow::Go };
        }
        // The index holds one checkpoint per word: a second one in the same
        // word would take the place of the first.
        if now.word <= self.committed.word {
            return Flow::Go;
        }
        let end = self.growing && w.cursor.at_known_end();
        let due = end
            || now.word.saturating_sub(self.committed.word) >= self.interval
            || w.step.saturating_sub(self.committed_step) >= CHECKPOINT_STEPS
            || self.stats.len() > MAX_COUNTERS
            || self.events.len() > MAX_EVENTS;
        if (due || late)
            && let Err(error) = self.flush(w)
        {
            self.failed = Some(error);
            return Flow::Stop;
        }
        if late {
            return Flow::Stop;
        }
        Flow::Go
    }

    fn record(&mut self, w: &Walker, record: &Record) -> Flow {
        match record.header.kind {
            kind::EVENT => {
                if let Some(row) = EventRow::parse(record.words(), record.index, w.step) {
                    self.events.push(row);
                }
            }
            kind::JS_FUNCTION => self.new_functions.push(record.header.payload as u32),
            _ => {}
        }
        Flow::Go
    }

    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        let key = self.key(w, f);
        self.stats.funcs.entry(key).or_default().steps += (to - from) as u64;
        self.bloom.add(key);
        Flow::Go
    }

    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        let key = self.key(w, f);
        self.stats.funcs.entry(key).or_default().steps += 1;
        self.bloom.add(key);
        Flow::Go
    }

    fn outcome(&mut self, w: &Walker, f: &Frame, outcome: u32) -> Flow {
        let key = self.key(w, f);
        *self.stats.sites.entry((key, f.pc, outcome)).or_default() += 1;
        Flow::Go
    }

    fn enter(&mut self, w: &Walker, caller: Option<&Frame>, callee: &Frame) -> Flow {
        let callee_key = w.func_key(callee);
        let caller_key = caller.map(|c| w.func_key(c));
        *self
            .stats
            .edges
            .entry((caller_key, callee_key))
            .or_default() += 1;
        // The instruction that made the call, and only its first entry: what
        // the callee's own calls enter later is not what it chose.
        let site = self.tail.take().or_else(|| {
            let frame = caller.filter(|f| f.flags & CALLED == 0)?;
            Some((caller_key?, frame.pc))
        });
        if let Some((key, at)) = site {
            *self.stats.calls.entry((key, at, callee_key)).or_default() += 1;
            // A checkpoint can stand between a call and the entry it makes:
            // the caller then belongs to both stretches.
            self.bloom.add(key);
        }
        self.stats.funcs.entry(callee_key).or_default().entered += 1;
        self.bloom.add(callee_key);
        Flow::Go
    }

    fn leave(&mut self, w: &Walker, f: &Frame, how: Leave) -> Flow {
        self.tail = (how == Leave::Replaced).then(|| (w.func_key(f), f.pc));
        Flow::Go
    }
}

/// Builds the index of one stream for up to `budget`, or until the stream's
/// words are used up.
pub fn build(
    src: &dyn WordSource,
    codes: &CodeCache,
    index: &mut Index,
    budget: Option<Duration>,
) -> Result<BuildReport> {
    build_every(src, codes, index, budget, CHECKPOINT_WORDS)
}

/// As [`build`], with a checkpoint at least every `interval` words.
pub fn build_every(
    src: &dyn WordSource,
    codes: &CodeCache,
    index: &mut Index,
    budget: Option<Duration>,
    interval: u64,
) -> Result<BuildReport> {
    if let Some(error) = persisted_error(index)? {
        // The words that failed do not change: say so again without a walk.
        return report_from_index(index, Some(error));
    }
    let registry = Arc::new(index.load_registry()?);
    let (snapshot, fresh) = match index.last_checkpoint()? {
        Some(c) => (c.snapshot, false),
        None => (Snapshot::start(), true),
    };
    // Asked before the first word is read: a stream that has ended by now has
    // all its words, and one that ends during the walk is built on later.
    let growing = src.growing();
    let mut walker = Walker::resume(src, codes, registry, &snapshot)?;
    let mut sink = BuildSink {
        index,
        stats: Stats::default(),
        bloom: Bloom::new(),
        events: Vec::new(),
        new_functions: Vec::new(),
        segment: snapshot.pos.word,
        deadline: budget.map(|b| Instant::now() + b),
        interval: interval.max(1),
        failed: None,
        growing,
        committed: snapshot.pos,
        committed_step: snapshot.step,
        tail: None,
        last: None,
    };
    if fresh {
        // A jump to the start of the stream is a jump to a checkpoint too.
        sink.flush(&walker)?;
    }
    let result = walker.run(&mut sink);
    if let Some(error) = sink.failed.take() {
        return Err(error);
    }
    let mut report = BuildReport {
        indexed: sink.committed,
        step: sink.committed_step,
        reached_end: false,
        error: None,
        frames_left: walker.frames.len(),
        ended: walker.ended,
        cut: walker.cut,
        skipped_records: walker.skipped.records,
        first_skipped: walker.skipped.first,
        uncovered: walker.skipped.uncovered,
        no_text: walker
            .reg
            .first_script_without_text()
            .map(|s| (s.word, s.id, s.flags)),
        inputs: walker.inputs.summary(),
        words_read: walker.pos().word,
        len_at_end: 0,
        drained: false,
    };
    match result {
        Ok(Prog::End) => {
            report.reached_end = true;
            // The words up to here are indexed: the walk goes on from this
            // place when the stream grows. Inside a blob there is nothing to
            // resume from, so the last checkpoint stands. It stands too, and
            // before them, when the last steps are a guess that words to come
            // can take back.
            if !walker.reg.blob_open() && !(growing && walker.guessed) {
                sink.flush(&walker)?;
                report.indexed = sink.committed;
                report.step = sink.committed_step;
            }
        }
        Ok(_) => {}
        Err(error) if matches!(error.reason, Reason::Io | Reason::Index | Reason::Container) => {
            return Err(error);
        }
        // Words came while the walk was past the end of those it knew, and they
        // disagree with what it guessed: the next call reads them first.
        Err(_) if growing && walker.guessed => {}
        Err(error) => {
            // The walker stopped in the middle of a unit of work, so it is no
            // place to resume from: the counts stand up to the last
            // checkpoint, and the error names the place after it.
            store_error(sink.index, &error)?;
            report.error = Some(error);
        }
    }
    let index = sink.index;
    index.set_meta_int("walk_end", report.reached_end as i64)?;
    index.set_meta_int("frames_left", report.frames_left as i64)?;
    index.set_meta_int("skipped_records", report.skipped_records as i64)?;
    match report.first_skipped {
        Some((word, k, sub)) => index.set_meta_text(
            "first_skipped",
            &format!("{word},{k},{}", sub.map_or(-1, i64::from)),
        )?,
        None => index.clear_meta("first_skipped")?,
    }
    match report.uncovered {
        Some((word, reason)) => index.set_meta_text("uncovered", &format!("{word},{reason}"))?,
        None => index.clear_meta("uncovered")?,
    }
    match report.no_text {
        Some((word, script, flags)) => {
            index.set_meta_text("no_text", &format!("{word},{script},{flags}"))?
        }
        None => index.clear_meta("no_text")?,
    }
    index.set_meta_text("inputs", &report.inputs.to_text())?;
    match report.ended {
        Some(word) => index.set_meta_int("ended", word as i64)?,
        None => index.clear_meta("ended")?,
    }
    match report.cut {
        Some(word) => index.set_meta_int("cut", word as i64)?,
        None => index.clear_meta("cut")?,
    }
    index.set_meta_int("words_read", report.words_read as i64)?;
    report.len_at_end = src.len();
    index.set_meta_int("len_at_end", report.len_at_end as i64)?;
    // Every word and every decision consumed: the walk stands exactly at the
    // end of what the stream held.
    let drained = report.reached_end && walker.pos() == Pos::new(src.len(), 0);
    index.set_meta_int("drained", drained as i64)?;
    report.drained = drained;
    Ok(report)
}

fn store_error(index: &Index, error: &StreamError) -> Result<()> {
    let (word, bits) = error
        .pos
        .map_or((-1i64, 0i64), |p| (p.word as i64, p.bits as i64));
    index.set_meta_text(
        "error",
        &format!("{}\t{word}\t{bits}\t{}", error.reason.name(), error.message),
    )
}

/// An error an earlier build stored for words that do not change.
fn persisted_error(index: &Index) -> Result<Option<StreamError>> {
    let Some(text) = index.meta_text("error")? else {
        return Ok(None);
    };
    let mut parts = text.splitn(4, '\t');
    let reason = match parts.next().unwrap_or("") {
        "bad_word" => Reason::BadWord,
        "cut_record" => Reason::CutRecord,
        "bad_self_index" => Reason::BadSelfIndex,
        "bad_start" => Reason::BadStart,
        "bad_blob" => Reason::BadBlob,
        "undefined" => Reason::Undefined,
        "inconsistent" => Reason::Inconsistent,
        "bad_code" => Reason::BadCode,
        "unknown_kind" => Reason::UnknownKind,
        "limit" => Reason::Limit,
        _ => Reason::Desync,
    };
    let word: i64 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(-1);
    let bits: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let message = parts.next().unwrap_or("").to_string();
    Ok(Some(StreamError {
        reason,
        message,
        pos: (word >= 0).then(|| Pos::new(word as u64, bits)),
    }))
}

fn report_from_index(index: &Index, error: Option<StreamError>) -> Result<BuildReport> {
    let last = index.last_checkpoint()?;
    let get = |k: &str| index.meta_int(k).map(|v| v.unwrap_or(0));
    let skipped = index.meta_text("first_skipped")?.and_then(|t| {
        let mut parts = t.split(',');
        let word = parts.next()?.parse().ok()?;
        let kind = parts.next()?.parse().ok()?;
        let sub: i64 = parts.next()?.parse().ok()?;
        Some((word, kind, u32::try_from(sub).ok()))
    });
    let uncovered = index.meta_text("uncovered")?.and_then(|t| {
        let (word, reason) = t.split_once(',')?;
        Some((word.parse().ok()?, reason.parse().ok()?))
    });
    let no_text = index.meta_text("no_text")?.and_then(|t| {
        let mut parts = t.split(',');
        Some((
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        ))
    });
    let inputs = index
        .meta_text("inputs")?
        .and_then(|t| InputSummary::from_text(&t))
        .unwrap_or_default();
    Ok(BuildReport {
        indexed: last.as_ref().map_or(Pos::new(0, 0), |c| c.snapshot.pos),
        step: last.as_ref().map_or(0, |c| c.snapshot.step),
        reached_end: get("walk_end")? != 0,
        error,
        frames_left: get("frames_left")? as usize,
        ended: index.meta_int("ended")?.map(|e| e as u64),
        cut: index.meta_int("cut")?.map(|e| e as u64),
        skipped_records: get("skipped_records")? as u64,
        first_skipped: skipped,
        uncovered,
        no_text,
        inputs,
        words_read: get("words_read")? as u64,
        len_at_end: get("len_at_end")? as u64,
        drained: get("drained")? != 0,
    })
}

/// What the last build left in the index, without walking.
pub fn report(index: &Index) -> Result<BuildReport> {
    report_from_index(index, persisted_error(index)?)
}

/// The registry the stream defined up to the index's last checkpoint.
pub fn registry_of(index: &Index) -> Result<Registry> {
    index.load_registry()
}
