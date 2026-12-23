//! The step each pause of a replay belongs to.
//!
//! A row says how many words and bits of its stream the replay had written when
//! it paused. The reader counts steps, and says for each at which word it takes
//! its next decision. The two agree but for the definitions between: V8 writes
//! the code of a function when it first compiles it, which can be after the
//! pause and before the decision. So both places are moved past every word that
//! says nothing about a step, and the step is the first one at that place that
//! stands at the site.
use super::{Language, Row, Site};
use crate::recording_stream::{
    error::{Result, StreamError},
    query::hex,
    reader::{Place, StreamReader},
    registry::blob_bytes,
    replay_point::{Words, is_a_step},
    source::WordSource,
    walk::{Flow, Frame, FrameKind, FuncKey, Prog, Sink, Walker},
    words::{Pos, Word, classify},
    wtf8::utf16_sha256,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// `place` past the definitions and empty words that stand there.
fn settled(words: &mut Words, mut place: Pos) -> Result<Pos> {
    while let Some(word) = words.word(place.word)? {
        match classify(word) {
            // The replay counts a word as full when the next one begins.
            Word::Branch { bits } if bits == place.bits => place = Pos::new(place.word + 1, 0),
            Word::Header(record) if place.bits == 0 && !is_a_step(record.kind) => {
                place.word += 1 + u64::from(record.count);
            }
            _ => break,
        }
    }
    Ok(place)
}

struct Wanted {
    row: usize,
    place: Pos,
}

struct SiteSteps {
    kind: FrameKind,
    offset: u32,
    /// The digest of its script or of its module.
    sha256: String,
    /// The rows of this site, the next one last.
    rows: Vec<Wanted>,
    /// The last step given to a row, and where it stood: two pauses can stand at
    /// one place, and then the next is the same instruction again.
    last: Option<(Pos, FuncKey, u32)>,
}

struct StepSink<'a> {
    files: &'a dyn WordSource,
    words: Words<'a>,
    /// Where the walk stood before the unit it is in: an instruction is told of
    /// when its decision has been read, and the replay paused before it.
    before: Pos,
    sites: Vec<SiteSteps>,
    /// The instructions at which a site stands in a function, by ordinal.
    known: HashMap<FuncKey, Vec<(u32, usize)>>,
    /// The digests of the scripts looked at, by the number of their text.
    scripts: HashMap<u64, String>,
    steps: Vec<Option<u64>>,
    /// Behind the last row.
    end: Pos,
    deadline: Instant,
    late: bool,
    error: Option<StreamError>,
}

impl StepSink<'_> {
    /// The digest a recipe names the script of a function by.
    fn script_of(&mut self, w: &Walker, function: u32) -> Result<Option<String>> {
        let script = w.reg.function(function).map(|f| f.script_id);
        let script = script.and_then(|id| w.reg.script(id));
        let Some(blob) = script.and_then(|script| w.reg.blob(script.blob)) else {
            return Ok(None);
        };
        if let Some(known) = self.scripts.get(&blob.number) {
            return Ok(Some(known.clone()));
        }
        let digest = utf16_sha256(&blob_bytes(self.files, blob, u64::MAX)?);
        self.scripts.insert(blob.number, digest.clone());
        Ok(Some(digest))
    }

    fn places_in(&mut self, w: &Walker, f: &Frame) -> Result<Vec<(u32, usize)>> {
        let mut found = Vec::new();
        if !self.sites.iter().any(|site| site.kind == f.kind) {
            return Ok(found);
        }
        match f.kind {
            FrameKind::Js => {
                let code = w.js_fn(f.id)?;
                for (at, site) in self.sites.iter().enumerate() {
                    if site.kind == f.kind {
                        let here = code.positions.iter().filter(|p| p.position == site.offset);
                        found.extend(here.filter_map(|p| Some((code.ordinal(p.offset)?, at))));
                    }
                }
                // The text is read only for a function with such a position.
                if !found.is_empty() {
                    let script = self.script_of(w, f.id)?;
                    found.retain(|(_, at)| Some(&self.sites[*at].sha256) == script.as_ref());
                }
            }
            FrameKind::Wasm => {
                let code = w.wasm_fn(f.id, f.func)?;
                let module = w.reg.module(w.func_key(f).id).map(|m| hex(&m.sha256));
                for (at, site) in self.sites.iter().enumerate() {
                    if site.kind == f.kind
                        && Some(&site.sha256) == module.as_ref()
                        && let Some(ordinal) = code.ordinal(site.offset)
                    {
                        found.push((ordinal, at));
                    }
                }
            }
        }
        found.sort_unstable();
        Ok(found)
    }

    fn passed(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Result<()> {
        let key = w.func_key(f);
        if !self.known.contains_key(&key) {
            let places = self.places_in(w, f)?;
            self.known.insert(key, places);
        }
        let places = &self.known[&key];
        let first = places.partition_point(|(ordinal, _)| *ordinal < from);
        if places.get(first).is_none_or(|(ordinal, _)| *ordinal >= to) {
            return Ok(());
        }
        let here = settled(&mut self.words, self.before)?;
        for (ordinal, site) in &places[first..] {
            if *ordinal >= to {
                break;
            }
            let site = &mut self.sites[*site];
            while site.rows.last().is_some_and(|row| row.place < here) {
                site.rows.pop();
            }
            let another = site
                .last
                .is_some_and(|(place, k, o)| place == here && (k, o) != (key, *ordinal));
            if !another && site.rows.last().is_some_and(|row| row.place == here) {
                let row = site.rows.pop().expect("it was there").row;
                self.steps[row] = Some(w.step + u64::from(ordinal - from));
                site.last = Some((here, key, *ordinal));
            }
        }
        Ok(())
    }

    fn take(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        match self.passed(w, f, from, to) {
            Ok(()) => Flow::Go,
            Err(error) => {
                self.error = Some(error);
                Flow::Stop
            }
        }
    }
}

