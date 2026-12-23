//! A session started with `complete_recording` is judged by its recording:
//! the verifier's report, whether it is about this session and this recording,
//! and the gap events the browser wrote about renderers it could not record.
//! The reports in the first half are written the way `reb-recording-verify`
//! writes them; the last test gives the real program real recordings
//! (`REB_RECORDING_VERIFY`, which `make check` sets).
use super::*;
use crate::{
    recording_stream::tests::{
        files::{Disk, StreamSpec},
        light::light_words,
        reader::looped,
    },
    session_completeness::recording::{
        self, LIGHT_QUALIFIER, ManifestFacts, ManifestRead, QUALIFIER, RecordingFiles, Report,
        UNMARKED_QUALIFIER,
    },
};
use std::{
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

pub(super) fn stream(number: u64, whole: bool) -> Value {
    json!({"stream": number, "process_id": 500 + number, "thread_id": 7, "thread_kind": 1,
        "state": if whole { "ended" } else { "gave_up" }, "words": 100, "records": 12,
        "whole": whole, "conditions": [whole, true, true, true],
        "failures": if whole { vec![] } else {
            vec!["condition 1: the producer discarded 40 words after it gave up".to_owned()] }})
}

/// The report of a recording of these streams, in the shape the verifier writes.
pub(super) fn report_of(streams: Vec<Value>) -> Value {
    let whole = streams
        .iter()
        .filter(|stream| stream["whole"] == true)
        .count();
    json!({"schema": "reb-recording-verification-v1", "directory": "/session/recording",
        "browser_reasons": [], "manifest_readable": true, "closed": true, "session_id": "7",
        "words": 100 * streams.len(), "incomplete": [], "unlisted_streams": [],
        "whole_streams": whole, "condition_5_checked": false,
        "complete": !streams.is_empty() && whole == streams.len(), "streams": streams})
}

/// The same report with one thing wrong that makes it not complete.
fn broken(streams: Vec<Value>, change: impl FnOnce(&mut Value)) -> Value {
    let mut report = report_of(streams);
    change(&mut report);
    report["complete"] = json!(false);
    report
}

/// A session of a complete recording whose files say `report`: the broker and
/// the manifest are of session 7, the manifest was written at second 10 and
/// the report at second 20.
pub(super) fn recorded(report: &Value) -> Case {
    let mut case = Case::complete();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["complete_recording"] = json!(true);
        configuration
    });
    case.files.recording = RecordingFiles {
        folder: true,
        manifest: ManifestRead::Present(ManifestFacts {
            session_id: "7".to_owned(),
            streams: report["streams"].as_array().map_or(0, Vec::len) as u64,
            modified: Some(at(10)),
        }),
        report: Report::parse(report),
        report_modified: Some(at(20)),
        recorder_active: Some(false),
    };
    case
}

fn whole_recording() -> Case {
    recorded(&report_of(vec![stream(1, true), stream(2, true)]))
}

fn gap(category: &str, reason: &str, count: u64) -> NamedGap {
    NamedGap {
        category: category.to_owned(),
        reason: reason.to_owned(),
        count,
    }
}

fn losses(verdict: &Value) -> Vec<String> {
    codes(verdict, "loss")
}

#[test]
fn a_recording_the_verifier_reports_complete_adds_no_cause() {
    let verdict = whole_recording().verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert!(
        verdict["causes"].as_array().unwrap().is_empty(),
        "{verdict:#}"
    );
    // The verifier did not run the decoder (condition 5), and says so beside the word.
    assert_eq!(verdict["qualifier"], QUALIFIER);
    let recording = &verdict["recording"];
    assert_eq!(recording["state"], "judged");
    assert_eq!(recording["complete"], true);
    assert_eq!(recording["streams"], "2");
    assert_eq!(recording["whole_streams"], "2");
    assert_eq!(recording["conditions_checked"], "1 to 4");
    assert_eq!(verdict["sources"]["recording_report"]["state"], "present");
}

