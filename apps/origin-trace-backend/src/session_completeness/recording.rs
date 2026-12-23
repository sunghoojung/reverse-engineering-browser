//! A session started with `complete_recording` or `light_recording` is only
//! as good as its recording (protocol/capture-completeness-v1.md, "The complete
//! recording"). The recorder and `reb-recording-verify` decide that: the
//! launcher stores the verifier's JSON report beside the recording folder, and
//! this reads it, never the recording's streams. What is judged here is the
//! report, whether it is about this session, and whether it is still the
//! report of the recording that is on disk.
use super::{
    Cause, Certainty, Inputs,
    broker::{BrokerView, Ending},
    files::{self, Files, Record},
    listed, page_ended, plural, text,
};
use crate::{event_window::NamedGap, recording_stream::source::Manifest};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The launcher's names, beside the event store (scripts/live-session/preflight.sh).
pub const FOLDER: &str = "recording";
pub const REPORT_FILE: &str = "recording-verification.json";
const MANIFEST_FILE: &str = "manifest.json";
/// A running recorder holds this lock (`kRecorderLockName`).
const LOCK_FILE: &str = "recorder.lock";
const SCHEMA: &str = "reb-recording-verification-v1";
/// A report names every stream, and a manifest every chunk of every stream.
const REPORT_BYTES: u64 = 32 * 1024 * 1024;
const MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
/// Reasons and streams kept from a report; a cause says how many it left out.
const KEPT: usize = 64;

/// The gap events with which the browser says a renderer ran without a ring or
/// without a probe, so its page script was not recorded
/// (protocol/native-recording-stream-v1.md, "What says so when a thread or
/// process could not be recorded"). They are in the artifact category.
pub const GAP_CATEGORY: &str = "artifact";
pub const GAP_REASONS: [&str; 3] = [
    "recording_rings_unavailable",
    "recording_ring_limit_reached",
    "recording_process_without_probe",
];

/// What a verified recording says of the verifier's own limit.
pub const QUALIFIER: &str =
    "recording checked by conditions 1 to 4 of its contract, not by the decoder";

/// The same for a light recording, whose inputs the verifier judges too.
pub const LIGHT_QUALIFIER: &str = "recording checked by conditions 1 to 4 of its contract and for inputs marked as not kept, not by the decoder";

/// For the report of a verifier that did not look for those marks.
pub const UNMARKED_QUALIFIER: &str = "recording checked by conditions 1 to 4 of its contract, not by the decoder, so whether every input value was held is not in this verdict: list_recording_streams says it";

/// What the session was started to record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every step (`complete_recording`).
    Complete,
    /// The outside inputs alone (`light_recording`).
    Light,
}

/// A stream the report says is not whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotWhole {
    pub stream: u64,
    pub process_id: u64,
    pub thread_id: u64,
    pub thread_kind: u64,
    pub state: String,
    /// The first condition it fails, as the verifier words it, or what a
    /// light stream says it did not keep and where.
    pub failure: String,
    /// A light stream with nothing wrong with it and every input held: it is
    /// not whole because it holds no step, which is what was asked for.
    pub light_and_sound: bool,
}

/// What a well-formed report says, bounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verification {
    pub complete: bool,
    /// Nothing is missing and at least one stream is light: the outside
    /// inputs are recorded and the steps are not.
    pub inputs_only: bool,
    /// The verifier looked for inputs a light stream marks as not kept.
    /// Reports of an earlier verifier did not.
    pub inputs_checked: bool,
    /// Streams of which conditions 1 to 4 hold, a light one only if it also
    /// marks no input as not kept.
    pub sound_streams: u64,
    /// The session the recording's manifest names; None when it was not read.
    pub session_id: Option<String>,
    pub manifest_readable: bool,
    pub closed: bool,
    pub streams: u64,
    pub whole_streams: u64,
    pub words: u64,
    /// Why it is not complete, in words, in the order the verifier checks.
    pub reasons: Vec<String>,
    pub reasons_total: u64,
    pub not_whole: Vec<NotWhole>,
    /// The first streams whose process went away inside page code.
    pub ended_inside: Vec<page_ended::EndedInside>,
    /// The decoder did not run (condition 5 of the recording's contract).
    pub condition_5_checked: bool,
}