impl Sink for StepSink<'_> {
    fn boundary(&mut self, w: &Walker) -> Flow {
        if w.pos() > self.end {
            return Flow::Stop;
        }
        self.before = w.pos();
        self.late = Instant::now() >= self.deadline;
        if self.late { Flow::Stop } else { Flow::Go }
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        self.take(w, f, from, to)
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        self.take(w, f, f.pc, f.pc + 1)
    }
}

impl StreamReader {
    /// Gives each row of a page the step it belongs to. The rows are in the
    /// order of the run. A row past what the index covers has none yet. Returns
    /// how many rows were looked for before the time was up.
    pub fn steps_of_rows(
        &self,
        sites: &[Site],
        rows: &mut [Row],
        budget: Duration,
    ) -> Result<usize> {
        let progress = self.progress()?;
        let covered =
            rows.partition_point(|row| progress.complete || row.word < progress.indexed_words);
        let Some(first) = rows[..covered].first() else {
            return Ok(rows.len());
        };
        let start = self.start_for(Place::Word(first.word.saturating_sub(1)))?;
        let mut words = Words::new(&self.files);
        let mut wanted: Vec<SiteSteps> = sites
            .iter()
            .map(|site| SiteSteps {
                kind: match site.language {
                    Language::Wasm => FrameKind::Wasm,
                    Language::JavaScript => FrameKind::Js,
                },
                // No code stands at the last one.
                offset: site
                    .offset
                    .filter(|_| site.found == Some(true))
                    .and_then(|at| u32::try_from(at).ok())
                    .unwrap_or(u32::MAX),
                sha256: site.sha256.clone(),
                rows: Vec::new(),
                last: None,
            })
            .collect();
        let mut places = Vec::with_capacity(covered);
        for (at, row) in rows[..covered].iter().enumerate() {
            let place = settled(&mut words, Pos::new(row.word, row.bits))?;
            places.push(place);
            if let Some(site) = wanted.get_mut(row.site as usize) {
                site.rows.push(Wanted { row: at, place });
            }
        }
        for site in &mut wanted {
            site.rows.reverse();
        }
        let mut sink = StepSink {
            files: &self.files,
            words,
            before: Pos::ZERO,
            sites: wanted,
            known: HashMap::new(),
            scripts: HashMap::new(),
            steps: vec![None; covered],
            end: places.last().copied().unwrap_or_default(),
            deadline: Instant::now() + budget,
            late: false,
            error: None,
        };
        let mut walker = self.walker_at(&start)?;
        let ended = walker.run(&mut sink)?;
        if let Some(error) = sink.error {
            return Err(error);
        }
        for (row, step) in rows.iter_mut().zip(&sink.steps) {
            row.step = *step;
        }
        if sink.late && ended == Prog::Halt {
            let stood = walker.pos();
            return Ok(places.partition_point(|place| *place < stood));
        }
        Ok(rows.len())
    }
}