#[test]
fn a_report_that_says_not_complete_is_a_loss_in_words_with_its_counts() {
    let verdict = recorded(&report_of(vec![
        stream(1, true),
        stream(2, false),
        stream(3, false),
    ]))
    .verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(losses(&verdict), ["recording_incomplete"]);
    let found = cause(&verdict, "recording_incomplete");
    let message = found["message"].as_str().unwrap();
    for word in [
        "2 of 3 streams are not whole",
        "stream 2",
        "main thread of process 502",
        "discarded 40 words",
    ] {
        assert!(message.contains(word), "{word} is not in {message}");
    }
    assert_eq!(found["streams"], "3");
    assert_eq!(found["whole_streams"], "1");
    assert_eq!(found["count"], "2");
    assert_eq!(found["streams_not_whole"][1]["stream"], "3");
    assert!(verdict["qualifier"].is_null());
    assert_eq!(verdict["recording"]["complete"], false);
}

#[test]
fn every_reason_the_verifier_gives_for_an_incomplete_recording_is_in_the_cause() {
    let reasons: [(&str, Value); 4] = [
        (
            "could not tell the recorder about 2",
            broken(vec![stream(1, true)], |report| {
                report["browser_reasons"] = json!([
                    "the browser could not tell the recorder about 2 page process(es), so they may run without a ring"
                ]);
            }),
        ),
        (
            "manifest is not closed",
            broken(vec![stream(1, true)], |report| {
                report["closed"] = json!(false)
            }),
        ),
        (
            "a renderer ended with rings of which no thread claimed one",
            broken(vec![stream(1, true)], |report| {
                report["incomplete"] =
                    json!(["a renderer ended with rings of which no thread claimed one"]);
            }),
        ),
        (
            "stream 9 is not in the manifest",
            broken(vec![stream(1, true)], |report| {
                report["unlisted_streams"] = json!(["9"]);
            }),
        ),
    ];
    for (word, report) in reasons {
        let verdict = recorded(&report).verdict();
        assert_eq!(
            losses(&verdict),
            ["recording_incomplete"],
            "{word}: {verdict:#}"
        );
        let found = cause(&verdict, "recording_incomplete");
        let message = found["message"].as_str().unwrap().to_owned();
        assert!(message.contains(word), "{word} is not in {message}");
        // Every stream is whole, so the one reason is what the count says.
        assert_eq!(found["count"], "1", "{word}");
        assert!(verdict["qualifier"].is_null());
    }
}

#[test]
fn a_recording_with_no_stream_and_a_manifest_nobody_can_read_are_losses() {
    let verdict = recorded(&report_of(Vec::new())).verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let message = cause(&verdict, "recording_incomplete")["message"]
        .as_str()
        .unwrap();
    assert!(
        message.contains("holds no stream, so nothing was recorded"),
        "{message}"
    );
    // The recorder never wrote a manifest the verifier could read.
    let mut report = report_of(Vec::new());
    report["manifest_readable"] = json!(false);
    report["manifest_error"] = json!("manifest.json is not JSON: EOF");
    for key in [
        "closed",
        "session_id",
        "words",
        "incomplete",
        "unlisted_streams",
        "streams",
        "whole_streams",
    ] {
        report.as_object_mut().unwrap().remove(key);
    }
    report["complete"] = json!(false);
    let mut case = recorded(&report);
    case.files.recording.manifest =
        ManifestRead::Unreadable("manifest.json is not JSON: EOF".to_owned());
    let verdict = case.verdict();
    assert_eq!(losses(&verdict), ["recording_incomplete"], "{verdict:#}");
    let message = cause(&verdict, "recording_incomplete")["message"]
        .as_str()
        .unwrap();
    assert!(message.contains("manifest cannot be read"), "{message}");
}

/// What can be wrong with the report itself, and what is then said instead of
/// a verdict on the recording: never a loss, and never complete.
fn unproven(case: &Case, code: &str) -> Value {
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven", "{code}: {verdict:#}");
    assert_eq!(certainty(&verdict, code), "unproven", "{code}");
    assert!(
        !has(&verdict, "recording_incomplete"),
        "{code}: {verdict:#}"
    );
    assert!(verdict["qualifier"].is_null());
    assert_eq!(verdict["recording"]["complete"], Value::Null);
    verdict
}

fn certainty<'a>(verdict: &'a Value, code: &str) -> &'a str {
    cause(verdict, code)["certainty"].as_str().unwrap()
}