/// The verification report as it is on disk.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Report {
    #[default]
    Absent,
    /// A file that cannot be used, and why.
    Unreadable(String),
    /// JSON that is not what the verifier writes, each problem in words.
    Malformed(Vec<String>),
    Present(Box<Verification>),
}

/// The recording's manifest as far as the verdict compares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestFacts {
    pub session_id: String,
    pub streams: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum ManifestRead {
    #[default]
    Absent,
    Unreadable(String),
    Present(ManifestFacts),
}

/// What the session folder holds of the recording.
#[derive(Clone, Debug, Default)]
pub struct RecordingFiles {
    /// There is a `recording` entry in the session folder.
    pub folder: bool,
    pub manifest: ManifestRead,
    pub report: Report,
    pub report_modified: Option<SystemTime>,
    /// Some(true) while a recorder holds `recording/recorder.lock`.
    pub recorder_active: Option<bool>,
}

/// A file's identity for the one-entry caches below: size, modification time
/// and inode. A recording's manifest and report are written once and read at
/// every request, so they are parsed once.
type Key = (u64, i64, i64, u64);
type Slot<T> = Mutex<Option<(PathBuf, Key, T)>>;
static MANIFESTS: Slot<ManifestRead> = Mutex::new(None);
static REPORTS: Slot<Report> = Mutex::new(None);

fn key(metadata: &std::fs::Metadata) -> Key {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino(),
        )
    }
    #[cfg(not(unix))]
    {
        (metadata.len(), 0, 0, 0)
    }
}

fn cached<T: Clone>(slot: &Slot<T>, path: &Path, load: impl FnOnce() -> T) -> T {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return load();
    };
    if !metadata.is_file() {
        return load();
    }
    let identity = key(&metadata);
    let mut held = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((held_path, held_key, value)) = held.as_ref()
        && held_path == path
        && *held_key == identity
    {
        return value.clone();
    }
    let value = load();
    *held = Some((path.to_owned(), identity, value.clone()));
    value
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
}

fn read_manifest(path: &Path) -> ManifestRead {
    match files::read_regular(path, MANIFEST_BYTES) {
        Ok(None) => ManifestRead::Absent,
        Err(why) => ManifestRead::Unreadable(why),
        Ok(Some(bytes)) => match Manifest::parse(&bytes) {
            Ok(manifest) => ManifestRead::Present(ManifestFacts {
                session_id: manifest.session_id,
                streams: manifest.streams.len() as u64,
                modified: modified(path),
            }),
            Err(why) => ManifestRead::Unreadable(why),
        },
    }
}

fn read_report(path: &Path) -> Report {
    match files::read_regular(path, REPORT_BYTES) {
        Ok(None) => Report::Absent,
        Err(why) => Report::Unreadable(why),
        Ok(Some(bytes)) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => Report::parse(&value),
            Err(_) => Report::Unreadable("it is not valid JSON".to_owned()),
        },
    }
}

/// The recording and its report in the session folder `directory`.
pub fn read(directory: &Path) -> RecordingFiles {
    let folder = directory.join(FOLDER);
    let report = directory.join(REPORT_FILE);
    let manifest = folder.join(MANIFEST_FILE);
    RecordingFiles {
        folder: std::fs::symlink_metadata(&folder).is_ok(),
        manifest: cached(&MANIFESTS, &manifest, || read_manifest(&manifest)),
        report: cached(&REPORTS, &report, || read_report(&report)),
        report_modified: modified(&report),
        recorder_active: files::writer_active(&folder.join(LOCK_FILE)),
    }
}

/// Whether the session had a recording with a manifest: the verifier's report
/// read one, and only a capture clear takes a recording away, which its
/// journal says. A recording or a manifest that is not there now was lost.
pub fn was_recorded(directory: &Path) -> bool {
    let report = directory.join(REPORT_FILE);
    let Some(written) = modified(&report) else {
        return false;
    };
    match cached(&REPORTS, &report, || read_report(&report)) {
        Report::Present(report) if report.manifest_readable => {}
        _ => return false,
    }
    if files::writer_active(&directory.join(FOLDER).join(LOCK_FILE)) == Some(true) {
        return false;
    }
    let cleared_since = std::fs::read_dir(directory).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .ends_with(files::CLEAR_JOURNAL_SUFFIX)
                && modified(&entry.path()).is_none_or(|cleared| cleared >= written)
        })
    });
    !cleared_since
}

