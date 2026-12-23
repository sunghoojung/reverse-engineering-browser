//! The recordings of the sessions this backend serves: one reader per stream,
//! kept open, and one worker that indexes the streams a little at a time.
//!
//! A query never waits for an index to finish. It answers from what is
//! indexed and says how much that is, and the worker goes on in the
//! background, following a stream that is still written.
use super::{
    code_cache::CodeCache,
    error::Result,
    inputs::ByReason,
    reader::{Progress, StreamReader},
    replay_point::agreed_in_replay,
    replays::{self, Replay},
    source::Recording,
    verify::{Verdict, not_in_the_manifest},
};
use crate::count_text::plural;
use crate::index_db;
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How long the worker spends on one stream before it turns to the next.
const SLICE: Duration = Duration::from_millis(200);
/// How long it waits when every stream is as indexed as it can be.
const IDLE: Duration = Duration::from_millis(400);
/// How long one listing takes digests, for all its streams together. The chunks
/// it did not reach are `pending`, and the worker goes on with them.
const LISTING_HASHING: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Serialize)]
pub struct StreamSummary {
    pub stream: u64,
    pub process_id: Option<u64>,
    pub thread_id: Option<u64>,
    pub thread_kind: Option<u32>,
    /// The manifest's state: `writing`, `ended`, `producer_gone`, `gave_up`,
    /// `disk_full`, or `unlisted`.
    pub state: String,
    pub manifest_words: Option<u64>,
    pub verdict: Option<Verdict>,
    pub progress: Option<Progress>,
    /// Why the stream could not be opened, when it could not.
    pub error: Option<String>,
}

const VERDICT_RESTS_ON: &str = "conditions 1 to 5 of each stream; get_session_completeness checks 1 to 4 only (not the decoder, condition 5)";

/// What the recording as a whole is, as `reb-recording-verify` of the recorder
/// says it and one more thing: its streams are whole in the decoder's sense
/// too, which is condition 5 of "Complete". A recording is complete when its
/// manifest is closed and lists no reason, no stream folder is unlisted, it
/// holds a stream, and every stream is whole.
#[derive(Clone, Debug, Serialize)]
pub struct RecordingSummary {
    /// `complete`, `inputs_complete`, `not_complete`, or `pending` while
    /// nothing failed yet and something is not decided: a recorder still
    /// writing, an index still being built. `inputs_complete` is a light
    /// recording that holds every outside input; its steps are not recorded.
    pub verdict: &'static str,
    pub complete: bool,
    /// Which checks this verdict is made of, so that it is not read against
    /// the one of the session's completeness.
    pub verdict_rests_on: &'static str,
    pub manifest_readable: bool,
    pub manifest_error: Option<String>,
    pub closed: bool,
    /// The manifest's own reasons the recording is incomplete.
    pub incomplete: Vec<String>,
    /// Stream folders the manifest does not list, and that hold something or
    /// belong to a finished recording.
    pub unlisted_streams: Vec<u64>,
    /// Folders a running recorder keeps ready for threads that may start
    /// (`Recording::waiting`). They hold no word and are no streams.
    pub waiting_folders: Vec<u64>,
    /// Streams the manifest lists, and how many of them are whole.
    pub streams: u64,
    pub whole_streams: u64,
    /// Light streams that hold every outside input. They have no steps.
    pub inputs_complete_streams: u64,
    pub reasons: Vec<String>,
    /// Whether every outside input of the recording is held, told apart from
    /// `complete`, which is the control flow: a recording can be complete while
    /// some input values are marked as not held.
    pub inputs: RecordingInputs,
}

/// The outside inputs of a whole recording.
#[derive(Clone, Debug, Serialize)]
pub struct RecordingInputs {
    /// `held`, `not_held`, or `pending` while nothing says they are not and
    /// something is not decided.
    pub state: &'static str,
    pub held: bool,
    /// Streams the manifest lists, and how many of them hold every input.
    pub streams: u64,
    pub streams_held: u64,
    /// Values marked as not held in all streams, and by reason.
    pub marked: u64,
    pub marks_by_reason: ByReason,
    pub reasons: Vec<String>,
}

/// Up to where a replay is known to be the recorded run, counted in the words
/// and steps of the replay's own stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proven {
    pub word: u64,
    /// The first step that is not known to be the page's, `None` while the index
    /// of the replay does not reach it.
    pub step: Option<u64>,
}

/// The fact of a replay's index that holds [`Proven::word`]: finding it reads
/// both streams up to there, and neither changes.
const PROVEN_WORD: &str = "replay_proven_word";