#[test]
fn a_report_that_is_missing_or_unreadable_leaves_the_recording_unproven() {
    let mut case = whole_recording();
    case.files.recording.report = Report::Absent;
    let verdict = unproven(&case, "recording_report_missing");
    assert_eq!(verdict["recording"]["state"], "report_missing");
    assert_eq!(verdict["sources"]["recording_report"]["state"], "absent");
    // A verifier killed while it wrote.
    case.files.recording.report = Report::Unreadable("it is not valid JSON".to_owned());
    let verdict = unproven(&case, "recording_report_unreadable");
    assert_eq!(
        verdict["sources"]["recording_report"]["state"],
        "unreadable"
    );
    // A report that is not what the verifier writes is read for none of its numbers.
    let mut cases = Vec::new();
    let mut wrong_schema = report_of(vec![stream(1, true)]);
    wrong_schema["schema"] = json!("reb-recording-verification-v2");
    cases.push(("schema", wrong_schema));
    let mut no_closed = report_of(vec![stream(1, true)]);
    no_closed.as_object_mut().unwrap().remove("closed");
    cases.push(("closed", no_closed));
    let mut claims_complete = report_of(vec![stream(1, true), stream(2, false)]);
    claims_complete["complete"] = json!(true);
    cases.push(("complete disagrees", claims_complete));
    let mut whole_count = report_of(vec![stream(1, true), stream(2, true)]);
    whole_count["whole_streams"] = json!(1);
    cases.push(("whole_streams", whole_count));
    let mut stream_lies = report_of(vec![stream(1, true)]);
    stream_lies["streams"][0]["conditions"] = json!([true, true, false, true]);
    cases.push(("stream conditions", stream_lies));
    cases.push(("not an object", json!([1, 2])));
    for (name, report) in cases {
        let mut case = whole_recording();
        case.files.recording.report = Report::parse(&report);
        let verdict = unproven(&case, "recording_report_unreadable");
        assert_eq!(verdict["recording"]["state"], "report_unreadable", "{name}");
    }
}

#[test]
fn a_report_of_another_session_is_never_judged() {
    let mut other = report_of(vec![stream(1, false)]);
    other["session_id"] = json!("8");
    let mut case = recorded(&other);
    // The manifest agrees with the report; the broker is of session 7.
    case.files.recording.manifest = ManifestRead::Present(ManifestFacts {
        session_id: "8".to_owned(),
        streams: 1,
        modified: Some(at(10)),
    });
    let verdict = unproven(&case, "recording_of_another_session");
    assert_eq!(
        cause(&verdict, "recording_of_another_session")["other_session_id"],
        "7"
    );
    // The report agrees with the broker; the recording folder is another session's.
    let mut case = whole_recording();
    case.files.recording.manifest = ManifestRead::Present(ManifestFacts {
        session_id: "8".to_owned(),
        streams: 2,
        modified: Some(at(10)),
    });
    unproven(&case, "recording_of_another_session");
}

#[test]
fn a_report_that_is_not_the_report_of_the_recording_on_disk_is_never_judged() {
    // Older than the manifest: the recording was written again after it.
    let mut case = whole_recording();
    case.files.recording.report_modified = Some(at(5));
    unproven(&case, "recording_report_stale");
    // As old as the manifest is not older.
    case.files.recording.report_modified = Some(at(10));
    assert_eq!(case.verdict()["verdict"], "complete");
    // The report counts two streams and the manifest lists three.
    let mut case = whole_recording();
    case.files.recording.manifest = ManifestRead::Present(ManifestFacts {
        session_id: "7".to_owned(),
        streams: 3,
        modified: Some(at(10)),
    });
    let verdict = unproven(&case, "recording_report_stale");
    let message = cause(&verdict, "recording_report_stale")["message"]
        .as_str()
        .unwrap();
    assert!(
        message.contains("counts 2 streams but the manifest lists 3"),
        "{message}"
    );
    // The report read a manifest and the folder holds none now.
    let mut case = whole_recording();
    case.files.recording.manifest = ManifestRead::Absent;
    unproven(&case, "recording_report_stale");
    // The verifier found no manifest and the folder holds one now.
    let mut report = report_of(Vec::new());
    report["manifest_readable"] = json!(false);
    report["manifest_error"] = json!("manifest.json cannot be read");
    for key in [
        "closed",
        "session_id",
        "words",
        "incomplete",
        "unlisted_streams",
        "streams",
        "whole_streams",
    ] {
        report.as_object_mut().unwrap().remove(key);
    }
    report["complete"] = json!(false);
    unproven(&recorded(&report), "recording_report_stale");
}