fn whole_number(value: &Value, name: &str, problems: &mut Vec<String>) -> u64 {
    value[name].as_u64().unwrap_or_else(|| {
        problems.push(format!("{name} is not a whole number"));
        0
    })
}

fn flag(value: &Value, name: &str, problems: &mut Vec<String>) -> bool {
    value[name].as_bool().unwrap_or_else(|| {
        problems.push(format!("{name} is not true or false"));
        false
    })
}

fn sentences(value: &Value, name: &str, problems: &mut Vec<String>) -> Vec<String> {
    let Some(list) = value[name].as_array() else {
        problems.push(format!("{name} is not a list"));
        return Vec::new();
    };
    let mut found = Vec::with_capacity(list.len().min(KEPT));
    let mut bad = false;
    for entry in list {
        match entry.as_str() {
            Some(text) => found.push(text.to_owned()),
            None => bad = true,
        }
    }
    if bad {
        problems.push(format!("{name} holds an entry that is not text"));
    }
    found
}

impl Report {
    /// The report `value` is, or why it is not one the verifier writes. A
    /// report that lacks a field, holds one of the wrong type, or says it is
    /// complete while its own parts say otherwise is not read for its numbers:
    /// a missing count is never zero.
    pub fn parse(value: &Value) -> Self {
        if !value.is_object() {
            return Self::Malformed(vec!["it is not one JSON object".to_owned()]);
        }
        let mut problems = Vec::new();
        if value["schema"] != SCHEMA {
            problems.push(format!("its schema is not {SCHEMA}"));
        }
        let complete = flag(value, "complete", &mut problems);
        let manifest_readable = flag(value, "manifest_readable", &mut problems);
        let condition_5_checked = flag(value, "condition_5_checked", &mut problems);
        let browser = sentences(value, "browser_reasons", &mut problems);
        let mut reasons = browser.clone();
        let mut verification = Verification {
            complete,
            inputs_only: false,
            inputs_checked: false,
            sound_streams: 0,
            session_id: None,
            manifest_readable,
            closed: false,
            streams: 0,
            whole_streams: 0,
            words: 0,
            reasons: Vec::new(),
            reasons_total: 0,
            not_whole: Vec::new(),
            ended_inside: Vec::new(),
            condition_5_checked,
        };
        // Reports written before light recording have none of its fields.
        let inputs_only = match &value["inputs_only"] {
            Value::Null => false,
            _ => flag(value, "inputs_only", &mut problems),
        };
        verification.inputs_checked = match &value["inputs_checked"] {
            Value::Null => false,
            _ => flag(value, "inputs_checked", &mut problems),
        };
        let mut derived = manifest_readable && browser.is_empty();
        let mut derived_inputs_only = false;
        if value["manifest_readable"] == false {
            match value["manifest_error"].as_str() {
                Some(error) => reasons.push(format!(
                    "the manifest cannot be read ({error}), so nothing in the recording can be said to be whole"
                )),
                None => problems.push("manifest_error is not text".to_owned()),
            }
        } else if manifest_readable {
            verification.closed = flag(value, "closed", &mut problems);
            verification.words = whole_number(value, "words", &mut problems);
            match value["session_id"].as_str() {
                Some(id) if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) => {
                    verification.session_id = Some(id.to_owned());
                }
                _ => problems.push("session_id is not a decimal string".to_owned()),
            }
            if !verification.closed {
                reasons.push(
                    "the manifest is not closed, so the recorder had not stored every stream"
                        .to_owned(),
                );
            }
            let incomplete = sentences(value, "incomplete", &mut problems);
            let unlisted = sentences(value, "unlisted_streams", &mut problems);
            derived =
                derived && verification.closed && incomplete.is_empty() && unlisted.is_empty();
            reasons.extend(incomplete);
            reasons.extend(
                unlisted
                    .iter()
                    .map(|name| format!("the folder of stream {name} is not in the manifest")),
            );
            streams(value, &mut verification, &mut problems);
            if verification.streams == 0 {
                reasons.push(
                    "it holds no stream, so nothing was recorded; the browser may not have reached the recorder"
                        .to_owned(),
                );
            }
            let nothing_missing = derived && verification.streams > 0;
            derived = nothing_missing && verification.whole_streams == verification.streams;
            derived_inputs_only =
                nothing_missing && !derived && verification.sound_streams == verification.streams;
        }
        if problems.is_empty() && complete != derived {
            problems.push("complete disagrees with the rest of the report".to_owned());
        }
        if problems.is_empty() && inputs_only != derived_inputs_only {
            problems.push("inputs_only disagrees with the rest of the report".to_owned());
        }
        verification.inputs_only = inputs_only;
        if !problems.is_empty() {
            return Self::Malformed(problems);
        }
        verification.reasons_total = reasons.len() as u64;
        reasons.truncate(KEPT);
        verification.reasons = reasons;
        Self::Present(Box::new(verification))
    }
}