/// The streams of a session and what the recording they make is.
#[derive(Clone, Debug, Serialize)]
pub struct Listing {
    pub recording: RecordingSummary,
    pub streams: Vec<StreamSummary>,
}

/// One reason and the streams it holds for. What is wrong with the recording is
/// wrong with each of its streams, and a recording can have hundreds, so what
/// they share is said once.
struct Said {
    streams: Vec<u64>,
    /// What the streams are for it, or nothing.
    are: &'static str,
    why: String,
}

impl Said {
    fn text(&self) -> String {
        let (who, is) = match &self.streams[..] {
            [one] => (format!("stream {one}"), "is"),
            many => {
                let numbers: Vec<_> = many.iter().map(u64::to_string).collect();
                (format!("streams {}", numbers.join(", ")), "are")
            }
        };
        let mut text = match self.are {
            "" => who,
            are => format!("{who} {is} {are}"),
        };
        if !self.why.is_empty() {
            text += ": ";
            text += &self.why;
        }
        text
    }
}

fn say(said: &mut Vec<Said>, stream: u64, are: &'static str, why: String) {
    match said.iter_mut().find(|s| s.are == are && s.why == why) {
        Some(same) => same.streams.push(stream),
        None => said.push(Said {
            streams: vec![stream],
            are,
            why,
        }),
    }
}

fn summarize(
    recording: &Recording,
    waiting: Vec<u64>,
    streams: &[StreamSummary],
) -> RecordingSummary {
    let manifest = recording.manifest.as_ref();
    let closed = manifest.is_some_and(|m| m.closed);
    let incomplete = manifest.map_or_else(Vec::new, |m| m.incomplete.clone());
    let mut unlisted = recording.unlisted();
    unlisted.retain(|number| !waiting.contains(number));
    let listed: Vec<&StreamSummary> = streams.iter().filter(|s| s.state != "unlisted").collect();
    let whole = listed
        .iter()
        .filter(|s| s.verdict.as_ref().is_some_and(|v| v.whole))
        .count() as u64;
    let inputs_complete = listed
        .iter()
        .filter(|s| {
            s.verdict
                .as_ref()
                .is_some_and(|v| v.verdict == "inputs_complete")
        })
        .count() as u64;
    let mut reasons = Vec::new();
    let (mut failed, mut undecided) = (false, false);
    match (manifest, &recording.manifest_error) {
        (_, Some(error)) => {
            failed = true;
            reasons.push(format!("the manifest cannot be read: {error}"));
        }
        (None, None) => {
            undecided = true;
            reasons.push("the recorder has not written a manifest yet".to_string());
        }
        _ => {}
    }
    if manifest.is_some() && !closed {
        undecided = true;
        reasons.push("the manifest is not closed: the recorder has not stored every stream".into());
    }
    for reason in &incomplete {
        failed = true;
        reasons.push(format!("the recording says it is incomplete: {reason}"));
    }
    if !unlisted.is_empty() {
        if closed {
            failed = true;
        } else {
            undecided = true;
        }
        reasons.push(not_in_the_manifest(&unlisted));
    }
    if manifest.is_some_and(|m| m.streams.is_empty()) {
        if closed {
            failed = true;
        }
        reasons.push("it holds no stream, so nothing was recorded".into());
    }
    // Whatever failed in the manifest could have lost an input record, so the
    // inputs cannot be held either; the streams add their own findings.
    let (mut inputs_failed, mut inputs_undecided) = (failed, undecided);
    let (mut stream_reasons, mut input_reasons) = (Vec::new(), Vec::new());
    let (mut marked, mut by_reason, mut streams_held) = (0u64, ByReason::default(), 0u64);
    for stream in &listed {
        match stream.verdict.as_ref().map(|v| (v.inputs.state, &v.inputs)) {
            Some(("held", _)) => streams_held += 1,
            Some((state, inputs)) => {
                if state == "not_held" {
                    inputs_failed = true;
                } else {
                    inputs_undecided = true;
                }
                marked = marked.saturating_add(inputs.marked);
                by_reason = by_reason.plus(inputs.marks_by_reason);
                for why in &inputs.reasons {
                    say(&mut input_reasons, stream.stream, "", why.clone());
                }
            }
            None => inputs_undecided = true,
        }
        match &stream.verdict {
            Some(v) if v.whole || v.verdict == "inputs_complete" => {}
            Some(v) if v.verdict == "not_whole" => {
                failed = true;
                let why = v
                    .first_failure
                    .as_ref()
                    .map_or_else(String::new, |f| f.message.clone());
                say(&mut stream_reasons, stream.stream, "not whole", why);
            }
            _ => {
                undecided = true;
                let why = match &stream.progress {
                    Some(p) if !p.complete => format!(
                        "the decoder (condition 5) has read {} of {}",
                        p.indexed_words,
                        plural(p.words, "word", "words")
                    ),
                    _ => String::new(),
                };
                say(&mut stream_reasons, stream.stream, "not decided yet", why);
            }
        }
    }
    reasons.extend(stream_reasons.iter().map(Said::text));
    let mut input_reasons: Vec<String> = input_reasons.iter().map(Said::text).collect();
    let kept = !failed && !undecided && manifest.is_some_and(|m| !m.streams.is_empty());
    let complete = kept && inputs_complete == 0;
    if inputs_complete > 0 {
        reasons.push(format!(
            "light streams: {inputs_complete} of {}. A light stream holds the outside inputs and no step, which only a replay can add",
            listed.len()
        ));
    }
    let has_streams = manifest.is_some_and(|m| !m.streams.is_empty());
    if inputs_failed && input_reasons.is_empty() {
        input_reasons.push(
            "the recording is not complete, so an input record may be missing: see reasons".into(),
        );
    }
    let inputs_state = if inputs_failed || (closed && !has_streams) {
        "not_held"
    } else if inputs_undecided || !has_streams {
        "pending"
    } else {
        "held"
    };
    let inputs = RecordingInputs {
        state: inputs_state,
        held: inputs_state == "held",
        streams: manifest.map_or(0, |m| m.streams.len() as u64),
        streams_held,
        marked,
        marks_by_reason: by_reason,
        reasons: input_reasons,
    };
    RecordingSummary {
        verdict: if complete {
            "complete"
        } else if kept {
            "inputs_complete"
        } else if failed {
            "not_complete"
        } else {
            "pending"
        },
        complete,
        verdict_rests_on: VERDICT_RESTS_ON,
        manifest_readable: manifest.is_some(),
        manifest_error: recording.manifest_error.clone(),
        closed,
        incomplete,
        unlisted_streams: unlisted,
        waiting_folders: waiting,
        streams: manifest.map_or(0, |m| m.streams.len() as u64),
        whole_streams: whole,
        inputs_complete_streams: inputs_complete,
        reasons,
        inputs,
    }
}