#[test]
fn while_the_session_runs_the_recording_is_not_judged_yet_and_is_never_a_loss() {
    for report in [
        Report::Absent,
        Report::parse(&report_of(vec![stream(1, true), stream(2, false)])),
    ] {
        let mut case = whole_recording();
        case.files.recording.report = report;
        case.connected = true;
        case.files.broker_active = Some(true);
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
        assert!(has(&verdict, "capture_running"));
        assert_eq!(certainty(&verdict, "recording_not_judged_yet"), "unproven");
        assert!(losses(&verdict).is_empty(), "{verdict:#}");
        assert_eq!(verdict["recording"]["state"], "not_judged_yet");
    }
    // The browser is gone and the recorder is still closing the recording.
    let mut case = whole_recording();
    case.files.recording.report = Report::Absent;
    case.files.recording.recorder_active = Some(true);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(certainty(&verdict, "recording_not_judged_yet"), "unproven");
    assert!(losses(&verdict).is_empty(), "{verdict:#}");
}

fn gap_totals(case: &mut Case) {
    case.totals.named_gaps = vec![
        gap("artifact", "recording_rings_unavailable", 2),
        gap("artifact", "recording_process_without_probe", 1),
        gap("wasm_dispatch", "native_wasm_dispatch_budget_incomplete", 3),
        // The name is the browser's only in the artifact category.
        gap("network", "recording_rings_unavailable", 4),
    ];
}

#[test]
fn the_browsers_gap_events_are_a_loss_of_the_recording_and_one_cause_with_the_report() {
    let mut case = whole_recording();
    gap_totals(&mut case);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    // The report says complete; the browser says three renderers ran unrecorded.
    let found = cause(&verdict, "recording_incomplete");
    assert_eq!(found["certainty"], "loss");
    assert_eq!(found["count"], "3");
    assert_eq!(
        found["events"],
        json!([{"reason": "recording_rings_unavailable", "count": "2"},
            {"reason": "recording_process_without_probe", "count": "1"}])
    );
    // Neither is also a generic named gap: one loss, not two.
    let generic: Vec<_> = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cause| cause["code"] == "named_gap")
        .map(|cause| {
            (
                cause["category"].as_str().unwrap(),
                cause["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        generic,
        [
            ("wasm_dispatch", "native_wasm_dispatch_budget_incomplete"),
            ("network", "recording_rings_unavailable")
        ],
        "{verdict:#}"
    );
    assert!(!has(&verdict, "queue_drops"), "{verdict:#}");
    // With a report that says the recording is not complete it is still the same cause.
    let mut case = recorded(&report_of(vec![stream(1, true), stream(2, false)]));
    gap_totals(&mut case);
    let verdict = case.verdict();
    let all: Vec<_> = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cause| cause["code"] == "recording_incomplete")
        .collect();
    assert_eq!(all.len(), 1, "{verdict:#}");
    let message = all[0]["message"].as_str().unwrap();
    assert!(
        message.contains("1 of 2 streams are not whole"),
        "{message}"
    );
    assert!(
        message.contains("recording_rings_unavailable 2"),
        "{message}"
    );
    assert_eq!(all[0]["events"].as_array().unwrap().len(), 2);
}

#[test]
fn the_gap_events_stand_while_the_recording_is_not_judged() {
    let mut case = whole_recording();
    case.files.recording.report = Report::Absent;
    gap_totals(&mut case);
    let verdict = case.verdict();
    // A loss the browser named is a loss, whatever the report will say.
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert!(has(&verdict, "recording_report_missing"));
    let found = cause(&verdict, "recording_incomplete");
    assert_eq!(found["count"], "3");
    assert!(found["streams"].is_null());
}

#[test]
fn without_a_complete_recording_the_events_stay_named_gaps_and_nothing_else_changes() {
    let mut case = Case::complete();
    gap_totals(&mut case);
    let verdict = case.verdict();
    assert!(!has(&verdict, "recording_incomplete"), "{verdict:#}");
    let generic: Vec<_> = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cause| cause["code"] == "named_gap")
        .collect();
    assert_eq!(generic.len(), 4, "{verdict:#}");
    assert_eq!(verdict["recording"], json!({"complete_recording": false}));
    // A configuration that does not say is no reason to judge a recording.
    let mut case = whole_recording();
    case.files.configuration = Record::Absent;
    let verdict = case.verdict();
    assert_eq!(verdict["recording"], json!({"complete_recording": null}));
    assert!(
        !verdict["causes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cause| cause["code"].as_str().unwrap().starts_with("recording_"))
    );
}

#[test]
fn a_recording_beside_a_configuration_that_says_there_was_none_is_a_contradiction() {
    let mut case = Case::complete();
    assert_eq!(case.verdict()["verdict"], "complete");
    case.files.recording.folder = true;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(
        certainty(&verdict, "configuration_contradicts_store"),
        "unproven"
    );
    // A report alone is as much of one.
    let mut case = Case::complete();
    case.files.recording.report = Report::parse(&report_of(vec![stream(1, true)]));
    let verdict = case.verdict();
    assert_eq!(
        certainty(&verdict, "configuration_contradicts_store"),
        "unproven"
    );
    assert!(!has(&verdict, "recording_incomplete"));
    // So is a configuration that leaves the field out, or holds no true or
    // false in it: the recording on disk is never passed over without a word.
    for value in [None, Some(json!("true"))] {
        let mut case = whole_recording();
        let Record::Present(configuration) = &mut case.files.configuration else {
            panic!("the case has a configuration");
        };
        let fields = configuration.as_object_mut().unwrap();
        match value {
            None => fields.remove("complete_recording"),
            Some(value) => fields.insert("complete_recording".to_owned(), value),
        };
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
        assert_eq!(
            certainty(&verdict, "configuration_contradicts_store"),
            "unproven"
        );
        assert_eq!(verdict["recording"], json!({"complete_recording": null}));
    }
}

#[test]
fn the_browsers_own_pages_are_a_named_exclusion_of_a_recording_only() {
    let mut case = whole_recording();
    case.exclusion_records.insert(
        (7, 10, 20),
        vec![ExclusionCount {
            class: "webui_renderer",
            unit: "renderer_processes",
            count: 3,
        }],
    );
    let verdict = case.verdict();
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    let found = cause(&verdict, "recording_renderers_excluded");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("exclusion"), Some("3"))
    );
    assert_eq!(verdict["recording"]["excluded_renderers"], "3");
    // An exclusion is not a loss: a lost recording stays lost beside it.
    let mut case = recorded(&report_of(vec![stream(1, false)]));
    case.exclusion_records.insert(
        (7, 10, 20),
        vec![ExclusionCount {
            class: "webui_renderer",
            unit: "renderer_processes",
            count: 3,
        }],
    );
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(has(&verdict, "recording_renderers_excluded"));
    // Other classes of exclusion are not renderers without a ring.
    let mut case = whole_recording();
    case.exclusion_records.insert(
        (7, 10, 20),
        vec![ExclusionCount {
            class: "extension_worker",
            unit: "requests",
            count: 12,
        }],
    );
    assert!(!has(&case.verdict(), "recording_renderers_excluded"));
    // Without a complete recording nothing says the renderers were to have a ring.
    let mut case = Case::complete();
    case.exclusion_records.insert(
        (7, 10, 20),
        vec![ExclusionCount {
            class: "webui_renderer",
            unit: "renderer_processes",
            count: 3,
        }],
    );
    assert!(!has(&case.verdict(), "recording_renderers_excluded"));
}