/// The report's streams: how many, how many are whole, and the first that are
/// not, with the first condition each fails.
fn streams(value: &Value, verification: &mut Verification, problems: &mut Vec<String>) {
    let Some(list) = value["streams"].as_array() else {
        problems.push("streams is not a list".to_owned());
        return;
    };
    let (mut whole, mut sound, mut lights) = (0u64, 0u64, 0u64);
    let mut malformed = false;
    for entry in list {
        let mut own = Vec::new();
        let stream = whole_number(entry, "stream", &mut own);
        let process_id = whole_number(entry, "process_id", &mut own);
        let thread_id = whole_number(entry, "thread_id", &mut own);
        let thread_kind = whole_number(entry, "thread_kind", &mut own);
        let _ = whole_number(entry, "words", &mut own);
        let _ = whole_number(entry, "records", &mut own);
        let is_whole = flag(entry, "whole", &mut own);
        let light = match &entry["light"] {
            Value::Null => false,
            _ => flag(entry, "light", &mut own),
        };
        let failures = sentences(entry, "failures", &mut own);
        // What a light stream did not keep; a stream of steps is not judged
        // by it.
        let not_held = if verification.inputs_checked {
            not_held(entry, &mut own)
        } else {
            Vec::new()
        };
        let held = !light || not_held.is_empty();
        page_ended::note(entry, &mut verification.ended_inside, &mut own);
        let state = entry["state"].as_str().map(str::to_owned);
        if state.is_none() {
            own.push("state is not text".to_owned());
        }
        let conditions = entry["conditions"]
            .as_array()
            .and_then(|list| list.iter().map(Value::as_bool).collect::<Option<Vec<_>>>())
            .filter(|list| list.len() == 4)
            .map(|held| held.iter().all(|one| *one));
        match conditions {
            None => own.push("conditions is not four true or false".to_owned()),
            Some(all) if is_whole != (all && !light) => {
                own.push("whole disagrees with its conditions".to_owned());
            }
            Some(_) => {}
        }
        if !own.is_empty() {
            malformed = true;
            continue;
        }
        let all_hold = conditions == Some(true);
        lights += u64::from(light);
        sound += u64::from(all_hold && held);
        if is_whole {
            whole += 1;
            continue;
        }
        let light_and_sound = light && all_hold && held;
        let entry = NotWhole {
            stream,
            process_id,
            thread_id,
            thread_kind,
            state: state.unwrap_or_default(),
            failure: if light_and_sound {
                "it is a light stream, which holds no step".to_owned()
            } else if light && all_hold {
                format!("it did not keep every input: {}", not_held.join(", "))
            } else {
                failures.into_iter().next().unwrap_or_default()
            },
            light_and_sound,
        };
        if verification.not_whole.len() < KEPT {
            verification.not_whole.push(entry);
        } else if !light_and_sound {
            // A stream with something wrong is named before a sound light one.
            if let Some(place) = verification
                .not_whole
                .iter_mut()
                .find(|kept| kept.light_and_sound)
            {
                *place = entry;
            }
        }
    }
    if malformed {
        problems.push("a stream entry is not one the verifier writes".to_owned());
    }
    verification.streams = list.len() as u64;
    verification.whole_streams = whole;
    verification.sound_streams = sound;
    let said = value["light_streams"].as_u64();
    if !malformed && (lights > 0 || said.is_some()) && said != Some(lights) {
        problems.push("light_streams disagrees with the streams".to_owned());
    }
    if value["whole_streams"].as_u64() != Some(whole) && !malformed {
        problems.push("whole_streams disagrees with the streams".to_owned());
    }
}