struct Inner {
    readers: Mutex<HashMap<(PathBuf, u64), Arc<StreamReader>>>,
    codes: Arc<CodeCache>,
    stop: AtomicBool,
    worker: Mutex<bool>,
    /// Held while a reader is opened (which makes its index folder) and while
    /// an index is cleared, so a reader that a request opens as a clear goes
    /// by cannot leave an index behind for a recording that is gone.
    opening: Mutex<()>,
}

pub struct Service {
    inner: Arc<Inner>,
}

impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

impl Service {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                readers: Mutex::new(HashMap::new()),
                codes: Arc::new(CodeCache::new()),
                stop: AtomicBool::new(false),
                worker: Mutex::new(false),
                opening: Mutex::new(()),
            }),
        }
    }

    /// The recording folder of a session, if it has one.
    pub fn recording(&self, session: &Path) -> Result<Option<Recording>> {
        Recording::open(session)
    }

    /// The reader of one stream, opened once and kept.
    pub fn reader(&self, session: &Path, stream: u64) -> Result<Arc<StreamReader>> {
        let key = (session.to_path_buf(), stream);
        if let Some(reader) = self.inner.readers.lock().unwrap().get(&key) {
            return Ok(reader.clone());
        }
        let _opening = self.inner.opening.lock().unwrap();
        if let Some(reader) = self.inner.readers.lock().unwrap().get(&key) {
            return Ok(reader.clone());
        }
        let recording = Recording::open(session)?.ok_or_else(|| {
            super::error::StreamError::new(
                super::error::Reason::Container,
                "the session has no recording folder",
            )
        })?;
        let reader = Arc::new(StreamReader::open(
            &recording,
            session,
            stream,
            self.inner.codes.clone(),
        )?);
        self.inner
            .readers
            .lock()
            .unwrap()
            .insert(key, reader.clone());
        self.start_worker();
        Ok(reader)
    }

    /// Every stream of a session with its verdict so far and how much of it
    /// the index covers. `None` when the session has no recording.
    pub fn list(&self, session: &Path) -> Result<Option<Listing>> {
        let Some(recording) = Recording::open(session)? else {
            return Ok(None);
        };
        let mut out = Vec::new();
        let hashing = Instant::now() + LISTING_HASHING;
        let waiting = recording.waiting()?;
        let mut numbers = recording.stream_numbers();
        numbers.retain(|number| !waiting.contains(number));
        for stream in numbers {
            let listed = recording.manifest.as_ref().and_then(|m| m.stream(stream));
            let mut summary = StreamSummary {
                stream,
                process_id: listed.map(|e| e.process_id),
                thread_id: listed.map(|e| e.thread_id),
                thread_kind: listed.map(|e| e.thread_kind),
                state: listed.map_or_else(|| "unlisted".into(), |e| e.state.clone()),
                manifest_words: listed.map(|e| e.words),
                verdict: None,
                progress: None,
                error: None,
            };
            let read = || -> Result<_> {
                let reader = self.reader(session, stream)?;
                let verdict = reader.verdict_by(Some(Duration::ZERO), Some(hashing))?;
                Ok((verdict, reader.progress()?))
            };
            match index_db::again(read) {
                Ok((verdict, progress)) => {
                    summary.verdict = Some(verdict);
                    summary.progress = Some(progress);
                }
                Err(error) => summary.error = Some(error.to_string()),
            }
            out.push(summary);
        }
        Ok(Some(Listing {
            recording: summarize(&recording, waiting, &out),
            streams: out,
        }))
    }

    /// Up to where the replay in `folder` is the run that the recording of
    /// `session` holds. `None` when its report names no place, or it wrote no
    /// stream.
    pub fn proven(&self, session: &Path, folder: &Path, replay: &Replay) -> Result<Option<Proven>> {
        let (Some(stream), Some(agreed_to)) = (replay.recorded_stream, replay.agreed_to_word)
        else {
            return Ok(None);
        };
        let holds = |recording: &Recording| recording.stream_numbers().contains(&stream);
        let (Some(recorded), Some(replayed)) = (
            Recording::open(session)?.filter(holds),
            Recording::open(folder)?.filter(holds),
        ) else {
            return Ok(None);
        };
        let reader = self.reader(folder, stream)?;
        let known = reader.with_index(|index| index.meta_int(PROVEN_WORD))?;
        let word = match known {
            Some(word) => word as u64,
            None => {
                let word = agreed_in_replay(
                    &recorded.files(stream)?,
                    agreed_to,
                    &replayed.files(stream)?,
                )?;
                reader.with_index(|index| index.set_meta_int(PROVEN_WORD, word as i64))?;
                word
            }
        };
        Ok(Some(Proven {
            word,
            step: reader.step_at_word(word)?,
        }))
    }

    fn start_worker(&self) {
        let mut started = self.inner.worker.lock().unwrap();
        if *started {
            return;
        }
        *started = true;
        let inner: Weak<Inner> = Arc::downgrade(&self.inner);
        std::thread::Builder::new()
            .name("recording-index".into())
            .spawn(move || work(inner))
            .ok();
    }

    /// Drops every reader of a session and of the replays beside its
    /// recording, so their files can be removed.
    pub fn forget(&self, session: &Path) {
        self.inner
            .readers
            .lock()
            .unwrap()
            .retain(|(path, _), _| !path.starts_with(session));
    }

    /// What `capture clear` does to what was made from the recording: the index
    /// folder is removed and no reader keeps it, and so is every replay
    /// (`tools/replay-recording.py`). They hold what the recording held
    /// (counts, outcomes, where each function and event stands, and in a replay
    /// every step and value), so they go as soon as the recording has. The
    /// recording itself is not touched here: its removal has checks of its own
    /// (`recording_clear`), and this must never take away a folder that those
    /// checks refused. Clearing what is not there is not an error, so a clear
    /// that stopped halfway can be repeated. A link in a folder's place is
    /// removed, never followed.
    pub fn clear_derived(&self, session: &Path) -> std::io::Result<()> {
        let _opening = self.inner.opening.lock().unwrap();
        self.forget(session);
        for name in ["recording-index", replays::FOLDER] {
            let path = session.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path)?,
                Ok(_) => std::fs::remove_file(&path)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
    }
}

/// The index worker: one slice per stream that is not as indexed as it can
/// be, until the service goes.
fn work(inner: Weak<Inner>) {
    loop {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if inner.stop.load(Ordering::Relaxed) {
            return;
        }
        let readers: Vec<_> = inner.readers.lock().unwrap().values().cloned().collect();
        let mut worked = false;
        for reader in readers {
            if inner.stop.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(progress) = reader.progress()
                && progress.complete
                && reader.is_final()
            {
                worked |= reader.take_digests(SLICE).unwrap_or(false);
                continue;
            }
            if let Ok(report) = reader.build(Some(SLICE)) {
                worked |= !report.reached_end && report.error.is_none();
            }
        }
        drop(inner);
        if !worked {
            std::thread::sleep(IDLE);
        }
    }
}