#[test]
fn nothing_computed_from_the_events_is_said_while_the_index_is_behind() {
    let mut case = whole_recording();
    gap_totals(&mut case);
    case.exclusion_records.insert(
        (7, 10, 20),
        vec![ExclusionCount {
            class: "webui_renderer",
            unit: "renderer_processes",
            count: 3,
        }],
    );
    case.index.caught_up = false;
    case.index.indexed_to = 500;
    let verdict = case.verdict();
    assert!(has(&verdict, "index_behind"));
    assert!(!has(&verdict, "recording_incomplete"), "{verdict:#}");
    assert!(
        !has(&verdict, "recording_renderers_excluded"),
        "{verdict:#}"
    );
}

fn light_stream(number: u64, sound: bool) -> Value {
    let mut one = stream(number, sound);
    one["light"] = json!(true);
    one["whole"] = json!(false);
    one
}

/// A light stream that says it did not keep one value.
fn marked_stream(number: u64) -> Value {
    let mut one = light_stream(number, true);
    one["not_held"] = json!([{"what": "accessor", "record": "host_return",
        "count": 1, "first_word": 312}]);
    one
}

/// A light session's report, in the shape the verifier writes.
fn light_report(streams: Vec<Value>) -> Value {
    let lights = streams.iter().filter(|s| s["light"] == true).count();
    let sound = streams
        .iter()
        .all(|s| s["conditions"] == json!([true, true, true, true]));
    let mut report = report_of(streams);
    report["light_streams"] = json!(lights);
    report["inputs_only"] = json!(lights > 0 && sound);
    report
}