/// What one stream says it did not keep, each in words with its place.
fn not_held(entry: &Value, problems: &mut Vec<String>) -> Vec<String> {
    let Some(list) = entry["not_held"].as_array() else {
        problems.push("not_held is not a list".to_owned());
        return Vec::new();
    };
    list.iter()
        .map(|mark| {
            let (what, record) = (mark["what"].as_str(), mark["record"].as_str());
            if what.is_none() || record.is_none() {
                problems.push("a not_held entry names no text".to_owned());
            }
            format!(
                "{} {} in {}, first at word {}",
                whole_number(mark, "count", problems),
                what.unwrap_or_default(),
                record.unwrap_or_default(),
                whole_number(mark, "first_word", problems)
            )
        })
        .collect()
}

pub(super) fn thread_kind(kind: u64) -> &'static str {
    match kind {
        1 => "main thread",
        2 => "dedicated worker",
        3 => "shared worker",
        4 => "service worker",
        5 => "worklet",
        6 => "audio worklet",
        _ => "unknown thread",
    }
}

/// The `complete_recording` the configuration records, when it records one.
fn complete_recording(files: &Files) -> Option<bool> {
    match &files.configuration {
        Record::Present(configuration) => configuration["complete_recording"].as_bool(),
        _ => None,
    }
}

/// What the configuration says the session was started to record, if anything.
pub fn mode(files: &Files) -> Option<Mode> {
    if complete_recording(files) == Some(true) {
        return Some(Mode::Complete);
    }
    match &files.configuration {
        Record::Present(configuration) if configuration["light_recording"] == true => {
            Some(Mode::Light)
        }
        _ => None,
    }
}

/// A gap event that names a renderer the recording could not hold.
pub fn is_recording_gap(gap: &NamedGap) -> bool {
    gap.category == GAP_CATEGORY && GAP_REASONS.contains(&gap.reason.as_str())
}

/// The report's account of the session, from the broker's stop record and the
/// manifest: the first identity that differs from the report's, if any.
fn other_session(files: &Files, report: &Verification) -> Option<Cause> {
    let ours = report.session_id.as_deref()?;
    let broker = match &files.broker_stop {
        Record::Present(record) if record["mode"] == "socket" => record["session_id"].as_str(),
        _ => None,
    };
    let manifest = match &files.recording.manifest {
        ManifestRead::Present(facts) => Some(facts.session_id.as_str()),
        _ => None,
    };
    let (who, theirs) = [
        ("the broker's stop record", broker),
        ("the recording's manifest", manifest),
    ]
    .into_iter()
    .find_map(|(who, theirs)| theirs.filter(|id| *id != ours).map(|id| (who, id)))?;
    Some(
        Cause::new(
            "recording_of_another_session",
            Certainty::Unproven,
            format!(
                "The recording's verification report is for session {ours} and {who} is for session {theirs}, so the report does not describe this session's recording and nothing is judged from it."
            ),
        )
        .with("report_session_id", json!(ours))
        .with("other_session_id", json!(theirs)),
    )
}

/// Whether the report is still about the recording on disk: it was written
/// after the manifest, read a manifest of the same number of streams, and read
/// one at all exactly when the folder holds one.
fn stale(files: &Files, report: &Verification) -> Option<Cause> {
    let recording = &files.recording;
    let why = match &recording.manifest {
        ManifestRead::Present(facts) => {
            if !report.manifest_readable {
                "the report could not read a manifest and the folder holds one now".to_owned()
            } else if report.streams != facts.streams {
                format!(
                    "the report counts {} but the manifest lists {}",
                    plural(report.streams, "stream", "streams"),
                    plural(facts.streams, "stream", "streams")
                )
            } else if let (Some(written), Some(replaced)) =
                (recording.report_modified, facts.modified)
                && written < replaced
            {
                "the report is older than the manifest".to_owned()
            } else {
                return None;
            }
        }
        ManifestRead::Absent | ManifestRead::Unreadable(_) if report.manifest_readable => {
            "the report read a manifest that the folder does not hold or cannot be read now"
                .to_owned()
        }
        _ => return None,
    };
    Some(Cause::new(
        "recording_report_stale",
        Certainty::Unproven,
        format!(
            "The recording's verification report is not the report of the recording on disk ({why}), so nothing is judged from it. The launcher writes the report once, after the recorder has closed the recording."
        ),
    ))
}

