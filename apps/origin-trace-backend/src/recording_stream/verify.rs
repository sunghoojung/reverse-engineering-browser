//! The verdict on one stream: the five conditions of "Complete" in
//! `protocol/native-recording-stream-v1.md`, each checked from the files
//! alone, and the first place that fails.
//!
//! A verdict never says more than the files show. A condition that cannot be
//! decided yet, because the stream is still written or the index has not
//! reached the end, is `pending`, and a stream with a pending condition and no
//! failed one is not `whole` either.
use super::{
    build::BuildReport,
    chunk_check::Digests,
    error::{Reason, StreamError},
    inputs::{ByReason, InputSummary},
    source::{CHUNK_HEADER_BYTES, CHUNK_WORDS, ChunkMeta, Manifest, ManifestStream},
};
use crate::count_text::plural;
use serde::Serialize;

pub const CONDITION_NAMES: [&str; 5] = [
    "manifest closed and stream ended",
    "chunks contiguous, digests match, words exact",
    "starts with stream_begin, covers JavaScript and Wasm, self-indexes agree",
    "every record whole",
    "decoder consumes everything",
];

/// Condition 3 of a light stream, which has to say the opposite about steps.
pub const LIGHT_CONDITION_THREE: &str =
    "starts with stream_begin of a light stream, covers the outside inputs and claims no step";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Condition {
    pub number: u8,
    pub name: &'static str,
    /// `pass`, `fail` or `pending`.
    pub state: &'static str,
    pub message: Option<String>,
    pub word: Option<u64>,
    pub bits: Option<u32>,
}

impl Condition {
    fn new(number: u8) -> Self {
        Self {
            number,
            name: CONDITION_NAMES[number as usize - 1],
            state: "pending",
            message: None,
            word: None,
            bits: None,
        }
    }
    pub fn pass(number: u8) -> Self {
        Self {
            state: "pass",
            ..Self::new(number)
        }
    }
    pub fn pending(number: u8, message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::new(number)
        }
    }
    pub fn fail(number: u8, message: impl Into<String>, place: Option<(u64, u32)>) -> Self {
        Self {
            state: "fail",
            message: Some(message.into()),
            word: place.map(|p| p.0),
            bits: place.map(|p| p.1),
            ..Self::new(number)
        }
    }
    fn from_error(number: u8, error: &StreamError) -> Self {
        Self::fail(
            number,
            format!("{}: {}", error.reason.name(), error.message),
            error.pos.map(|p| (p.word, p.bits)),
        )
    }
}

/// What the stream says cannot run unrecorded.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct CoverageBits {
    pub bits: u64,
    pub javascript: bool,
    pub wasm: bool,
    pub outside_inputs: bool,
}