fn started_light(case: &mut Case) {
    let mut configuration = configuration();
    configuration["light_recording"] = json!(true);
    case.files.configuration = Record::Present(configuration);
}

fn light(report: &Value) -> Case {
    let mut case = recorded(report);
    started_light(&mut case);
    case
}

#[test]
fn a_light_recording_is_never_complete_and_names_the_steps_it_lacks() {
    let case = light(&light_report(vec![
        light_stream(1, true),
        light_stream(2, true),
    ]));
    let verdict = case.verdict();
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    assert_eq!(
        codes(&verdict, "exclusion"),
        ["recording_steps_not_recorded"]
    );
    assert_eq!(verdict["qualifier"], UNMARKED_QUALIFIER);
    let recording = &verdict["recording"];
    assert_eq!(recording["complete_recording"], false);
    assert_eq!(recording["light_recording"], true);
    assert_eq!(recording["complete"], false);
    assert_eq!(recording["inputs_only"], true);

    // One stream that lost something is a loss, and only that one is listed.
    let verdict = light(&light_report(vec![
        light_stream(1, true),
        light_stream(2, false),
    ]))
    .verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let found = cause(&verdict, "recording_incomplete");
    assert_eq!(found["count"], "1");
    assert_eq!(found["streams_not_whole"].as_array().unwrap().len(), 1);
    assert_eq!(found["streams_not_whole"][0]["stream"], "2");
    let message = found["message"].as_str().unwrap();
    assert!(message.contains("lost outside inputs"), "{message}");
    assert!(has(&verdict, "recording_steps_not_recorded"));

    // The browser's gap events are a loss of a light recording too.
    let mut case = light(&light_report(vec![light_stream(1, true)]));
    gap_totals(&mut case);
    assert_eq!(case.verdict()["verdict"], "incomplete");
    assert!(has(&case.verdict(), "recording_incomplete"));
}