/// The streams that are not what the mode asked for: not whole in a complete
/// recording, not sound in a light one.
fn short_streams(report: &Verification, mode: Mode) -> u64 {
    report.streams.saturating_sub(match mode {
        Mode::Complete => report.whole_streams,
        Mode::Light => report.sound_streams,
    })
}

fn bad_streams(report: &Verification, mode: Mode) -> impl Iterator<Item = &NotWhole> {
    report
        .not_whole
        .iter()
        .filter(move |stream| mode == Mode::Complete || !stream.light_and_sound)
}

/// The report's reasons and counts in words.
fn account(report: &Verification, mode: Mode) -> String {
    let mut parts = report.reasons.clone();
    let short = short_streams(report, mode);
    if short > 0 {
        let first = bad_streams(report, mode).next().map(|stream| {
            format!(
                " (first: stream {}, {} of process {}, {}{}{})",
                stream.stream,
                thread_kind(stream.thread_kind),
                stream.process_id,
                stream.state,
                if stream.failure.is_empty() { "" } else { ": " },
                stream.failure
            )
        });
        parts.push(format!(
            "{} of {} streams {}{}",
            short,
            report.streams,
            match mode {
                Mode::Complete => "are not whole",
                Mode::Light => "are not sound with every input held",
            },
            first.unwrap_or_default()
        ));
    }
    parts.join("; ")
}

/// The gap events the browser wrote about the recording, with their counts.
fn gap_events<'a>(inputs: &Inputs<'a>) -> Vec<(&'a str, u64)> {
    if inputs.index.behind() {
        return Vec::new();
    }
    inputs
        .totals
        .named_gaps
        .iter()
        .filter(|gap| is_recording_gap(gap))
        .map(|gap| (gap.reason.as_str(), gap.count))
        .collect()
}

/// The renderer processes the browser counted as left out on purpose: the
/// browser's own pages, which run no code of the target and get no ring.
fn excluded_renderers(inputs: &Inputs<'_>) -> u64 {
    if inputs.index.behind() {
        return 0;
    }
    inputs
        .exclusion_records
        .values()
        .flatten()
        .filter(|record| record.class == "webui_renderer")
        .fold(0u64, |sum, record| sum.saturating_add(record.count))
}