impl CoverageBits {
    pub fn new(bits: u64) -> Self {
        Self {
            bits,
            javascript: bits & 1 != 0,
            wasm: bits & 2 != 0,
            outside_inputs: bits & 4 != 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Failure {
    pub condition: u8,
    pub word: Option<u64>,
    pub bits: Option<u32>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Verdict {
    pub stream: u64,
    /// `whole`, `inputs_complete`, `not_whole`, or `pending` while nothing
    /// failed and something is not decided yet. `inputs_complete` is the best
    /// a light stream can be: every outside input is held, and the steps are
    /// not recorded.
    pub verdict: &'static str,
    /// Whether the control flow is whole, which it never is in a light stream.
    pub whole: bool,
    /// What the stream records: `steps_and_inputs`, or `inputs_only` for a
    /// light stream. None before the walk has read `stream_begin`.
    pub records: Option<&'static str>,
    /// The manifest's state for the stream, or `unlisted`.
    pub state: String,
    pub manifest_closed: bool,
    /// Words the reader can use: the unbroken run of chunks from word 0.
    pub words: u64,
    pub conditions: Vec<Condition>,
    pub first_failure: Option<Failure>,
    pub coverage: Option<CoverageBits>,
    pub frames_left: usize,
    /// The producer's process went away with an entry into page code open: it
    /// crashed, or was ended in the middle of a task.
    pub ended_in_page_code: bool,
    /// Index of a record a killed producer's stream ends inside.
    pub cut_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub unknown_records: u64,
    /// Outside input records, by count: no value is in here.
    pub outside_inputs: InputSummary,
    /// Whether every outside input was held, apart from the control flow
    /// `whole` speaks of.
    pub inputs: InputsVerdict,
}

/// The verdict of the outside inputs of one stream. `whole` says the control
/// flow is whole; control flow can be whole while some input values are marked
/// as not held, so the two are told apart. All inputs are held when the
/// coverage has bit 2 and the stream has none of the six marks the contract
/// lists: a `not kept` cell, an entity with content of a kind the contract does
/// not describe (flag bit 6), an entity with own properties the stream does not
/// have (flag bit 5), a `host_buffer` record of flag 2, a `host_read` of kind 7
/// (shared memory visible to a second agent) and a `host_read` of kind 11
/// (crossings dropped while the recorder was writing).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InputsVerdict {
    /// `held`, `not_held`, or `pending` while nothing says they are not and
    /// the stream is not read to its end.
    pub state: &'static str,
    pub held: bool,
    /// Whether `stream_begin` says the outside inputs are covered (bit 2).
    pub covered: Option<bool>,
    /// The `not kept` cells and buffer reasons, all together and by reason.
    pub marked: u64,
    pub marks_by_reason: ByReason,
    /// The word of the first mark and its reason.
    pub first_mark: Option<(u64, u8)>,
    /// Entities with content of a kind the contract does not describe.
    pub entities_not_described: u64,
    /// Entities with own properties the stream says it does not have.
    pub own_properties_not_kept: u64,
    /// `host_read` records of kind 7: a shared buffer became visible to a
    /// second agent.
    pub shared_buffers: u64,
    /// Crossings the recorder dropped while it was writing a record.
    pub crossings_dropped: u64,
    /// Why they are not held, one line each.
    pub reasons: Vec<String>,
}

/// Judges the outside inputs from what the walk counted. `walk_ok` is whether
/// the walk read the stream to its end without a failure, `walk_failed` that
/// it could not.
fn inputs_verdict(
    summary: Option<&InputSummary>,
    coverage: Option<&CoverageBits>,
    walk_ok: bool,
    walk_failed: bool,
) -> InputsVerdict {
    let summary = summary.copied().unwrap_or_default();
    let mut reasons = Vec::new();
    if let Some(c) = coverage
        && !c.outside_inputs
    {
        reasons.push(
            "stream_begin has no coverage bit 2: the browser could cross values unrecorded"
                .to_owned(),
        );
    }
    let marked = summary.by_reason.total();
    if marked > 0 {
        let (word, reason) = summary.first_mark.unwrap_or((0, 0));
        reasons.push(format!(
            "{} marked as not held ({}); the first, reason {reason}, is at word {word}",
            plural(marked, "value is", "values are"),
            summary.by_reason.describe()
        ));
    }
    if summary.undescribed > 0 {
        reasons.push(format!(
            "{} content of a kind the contract does not describe (flag bit 6)",
            plural(summary.undescribed, "entity has", "entities have")
        ));
    }
    if summary.unread_own > 0 {
        reasons.push(format!(
            "{} own properties the stream does not have (flag bit 5)",
            if summary.unread_own == 1 {
                "1 entity has".to_owned()
            } else {
                format!("{} entities have", summary.unread_own)
            }
        ));
    }
    if summary.shared_buffers > 0 {
        reasons.push(format!(
            "{} became visible to a second agent (host_read kind 7), whose writes the stream cannot place",
            plural(summary.shared_buffers, "shared buffer", "shared buffers")
        ));
    }
    if summary.dropped > 0 {
        reasons.push(format!(
            "{} dropped while the recorder was writing a record (host_read kind 11, the first at word {})",
            plural(summary.dropped, "crossing was", "crossings were"),
            summary.first_dropped.unwrap_or(0)
        ));
    }
    let state = if !reasons.is_empty() {
        "not_held"
    } else if walk_failed {
        reasons.push("the stream cannot be read to its end, so what it holds is not known".into());
        "not_held"
    } else if walk_ok && coverage.is_some() {
        "held"
    } else {
        "pending"
    };
    InputsVerdict {
        state,
        held: state == "held",
        covered: coverage.map(|c| c.outside_inputs),
        marked,
        marks_by_reason: summary.by_reason,
        first_mark: summary.first_mark,
        entities_not_described: summary.undescribed,
        own_properties_not_kept: summary.unread_own,
        shared_buffers: summary.shared_buffers,
        crossings_dropped: summary.dropped,
        reasons,
    }
}

/// What a state of the manifest means for whether the stream is whole.
fn state_meaning(state: &str) -> &'static str {
    match state {
        "gave_up" => "the producer stopped waiting for room, so what it did afterwards is missing",
        "disk_full" => "the recorder stopped for want of disk space, so what came later is missing",
        "lost" => "the recorder could not keep or trust part of the stream",
        _ => "the stream is not one the recorder finished",
    }
}

/// Which stream folders the manifest does not list. A process can prepare many,
/// so their numbers are given once, in the recording's `unlisted_streams`.
pub fn not_in_the_manifest(unlisted: &[u64]) -> String {
    match unlisted {
        [one] => format!("stream folder {one} is not in the manifest"),
        many => format!(
            "{} stream folders are not in the manifest: see recording.unlisted_streams",
            many.len()
        ),
    }
}

/// What the recording as a whole has to say about every one of its streams
/// (condition 1 of "Complete"): the manifest is closed and lists no reason it
/// is incomplete and no stream folder it does not know.
pub struct RecordingFacts<'a> {
    pub manifest: Option<&'a Manifest>,
    /// Why `manifest.json` exists and cannot be read.
    pub manifest_error: Option<&'a str>,
    /// Stream folders the manifest does not list.
    pub unlisted: &'a [u64],
}

/// Conditions 1 and 2 from the manifest, the chunk files and what is known of
/// their digests. This reads no file: a chunk whose digest was not taken is
/// `pending`, never passed.
pub fn check_container(
    recording: &RecordingFacts,
    entry: Option<&ManifestStream>,
    chunks: &[ChunkMeta],
    digests: &Digests,
) -> (Condition, Condition) {
    let Some(manifest) = recording.manifest else {
        if let Some(error) = recording.manifest_error {
            let fail = |n| {
                Condition::fail(
                    n,
                    format!("the manifest cannot be read, so nothing is whole: {error}"),
                    Some((0, 0)),
                )
            };
            return (fail(1), fail(2));
        }
        let pending = |n| Condition::pending(n, "the recorder has not written a manifest");
        return (pending(1), pending(2));
    };
    let Some(entry) = entry else {
        let message = "the manifest does not list this stream";
        return if manifest.closed {
            (
                Condition::fail(1, message, None),
                Condition::pending(2, "the stream is not listed"),
            )
        } else {
            (
                Condition::pending(1, message),
                Condition::pending(2, message),
            )
        };
    };
    // Reasons only ever get added, so one is a failure whether or not the
    // manifest is closed. A folder the manifest lacks may be a stream the
    // recorder has not listed yet, which only a closed manifest settles.
    let one = if let Some((first, more)) = manifest.incomplete.split_first() {
        // Every stream of the recording says this, so it names one reason and
        // where the others are.
        let more = match more.len() {
            0 => String::new(),
            n => format!(" (and {n} more in recording.incomplete)"),
        };
        Condition::fail(
            1,
            format!("the recording says it is incomplete: {first}{more}"),
            Some((entry.words, 0)),
        )
    } else if !recording.unlisted.is_empty() && manifest.closed {
        Condition::fail(
            1,
            not_in_the_manifest(recording.unlisted),
            Some((entry.words, 0)),
        )
    } else {
        match entry.state.as_str() {
            "ended" | "producer_gone" if manifest.closed => Condition::pass(1),
            "ended" | "producer_gone" => Condition::pending(1, "the manifest is not closed yet"),
            "writing" => Condition::pending(1, "the stream is still written"),
            other => Condition::fail(
                1,
                format!("the stream is {other}: {}", state_meaning(other)),
                Some((entry.words, 0)),
            ),
        }
    };
    if entry.state == "writing" {
        return (one, Condition::pending(2, "the stream is still written"));
    }
    (one, check_chunks(entry, chunks, digests, manifest.closed))
}

fn check_chunks(
    entry: &ManifestStream,
    chunks: &[ChunkMeta],
    digests: &Digests,
    closed: bool,
) -> Condition {
    let fail = |message: String, word: u64| Condition::fail(2, message, Some((word, 0)));
    if entry.discarded_words != 0 {
        return fail(
            format!(
                "the recorder discarded {}",
                plural(entry.discarded_words, "word", "words")
            ),
            0,
        );
    }
    let listed_words: u64 = entry.chunks.iter().map(|c| c.words).sum();
    if listed_words != entry.words {
        return fail(
            format!(
                "the chunks hold {} and the manifest says {}",
                plural(listed_words, "word", "words"),
                entry.words
            ),
            listed_words.min(entry.words),
        );
    }
    check_files(entry, chunks, digests, closed)
}

/// The part of condition 2 the chunk files answer: each one the manifest lists
/// is on disk, whole, in its place and hashes to its digest, and no other is
/// there.
pub fn check_files(
    entry: &ManifestStream,
    chunks: &[ChunkMeta],
    digests: &Digests,
    closed: bool,
) -> Condition {
    let fail = |message: String, word: u64| Condition::fail(2, message, Some((word, 0)));
    let mut at = 0u64;
    let mut open_chunk = None;
    let mut unchecked = 0u64;
    for (n, listed) in entry.chunks.iter().enumerate() {
        let Ok(found) = chunks.binary_search_by_key(&(n as u64), |c| c.number) else {
            return fail(format!("chunk {n} is not on disk"), at);
        };
        let chunk = &chunks[found];
        if let Some(fault) = chunk_fault(entry, n, chunk, at) {
            return fail(format!("chunk {n} {fault}"), at);
        }
        match &listed.sha256 {
            // A chunk the recorder has not closed has no digest yet.
            None if !closed => open_chunk = open_chunk.or(Some(n)),
            None => return fail(format!("chunk {n} has no digest in the manifest"), at),
            Some(expected) => match digests.matches(chunk, expected) {
                Ok(Some(true)) => {}
                Ok(Some(false)) => {
                    return fail(format!("chunk {n} does not hash to its digest"), at);
                }
                Ok(None) => unchecked += 1,
                Err(error) => return fail(format!("chunk {n} cannot be read: {error}"), at),
            },
        }
        at += listed.words;
    }
    if let Some(extra) = chunks
        .iter()
        .find(|c| c.number >= entry.chunks.len() as u64)
    {
        return fail(
            format!(
                "chunk {} is on disk and the manifest does not list it",
                extra.number
            ),
            at,
        );
    }
    if let Some(n) = open_chunk {
        return Condition::pending(
            2,
            format!("chunk {n} has no digest yet: the recorder has not closed it"),
        );
    }
    if unchecked > 0 {
        return Condition::pending(
            2,
            format!(
                "chunks not checked against their digests yet: {unchecked} of {}; ask again",
                entry.chunks.len()
            ),
        );
    }
    Condition::pass(2)
}

/// What is wrong with the file of chunk `n` before its words are looked at, as
/// the end of a sentence about it. `first` is the word it has to start at.
pub fn chunk_fault(
    entry: &ManifestStream,
    n: usize,
    chunk: &ChunkMeta,
    first: u64,
) -> Option<String> {
    let listed = entry.chunks[n].words;
    let size = CHUNK_HEADER_BYTES + listed.saturating_mul(8);
    if let Some(damage) = &chunk.damage {
        Some(format!("is damaged: {damage}"))
    } else if chunk.stream != entry.stream {
        Some(format!("says it belongs to stream {}", chunk.stream))
    } else if chunk.first != first {
        Some(format!(
            "starts at word {} and the words before it end at {first}",
            chunk.first
        ))
    } else if chunk.words != listed {
        Some(format!(
            "holds {} and the manifest says {listed}",
            plural(chunk.words, "word", "words")
        ))
    } else if chunk.file_bytes != size {
        Some(format!(
            "is {} and {} {size}",
            plural(chunk.file_bytes, "byte", "bytes"),
            plural(listed, "word takes", "words take")
        ))
    } else if n + 1 != entry.chunks.len() && listed != CHUNK_WORDS {
        Some(format!("is short and chunk {} follows it", n + 1))
    } else {
        None
    }
}

/// The coverage a light stream has: bit 2 alone.
const LIGHT_COVERAGE: u64 = 4;

/// Conditions 3 to 5 from what the walk found.
pub fn check_walk(
    report: &BuildReport,
    coverage: Option<CoverageBits>,
    light: bool,
    state: &str,
    stream_len: u64,
    fresh: bool,
) -> [Condition; 3] {
    let producer_gone = state == "producer_gone";
    let mut three = None;
    let mut four = None;
    let mut five = None;
    if let Some(error) = &report.error {
        let slot = match error.reason {
            Reason::BadStart | Reason::BadSelfIndex => &mut three,
            Reason::BadWord | Reason::CutRecord | Reason::BadBlob => &mut four,
            _ => &mut five,
        };
        let number = match error.reason {
            Reason::BadStart | Reason::BadSelfIndex => 3,
            Reason::BadWord | Reason::CutRecord | Reason::BadBlob => 4,
            _ => 5,
        };
        *slot = Some(Condition::from_error(number, error));
    }
    let walked = report.reached_end && report.error.is_none() && fresh;
    if three.is_none() {
        three = Some(match coverage {
            None if walked && producer_gone => Condition::fail(
                3,
                "the producer was killed before it stored its first word",
                Some((0, 0)),
            ),
            None if walked && state != "writing" => {
                Condition::fail(3, "the stream holds no stream_begin", Some((0, 0)))
            }
            None if stream_len == 0 => Condition::pending(3, "the stream holds no words yet"),
            None => Condition::pending(3, "the walk has not read stream_begin yet"),
            Some(_) if report.uncovered.is_some() => {
                let (word, reason) = report.uncovered.expect("checked");
                Condition::fail(
                    3,
                    format!(
                        "js_uncovered (reason {reason}) at word {word}: from there on the stream does not describe all the JavaScript that ran"
                    ),
                    Some((word, 0)),
                )
            }
            Some(_) if report.no_text.is_some() => {
                let (word, script, flags) = report.no_text.expect("checked");
                Condition::fail(
                    3,
                    format!(
                        "js_script for script {script} at word {word} has no source text (flags {flags:#x}): V8 had none, so the stream cannot show the JavaScript of that script"
                    ),
                    Some((word, 0)),
                )
            }
            Some(c) if light && c.bits != LIGHT_COVERAGE => Condition::fail(
                3,
                format!(
                    "coverage {:#x} of a light stream is not {LIGHT_COVERAGE:#x}: such a stream covers the outside inputs and nothing else",
                    c.bits
                ),
                Some((0, 0)),
            ),
            Some(c) if !light && (!c.javascript || !c.wasm) => Condition::fail(
                3,
                format!(
                    "coverage {:#x} lacks {}: the browser could run that unrecorded",
                    c.bits,
                    match (c.javascript, c.wasm) {
                        (false, false) => "JavaScript and Wasm",
                        (false, true) => "JavaScript",
                        _ => "Wasm",
                    }
                ),
                Some((0, 0)),
            ),
            Some(_)
                if state == "ended" && walked && report.ended.is_none() && report.cut.is_none() =>
            {
                Condition::fail(
                    3,
                    "the producer finished the stream and no stream_end stands in it",
                    Some((report.words_read, 0)),
                )
            }
            Some(_) if walked => Condition::pass(3),
            Some(_) => Condition::pending(3, "the walk has not reached the end yet"),
        });
    }
    if four.is_none() {
        four = Some(if let Some(cut) = report.cut {
            if producer_gone {
                Condition::pass(4)
            } else {
                Condition::fail(
                    4,
                    "the stream ends inside a record and its producer did not die",
                    Some((cut, 0)),
                )
            }
        } else if walked {
            Condition::pass(4)
        } else {
            Condition::pending(4, "the walk has not reached the end yet")
        });
    }
    if five.is_none() {
        let skipped = report.first_skipped.map(|(word, k, sub)| {
            let what = match sub {
                Some(sub) => format!(
                    "{} sub-kind {sub}",
                    super::words::kind_name(k)
                ),
                None => format!("record kind {k:#04x}"),
            };
            (
                word,
                format!(
                    "{what} is not understood by this reader ({}): this reader is older than the recording and the stream is not fully understood",
                    plural(report.skipped_records, "such record", "such records")
                ),
            )
        });
        // Values the recording did not keep are the verdict of the inputs
        // (`InputsVerdict`), not a fault of the control flow.
        five = Some(if let Some((word, message)) = skipped {
            Condition::fail(5, message, Some((word, 0)))
        } else if walked && report.drained {
            Condition::pass(5)
        } else if walked && report.cut.is_some() && producer_gone {
            // The last record was cut by the kill; every word before it was
            // consumed.
            Condition::pass(5)
        } else if walked {
            Condition::fail(
                5,
                "words or decisions are left after the decoder's last step",
                Some((report.words_read, 0)),
            )
        } else {
            Condition::pending(5, "the walk has not reached the end yet")
        });
    }
    let mut three = three.unwrap();
    if light {
        three.name = LIGHT_CONDITION_THREE;
    }
    [three, four.unwrap(), five.unwrap()]
}

/// Conditions 3 to 5 of a stream whose files hold `words` of the `listed` words
/// it had. The walk came to where the files stop and not to the end of the
/// stream, so only a failure on the way there stands: a record cut at that place
/// is the missing file's doing, which condition 2 names.
pub fn stopped_short(
    walk: [Condition; 3],
    cut: Option<u64>,
    words: u64,
    listed: u64,
) -> [Condition; 3] {
    walk.map(|condition| {
        let cut_there = condition.number == 4 && cut.is_some() && condition.word == cut;
        if condition.state == "fail" && !cut_there {
            return condition;
        }
        let message = format!(
            "the files hold {words} of {} of the stream, so its end was not read",
            plural(listed, "word", "words")
        );
        Condition::pending(condition.number, message)
    })
}

/// What the stream says of itself in its first record.
pub struct Opening {
    pub coverage: CoverageBits,
    pub light: bool,
}

/// Puts the five conditions together.
pub fn assemble(
    stream: u64,
    state: String,
    manifest_closed: bool,
    words: u64,
    conditions: Vec<Condition>,
    opening: Option<Opening>,
    report: Option<&BuildReport>,
) -> Verdict {
    let light = opening.as_ref().is_some_and(|o| o.light);
    let coverage = opening.map(|o| o.coverage);
    let failed = conditions
        .iter()
        .filter(|c| c.state == "fail")
        .min_by_key(|c| {
            // The first place in the stream; a failure with no place goes first.
            (c.word.unwrap_or(0), c.bits.unwrap_or(0), c.number)
        });
    let mut first_failure = failed.map(|c| Failure {
        condition: c.number,
        word: c.word,
        bits: c.bits,
        message: c.message.clone().unwrap_or_default(),
    });
    let passed = conditions.iter().all(|c| c.state == "pass");
    let whole = passed && !light;
    let walk_ok = conditions.iter().all(|c| c.number < 5 || c.state == "pass");
    let walk_failed = conditions
        .iter()
        .any(|c| c.number >= 4 && c.state == "fail");
    let inputs = inputs_verdict(
        report.map(|r| &r.inputs),
        coverage.as_ref(),
        walk_ok,
        walk_failed,
    );
    // The inputs are all a light stream holds, so one that is not held is a
    // failure of the stream and not a finding beside it.
    if light && first_failure.is_none() && inputs.state == "not_held" {
        first_failure = Some(Failure {
            condition: 3,
            word: inputs.first_mark.map(|(word, _)| word),
            bits: None,
            message: inputs.reasons.join("; "),
        });
    }
    Verdict {
        stream,
        verdict: if whole {
            "whole"
        } else if passed && light && inputs.held {
            "inputs_complete"
        } else if first_failure.is_some() {
            "not_whole"
        } else {
            "pending"
        },
        whole,
        ended_in_page_code: walk_ok
            && state == "producer_gone"
            && report.is_some_and(|r| r.inputs.open_crossings > 0),
        records: coverage.map(|_| {
            if light {
                "inputs_only"
            } else {
                "steps_and_inputs"
            }
        }),
        state,
        manifest_closed,
        words,
        conditions,
        first_failure,
        coverage,
        frames_left: report.map_or(0, |r| r.frames_left),
        cut_at: report.and_then(|r| r.cut),
        ended_at: report.and_then(|r| r.ended),
        unknown_records: report.map_or(0, |r| r.skipped_records),
        outside_inputs: report.map_or_else(InputSummary::default, |r| r.inputs),
        inputs,
    }
}