#[test]
fn a_recording_of_the_other_mode_is_never_taken_for_the_one_asked_for() {
    // Light streams in a session that was to record every step.
    let verdict = recorded(&light_report(vec![light_stream(1, true), stream(2, true)])).verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let message = cause(&verdict, "recording_incomplete")["message"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(message.contains("light stream"), "{message}");
    // Streams of steps in a session that was to record the inputs alone:
    // one of them is enough, and the verdict then never says there are no steps.
    for streams in [
        vec![stream(1, true)],
        vec![light_stream(1, true), stream(2, true)],
    ] {
        let verdict = light(&light_report(streams)).verdict();
        assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
        assert_eq!(verdict["recording"]["state"], "of_another_mode");
        assert!(has(&verdict, "configuration_contradicts_store"));
        assert!(!has(&verdict, "recording_steps_not_recorded"));
    }
    // A configuration that asks for both.
    let mut case = light(&light_report(vec![light_stream(1, true)]));
    let Record::Present(configuration) = &mut case.files.configuration else {
        panic!("the case has a configuration");
    };
    configuration["complete_recording"] = json!(true);
    assert!(
        !case.verdict()["verdict"]
            .as_str()
            .unwrap()
            .starts_with("complete")
    );
}

#[test]
fn the_verdict_judges_the_inputs_of_a_light_recording() {
    let checked = |streams: Vec<Value>, held: bool| {
        let mut report = light_report(streams);
        report["inputs_checked"] = json!(true);
        for stream in report["streams"].as_array_mut().unwrap() {
            if stream["not_held"].is_null() {
                stream["not_held"] = json!([]);
            }
        }
        report["inputs_only"] = json!(held);
        report
    };
    // Every input held: the verdict says so itself.
    let verdict = light(&checked(vec![light_stream(1, true)], true)).verdict();
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    assert_eq!(verdict["qualifier"], LIGHT_QUALIFIER);
    assert_eq!(verdict["recording"]["inputs_checked"], true);
    let named = verdict["causes"].to_string();
    assert!(!named.contains("list_recording_streams"), "{named}");

    // One input missing: incomplete, with what and where.
    let report = checked(vec![light_stream(1, true), marked_stream(2)], false);
    let verdict = light(&report).verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert_eq!(losses(&verdict), ["recording_incomplete"]);
    let message = verdict["causes"].to_string();
    for part in [
        "1 of 2 streams are not sound with every input held",
        "stream 2",
        "it did not keep every input: 1 accessor in host_return, first at word 312",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    // The verifier cannot call such a recording inputs only.
    let report = checked(vec![marked_stream(1)], true);
    assert!(matches!(Report::parse(&report), Report::Malformed(_)));
    // A sound light stream does not hide the marked one behind many others.
    let mut many: Vec<Value> = (1..=80).map(|n| light_stream(n, true)).collect();
    many.push(marked_stream(81));
    let message = light(&checked(many, false)).verdict()["causes"].to_string();
    assert!(message.contains("first: stream 81"), "{message}");

    // The report of a verifier that did not look says so.
    let verdict = light(&light_report(vec![light_stream(1, true)])).verdict();
    assert_eq!(verdict["qualifier"], UNMARKED_QUALIFIER);
    assert!(
        verdict["causes"]
            .to_string()
            .contains("list_recording_streams")
    );
}

#[test]
fn a_report_whose_light_fields_disagree_is_not_read() {
    let good = light_report(vec![light_stream(1, true)]);
    let changes: [fn(&mut Value); 6] = [
        |r| r["complete"] = json!(true),
        |r| r["inputs_only"] = json!(false),
        |r| r["light_streams"] = json!(0),
        |r| {
            r.as_object_mut().unwrap().remove("light_streams");
        },
        |r| r["streams"][0]["whole"] = json!(true),
        |r| r["streams"][0]["light"] = json!("yes"),
    ];
    assert!(matches!(Report::parse(&good), Report::Present(_)));
    for (n, change) in changes.iter().enumerate() {
        let mut report = good.clone();
        change(&mut report);
        assert!(
            matches!(Report::parse(&report), Report::Malformed(_)),
            "change {n}"
        );
    }
    let mut full = report_of(vec![stream(1, true)]);
    full["inputs_only"] = json!(true);
    assert!(matches!(Report::parse(&full), Report::Malformed(_)));
}

/// Runs the real `reb-recording-verify` the way scripts/live-session/cleanup.sh
/// does and returns its exit status.
fn verify(disk: &Disk, browser_status: Option<&Path>) -> i32 {
    let tool = std::env::var_os("REB_RECORDING_VERIFY")
        .expect("REB_RECORDING_VERIFY names a built reb-recording-verify");
    let mut command = Command::new(tool);
    command
        .arg("--json-out")
        .arg(disk.session().join(recording::REPORT_FILE));
    if let Some(path) = browser_status {
        command.arg("--browser-status").arg(path);
    }
    let output = command
        .arg(disk.session().join("recording"))
        .output()
        .unwrap();
    output.status.code().unwrap()
}

/// The recording the fixture writes names session 42. The sessions of these tests are 7, as the
/// broker's record says, unless a test leaves the recording as another session's.
fn retarget(disk: &Disk) {
    let path = disk.session().join("recording/manifest.json");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"session_id\":\"42\""), "{text}");
    std::fs::write(
        &path,
        text.replace("\"session_id\":\"42\"", "\"session_id\":\"7\""),
    )
    .unwrap();
}

/// The session whose folder is `disk`: a complete recording, read as the backend reads it.
fn on_disk(disk: &Disk) -> Case {
    let mut case = Case::complete();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["complete_recording"] = json!(true);
        configuration
    });
    case.files.recording = recording::read(disk.session());
    case
}

fn whole(stream: u64) -> StreamSpec {
    StreamSpec::new(stream, looped(3, 1).0, "ended")
}