/// The loss of page execution the recording suffered, from the two places
/// that say so: the verifier's report, when it was judged and says the
/// recording is not complete, and the browser's gap events. One cause lists
/// both, so a renderer that is named by each is one loss told twice.
fn lost(judged: Option<&Verification>, events: &[(&str, u64)], mode: Mode) -> Cause {
    let report = judged.filter(|report| !met(report, mode));
    let mut parts = Vec::new();
    if let Some(report) = report {
        parts.push(format!("the verifier reports: {}", account(report, mode)));
    }
    let named: u64 = events.iter().map(|(_, count)| *count).sum();
    if named > 0 {
        parts.push(format!(
            "the browser reported {} that a renderer ran without a ring or a probe ({})",
            plural(named, "gap event", "gap events"),
            events
                .iter()
                .map(|(reason, count)| format!("{reason} {count}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut cause = Cause::new(
        "recording_incomplete",
        Certainty::Loss,
        format!(
            "The {}: {}. Nothing a missing renderer or stream {} is in it.",
            match mode {
                Mode::Complete => "complete recording lost page execution",
                Mode::Light => "light recording lost outside inputs",
            },
            parts.join("; "),
            match mode {
                Mode::Complete => "ran",
                Mode::Light => "received",
            }
        ),
    )
    .with(
        "events",
        json!(
            events
                .iter()
                .map(|(reason, count)| json!({"reason": reason, "count": text(*count)}))
                .collect::<Vec<_>>()
        ),
    );
    let Some(report) = report else {
        return cause.count(named);
    };
    let (reasons, omitted) = listed(report.reasons.iter().map(|reason| json!(reason)).collect());
    let (streams, streams_omitted) = listed(
        bad_streams(report, mode)
            .map(|stream| {
                json!({"stream": text(stream.stream), "process_id": text(stream.process_id),
                    "thread_id": text(stream.thread_id),
                    "thread_kind": thread_kind(stream.thread_kind), "state": stream.state,
                    "failure": stream.failure})
            })
            .collect(),
    );
    let hidden = report
        .reasons_total
        .saturating_sub(report.reasons.len() as u64);
    cause = cause
        .count(short_streams(report, mode).max(report.reasons_total))
        .with("reasons", reasons)
        .with("reasons_omitted", json!(text(omitted + hidden)))
        .with("streams_not_whole", streams)
        .with("streams_not_whole_omitted", json!(text(streams_omitted)))
        .with("streams", json!(text(report.streams)))
        .with("whole_streams", json!(text(report.whole_streams)));
    cause
}

/// Whether the report says the recording is all its mode can be.
fn met(report: &Verification, mode: Mode) -> bool {
    match mode {
        Mode::Complete => report.complete,
        Mode::Light => report.inputs_only,
    }
}

/// What the recording adds to the verdict, and the answer's `recording` part.
/// The qualifier is the one a verdict that holds carries because the report
/// does not say the decoder ran.
pub(super) fn assess(
    inputs: &Inputs<'_>,
    broker: &BrokerView,
    causes: &mut Vec<Cause>,
) -> (Value, Option<&'static str>) {
    let files = inputs.files;
    let recording = &files.recording;
    let said = complete_recording(files);
    let Some(mode) = mode(files) else {
        // A configuration that is missing or unreadable is its own cause.
        let readable = matches!(files.configuration, Record::Present(_));
        if readable && (recording.folder || recording.report != Report::Absent) {
            causes.push(Cause::new(
                "configuration_contradicts_store",
                Certainty::Unproven,
                format!(
                    "The capture configuration {}, but the session folder holds a recording folder or its verification report. One of them does not describe this session, so neither is taken as its recording.",
                    if said.is_some() {
                        "says the session was not a complete recording"
                    } else {
                        "does not say whether the session was a complete recording"
                    }
                ),
            ));
        }
        return (json!({"complete_recording": said}), None);
    };
    let events = gap_events(inputs);
    let live = broker.ending == Ending::Live || recording.recorder_active == Some(true);
    let mut state = "judged";
    let mut judged: Option<&Verification> = None;
    if live {
        state = "not_judged_yet";
        causes.push(Cause::new(
            "recording_not_judged_yet",
            Certainty::Unproven,
            "The recording is not judged yet: the session or its recorder is still running, and the launcher verifies the recording only after both have stopped. Nothing can be shown complete until its report exists.",
        ));
    } else {
        match &recording.report {
            Report::Absent => {
                state = "report_missing";
                causes.push(Cause::new(
                    "recording_report_missing",
                    Certainty::Unproven,
                    "The session has no recording verification report, so the recording is not judged. The launcher writes it when the session ends, after it has stopped the recorder: it may still be checking the files, it stops after 15 minutes, it may have been killed, or the session ended before a recorder was ready.",
                ));
            }
            Report::Unreadable(why) => {
                state = "report_unreadable";
                causes.push(Cause::new(
                    "recording_report_unreadable",
                    Certainty::Unproven,
                    format!("The recording's verification report cannot be used: {why}, so the recording is not judged."),
                ));
            }
            Report::Malformed(problems) => {
                state = "report_unreadable";
                causes.push(
                    Cause::new(
                        "recording_report_unreadable",
                        Certainty::Unproven,
                        format!(
                            "The recording's verification report is not one the verifier writes ({}), so none of its numbers is read and the recording is not judged.",
                            problems.join("; ")
                        ),
                    )
                    .with("problems", json!(problems)),
                );
            }
            Report::Present(report) => {
                if let Some(cause) = other_session(files, report) {
                    state = "of_another_session";
                    causes.push(cause);
                } else if let Some(cause) = stale(files, report) {
                    state = "report_stale";
                    causes.push(cause);
                } else {
                    judged = Some(report);
                }
            }
        }
    }
    // Whole streams where light ones were asked for: more than was asked, and
    // still not the recording the configuration describes.
    let holds_steps =
        |report: &Verification| report.complete || (report.inputs_only && report.whole_streams > 0);
    if mode == Mode::Light && judged.is_some_and(holds_steps) {
        judged = None;
        state = "of_another_mode";
        causes.push(Cause::new(
            "configuration_contradicts_store",
            Certainty::Unproven,
            "The capture configuration says the session was a light recording, but the streams of its recording hold steps. One of them does not describe this session, so nothing is judged from the recording.",
        ));
    }
    if judged.is_some_and(|report| !met(report, mode)) || !events.is_empty() {
        causes.push(lost(judged, &events, mode));
    }
    // Named whatever else is wrong, because it is what the mode leaves out, but
    // never of a recording that was just found to hold steps.
    if mode == Mode::Light && state != "of_another_mode" {
        causes.push(Cause::new(
            "recording_steps_not_recorded",
            Certainty::Exclusion,
            format!(
                "The session was started as a light recording: it stores what came in from outside the pages' code and not the steps that code took. Replaying it (tools/replay-recording.py) is the way to get the steps. This is a named exclusion, not a loss.{}",
                match judged {
                    Some(report) if !report.inputs_checked =>
                        " Whether every input was held is not judged here; see list_recording_streams.",
                    _ => "",
                }
            ),
        ));
    }
    let renderers = excluded_renderers(inputs);
    if renderers > 0 {
        causes.push(
            Cause::new(
                "recording_renderers_excluded",
                Certainty::Exclusion,
                format!(
                    "{} no recording stream, on purpose: {} the browser's own pages and no code of the target. The browser counted each one. This is a named exclusion, not a loss.",
                    plural(renderers, "renderer process has", "renderer processes have"),
                    if renderers == 1 { "it runs" } else { "they run" }
                ),
            )
            .count(renderers),
        );
    }
    causes.extend(judged.and_then(|report| page_ended::cause(inputs, &report.ended_inside)));
    let mut answer = json!({
        "complete_recording": mode == Mode::Complete,
        "state": state,
        "complete": judged.map(|report| report.complete),
        "gap_events": events.iter()
            .map(|(reason, count)| json!({"reason": reason, "count": text(*count)}))
            .collect::<Vec<_>>(),
        "excluded_renderers": text(renderers),
    });
    if mode == Mode::Light {
        answer["light_recording"] = json!(true);
        answer["inputs_only"] = json!(judged.map(|report| report.inputs_only));
        answer["inputs_checked"] = json!(judged.map(|report| report.inputs_checked));
    }
    if let Some(report) = judged {
        answer["streams"] = json!(text(report.streams));
        answer["whole_streams"] = json!(text(report.whole_streams));
        answer["words"] = json!(text(report.words));
        answer["conditions_checked"] = json!(if report.condition_5_checked {
            "1 to 5"
        } else {
            "1 to 4"
        });
        answer["verdict_rests_on"] = json!(if report.condition_5_checked {
            "conditions 1 to 5 of each stream, in the verifier's report"
        } else {
            "conditions 1 to 4 (the verifier); list_recording_streams also checks condition 5, the decoder"
        });
    }
    let qualifier = judged
        .filter(|report| met(report, mode) && !report.condition_5_checked)
        .map(|report| match mode {
            Mode::Complete => QUALIFIER,
            Mode::Light if report.inputs_checked => LIGHT_QUALIFIER,
            Mode::Light => UNMARKED_QUALIFIER,
        });
    (answer, qualifier)
}

/// The report as `sources` shows every record the verdict reads.
pub(super) fn source(report: &Report) -> Value {
    match report {
        Report::Absent => json!({"state": "absent"}),
        Report::Unreadable(why) => json!({"state": "unreadable", "reason": why}),
        Report::Malformed(problems) => {
            json!({"state": "unreadable", "reason": problems.join("; ")})
        }
        Report::Present(_) => json!({"state": "present"}),
    }
}