/// A way to write a recording the verifier calls not complete: a word of its
/// reason, how the files are written, and whether the browser's status file is
/// passed to it.
type Damage = (&'static str, Box<dyn Fn(&Disk)>, bool);

#[test]
#[ignore = "requires REB_RECORDING_VERIFY"]
fn real_reports_of_the_verifier_decide_the_verdict() {
    // A recording whose streams are whole.
    let disk = Disk::new();
    disk.write(&[whole(1), whole(2)], true);
    retarget(&disk);
    assert_eq!(verify(&disk, None), 0);
    let verdict = on_disk(&disk).verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["qualifier"], QUALIFIER);
    assert_eq!(verdict["recording"]["whole_streams"], "2");

    // Each way the verifier calls a recording not complete is a loss, in its words.
    let status = disk.session().join("browser-status");
    std::fs::write(&status, b"this is not a status file").unwrap();
    let not_complete: [Damage; 6] = [
        (
            "is not closed",
            Box::new(|disk: &Disk| disk.write(&[whole(1)], false)),
            false,
        ),
        (
            "holds no stream, so nothing was recorded",
            Box::new(|disk: &Disk| disk.write(&[], true)),
            false,
        ),
        (
            "a producer gave up",
            Box::new(|disk: &Disk| {
                let streams = serde_json::Value::Array(vec![disk.write_stream(&whole(1))]);
                disk.write_manifest_incomplete(streams, true, &["a producer gave up"]);
            }),
            false,
        ),
        (
            "1 of 2 streams are not whole",
            Box::new(|disk: &Disk| {
                disk.write(
                    &[whole(1), StreamSpec::new(2, looped(3, 1).0, "gave_up")],
                    true,
                );
            }),
            false,
        ),
        (
            "stream 3 is not in the manifest",
            Box::new(|disk: &Disk| {
                let one = disk.write_stream(&whole(1));
                disk.write_stream(&whole(3));
                disk.write_manifest(serde_json::Value::Array(vec![one]), true);
            }),
            false,
        ),
        (
            "damaged",
            Box::new(|disk: &Disk| disk.write(&[whole(1)], true)),
            true,
        ),
    ];
    for (word, write, with_status) in not_complete {
        let disk = Disk::new();
        write(&disk);
        retarget(&disk);
        assert_eq!(
            verify(&disk, with_status.then_some(status.as_path())),
            1,
            "{word}"
        );
        let verdict = on_disk(&disk).verdict();
        assert_eq!(verdict["verdict"], "incomplete", "{word}: {verdict:#}");
        assert_eq!(losses(&verdict), ["recording_incomplete"], "{word}");
        let message = cause(&verdict, "recording_incomplete")["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(message.contains(word), "{word} is not in {message}");
    }

    // A light recording, with nothing missing and with a stream that gave up.
    for (state, status, expected) in [
        ("ended", 3, "complete_with_named_exclusions"),
        ("gave_up", 1, "incomplete"),
    ] {
        let disk = Disk::new();
        let one = StreamSpec::new(1, light_words(&[]), state);
        disk.write(&[one, StreamSpec::new(2, light_words(&[]), "ended")], true);
        retarget(&disk);
        assert_eq!(verify(&disk, None), status);
        let mut case = on_disk(&disk);
        // The session that asked for every step lost them.
        assert_eq!(case.verdict()["verdict"], "incomplete");
        started_light(&mut case);
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], expected, "{verdict:#}");
        if status == 3 {
            assert_eq!(verdict["qualifier"], LIGHT_QUALIFIER);
        }
        assert!(has(&verdict, "recording_steps_not_recorded"));
    }

    // A light stream that marks a value as not kept: the verifier finds it,
    // and the verdict names it.
    let disk = Disk::new();
    let marked = StreamSpec::new(1, light_words(&[4]), "ended");
    disk.write(&[marked], true);
    retarget(&disk);
    assert_eq!(verify(&disk, None), 1);
    let mut case = on_disk(&disk);
    started_light(&mut case);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let message = verdict["causes"].to_string();
    assert!(
        message.contains("did not keep every input: 1 accessor in host_call"),
        "{message}"
    );

    // No report: the verifier never ran or was killed.
    let disk = Disk::new();
    disk.write(&[whole(1)], true);
    retarget(&disk);
    unproven(&on_disk(&disk), "recording_report_missing");
    // A report cut short.
    std::fs::write(
        disk.session().join(recording::REPORT_FILE),
        b"{\"schema\":\"reb-recording-verif",
    )
    .unwrap();
    unproven(&on_disk(&disk), "recording_report_unreadable");

    // The recording is written again after the verifier ran.
    let disk = Disk::new();
    disk.write(&[whole(1)], true);
    retarget(&disk);
    assert_eq!(verify(&disk, None), 0);
    std::thread::sleep(Duration::from_millis(50));
    disk.write(&[whole(1)], true);
    retarget(&disk);
    unproven(&on_disk(&disk), "recording_report_stale");
    disk.write(&[whole(1), whole(2)], true);
    retarget(&disk);
    unproven(&on_disk(&disk), "recording_report_stale");

    // The recording is of session 42 and the broker's record is of session 7.
    let disk = Disk::new();
    disk.write(&[whole(1)], true);
    assert_eq!(verify(&disk, None), 0);
    unproven(&on_disk(&disk), "recording_of_another_session");
}
