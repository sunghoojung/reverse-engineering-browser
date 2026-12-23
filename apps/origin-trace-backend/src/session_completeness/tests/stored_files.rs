//! Evidence that was whole when the session ended and is not now, and losses
//! the session's own records count: each is a cause that names the file or
//! says what its count counts, and none reads as complete.
use super::*;
use crate::{
    recording_stream::tests::{
        files::{Disk, StreamSpec},
        reader::looped,
    },
    session_completeness::{derived_stores, files::Stores, recording, recording_files},
};
use std::{
    fs,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn message<'a>(verdict: &'a Value, code: &str) -> &'a str {
    cause(verdict, code)["message"].as_str().unwrap()
}

/// A session of a complete recording of two streams, with the report that says
/// it is whole.
fn recorded() -> Disk {
    let disk = Disk::new();
    let whole = |stream| StreamSpec::new(stream, looped(3, 2).0, "ended");
    disk.write(&[whole(1), whole(2)], true);
    std::thread::sleep(Duration::from_millis(30));
    let streams = [1, 2].map(|stream| {
        json!({"stream": stream, "process_id": 500 + stream, "thread_id": 7, "thread_kind": 1,
            "state": "ended", "words": 50, "records": 12, "whole": true,
            "conditions": [true, true, true, true], "failures": []})
    });
    fs::write(
        disk.session().join(recording::REPORT_FILE),
        json!({"schema": "reb-recording-verification-v1", "directory": "/session/recording",
            "browser_reasons": [], "manifest_readable": true, "closed": true, "session_id": "42",
            "words": 100, "incomplete": [], "unlisted_streams": [], "whole_streams": 2,
            "condition_5_checked": false, "complete": true,
            "streams": streams})
        .to_string(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(30));
    disk
}

/// The verdict of the session in `folder` as the backend reads it now.
fn judged(folder: &Path, verify: bool) -> Value {
    let mut case = Case::complete();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["complete_recording"] = json!(true);
        configuration
    });
    let mut stop = broker("stopped", true, "stop_signal");
    stop["session_id"] = json!("42");
    case.files.broker_stop = Record::Present(stop);
    case.files.receiver_stop = Record::Present({
        let mut stop = receiver("stopped", true);
        stop["session_id"] = json!("42");
        stop
    });
    for stream in &mut case.ends.reported {
        stream.session = 42;
    }
    case.files.recording = recording::read(folder);
    case.files.recording_files = recording_files::read(folder, false, verify, soon());
    case.verdict()
}

/// Changes one byte of a file in place.
fn flip(path: &Path) {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let at = file.metadata().unwrap().len() / 2;
    let mut byte = [0u8];
    file.read_exact_at(&mut byte, at).unwrap();
    file.write_all_at(&[byte[0] ^ 1], at).unwrap();
}

#[test]
fn the_files_of_a_recording_are_looked_at_and_read_back_when_asked() {
    let disk = recorded();
    let verdict = judged(disk.session(), false);
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["recording"]["files"]["listed"], "2");
    assert_eq!(verdict["recording"]["files"]["read_back"], "0");
    let verdict = judged(disk.session(), true);
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["recording"]["files"]["read_back"], "2");
}

#[test]
fn a_recording_file_that_changed_after_the_report_is_a_loss_by_name() {
    type Damage = (&'static str, fn(PathBuf), &'static str, &'static str);
    let cases: [Damage; 4] = [
        (
            "a flipped bit",
            |chunk| flip(&chunk),
            "recording_files_damaged",
            "recording/streams/1/0.rebr does not hash to its digest",
        ),
        (
            "half a chunk",
            |chunk| {
                let file = fs::OpenOptions::new().write(true).open(chunk).unwrap();
                let bytes = file.metadata().unwrap().len();
                file.set_len(bytes / 2).unwrap();
            },
            "recording_files_damaged",
            "recording/streams/1/0.rebr ",
        ),
        (
            "no chunk",
            |chunk| fs::remove_file(chunk).unwrap(),
            "recording_files_missing",
            "recording/streams/1/0.rebr",
        ),
        (
            "no folder of the stream",
            |chunk| fs::remove_dir_all(chunk.parent().unwrap()).unwrap(),
            "recording_files_missing",
            "recording/streams/1/0.rebr",
        ),
    ];
    for (what, damage, code, named) in cases {
        let disk = recorded();
        // Seen whole by this backend first, and not at all by the other.
        for seen in [true, false] {
            let disk = if seen { &disk } else { &recorded() };
            if seen {
                assert_eq!(judged(disk.session(), true)["verdict"], "complete");
            }
            damage(disk.chunk_path(1, 0));
            let verdict = judged(disk.session(), false);
            assert_eq!(verdict["verdict"], "incomplete", "{what}: {verdict:#}");
            assert_eq!(codes(&verdict, "loss"), [code], "{what}");
            assert!(message(&verdict, code).contains(named), "{what}");
            let files = cause(&verdict, code)["files"].as_array().unwrap();
            assert_eq!(files.len(), 1, "{what}");
            assert!(
                files[0]
                    .as_str()
                    .unwrap()
                    .starts_with("recording/streams/1/0.rebr")
            );
        }
    }
}

/// A disk that fails changes bytes and no time: only reading them finds it.
#[test]
fn damage_that_left_the_times_as_they_were_is_found_by_reading_back() {
    let disk = recorded();
    let chunk = disk.chunk_path(2, 0);
    flip(&chunk);
    // The report is newer than the chunk, as when the chunk was damaged and
    // its times say it was not.
    std::thread::sleep(Duration::from_millis(30));
    let report = disk.session().join(recording::REPORT_FILE);
    let text = fs::read(&report).unwrap();
    fs::write(&report, text).unwrap();
    assert_eq!(judged(disk.session(), false)["verdict"], "complete");
    let verdict = judged(disk.session(), true);
    assert!(
        message(&verdict, "recording_files_damaged").contains("recording/streams/2/0.rebr"),
        "{verdict:#}"
    );
    // What was found stays found.
    assert_eq!(judged(disk.session(), false)["verdict"], "incomplete");
}

#[test]
fn a_recording_without_its_manifest_or_its_folder_is_a_loss() {
    let disk = recorded();
    fs::remove_file(disk.session().join("recording/manifest.json")).unwrap();
    let verdict = judged(disk.session(), false);
    assert!(
        message(&verdict, "recording_files_missing").contains("recording/manifest.json"),
        "{verdict:#}"
    );
    fs::remove_dir_all(disk.session().join("recording")).unwrap();
    let verdict = judged(disk.session(), false);
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(
        cause(&verdict, "recording_files_missing")["files"],
        json!(["recording/"])
    );
}

#[test]
fn a_chunk_the_manifest_does_not_list_leaves_the_recording_unproven() {
    let disk = recorded();
    fs::copy(disk.chunk_path(1, 0), disk.chunk_path(1, 1)).unwrap();
    let verdict = judged(disk.session(), false);
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert!(
        message(&verdict, "recording_files_unlisted").contains("recording/streams/1/1.rebr"),
        "{verdict:#}"
    );
}

/// The trace store holds `trace`, the signal store `signals`, and the broker
/// says it wrote two lines to each.
fn derived(trace: Option<&str>, signals: Option<&str>) -> Value {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    for (name, content) in [
        ("origin-trace.jsonl", trace),
        ("request-signals.jsonl", signals),
    ] {
        if let Some(content) = content {
            fs::write(path(name), content).unwrap();
        }
    }
    let mut case = Case::complete();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["stores"]["origin_trace_lines"] = json!(2);
    stop["stores"]["request_signal_lines"] = json!(2);
    case.files.broker_stop = Record::Present(stop);
    case.files.derived = derived_stores::read(
        &path("origin-trace.jsonl"),
        &path("request-signals.jsonl"),
        false,
        soon(),
    );
    case.verdict()
}

#[test]
fn a_trace_or_signal_store_that_is_not_what_the_broker_wrote_is_named() {
    let whole = Some("{\"a\":1}\n{\"a\":2}\n");
    assert_eq!(derived(whole, whole)["verdict"], "complete");
    let named = |verdict: &Value, code: &str, file: &str, words: &str| {
        // They are made from the events, so nothing captured is lost.
        assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
        assert_eq!(codes(verdict, "unproven"), [code]);
        assert_eq!(cause(verdict, code)["file"], file);
        let message = message(verdict, code);
        assert!(
            message.contains(file) && message.contains(words),
            "{message}"
        );
    };
    let missing = "derived_store_missing";
    named(
        &derived(None, whole),
        missing,
        "origin-trace.jsonl",
        "2 lines",
    );
    named(
        &derived(whole, None),
        missing,
        "request-signals.jsonl",
        "2 lines",
    );
    let damaged = "derived_store_damaged";
    let short = Some("{\"a\":1}\n");
    named(
        &derived(short, whole),
        damaged,
        "origin-trace.jsonl",
        "1 line ",
    );
    let torn = Some("{\"a\":1}\nxxxxxxx\n");
    named(
        &derived(whole, torn),
        damaged,
        "request-signals.jsonl",
        "line 2",
    );
}

#[test]
fn an_event_store_that_is_gone_is_a_loss_and_not_an_empty_session() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    fs::create_dir(path("artifacts")).unwrap();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["stores"]["events_bytes"] = json!(4096);
    fs::write(path("events.jsonl.broker-stop-v1.json"), stop.to_string()).unwrap();
    let (events, trace, signals, artifacts) = (
        path("events.jsonl"),
        path("origin-trace.jsonl"),
        path("request-signals.jsonl"),
        path("artifacts"),
    );
    let stores = Stores {
        events: &events,
        trace: &trace,
        signals: &signals,
        artifacts: &artifacts,
    };
    let verdict = |stores: &Stores<'_>| {
        let mut indexes = crate::event_index::Indexes::new(&events, &trace, &signals);
        let files = crate::session_summary::completeness_files(stores, false);
        crate::session_summary::completeness(&mut indexes, &artifacts, &files, false, soon())
            .unwrap()
    };
    let gone = verdict(&stores);
    assert_eq!(gone["verdict"], "incomplete", "{gone:#}");
    assert!(message(&gone, "store_missing").contains("events.jsonl"));
    assert!(message(&gone, "store_missing").contains("4096 bytes"));
    // Nothing says there ever was one: nothing is known, and nothing is lost.
    fs::remove_file(path("events.jsonl.broker-stop-v1.json")).unwrap();
    let never = verdict(&stores);
    assert_eq!(never["verdict"], "unproven");
    assert_eq!(codes(&never, "unproven"), ["no_event_store"]);
}

#[test]
fn a_damaged_manifest_is_a_cause_that_names_the_file_and_the_line() {
    let mut case = Case::complete();
    case.files.artifact_store.scan.damaged = 1;
    case.files.artifact_store.scan.repeated = 2;
    case.files.artifact_store.scan.first_damage = Some("line 21: it is not JSON".to_owned());
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    let found = cause(&verdict, "artifact_manifest_damaged");
    assert_eq!(
        (&found["count"], &found["file"]),
        (&json!("3"), &json!("manifest.jsonl"))
    );
    let message = found["message"].as_str().unwrap();
    assert!(
        message.contains("1 line does not read as an artifact record and 2 lines repeat")
            && message.contains("line 21")
            && message.contains("Every other artifact can."),
        "{message}"
    );
}

#[test]
fn headers_and_cookie_lists_on_no_request_are_a_loss() {
    let mut case = Case::complete();
    case.unattributed = Unattributed {
        blocks: 28,
        lists: 14,
    };
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    let found = cause(&verdict, "network_headers_unattributed");
    assert_eq!(
        (
            &found["count"],
            &found["header_blocks"],
            &found["cookie_lists"]
        ),
        (&json!("42"), &json!("28"), &json!("14"))
    );
    case.unattributed = Unattributed {
        blocks: 1,
        lists: 0,
    };
    assert!(
        message(&case.verdict(), "network_headers_unattributed")
            .starts_with("1 network header block and 0 cookie lists arrived")
    );
}

/// A page's inline images are ordinary: their long URLs leave the session
/// complete, with the exclusion named. Other content that was not kept is lost.
#[test]
fn long_data_urls_are_an_exclusion_beside_a_loss() {
    let mut case = Case::complete();
    case.data_urls.others = 4;
    case.data_urls.canvas_images = 1;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(codes(&verdict, "exclusion"), ["long_data_urls"]);
    assert_eq!(cause(&verdict, "long_data_urls")["count"], "5");
    assert!(message(&verdict, "long_data_urls").starts_with("5 long URLs with no server"));
    // What a script asked for may be nowhere: no loss is certain, and no
    // session is complete without a word of it.
    case.data_urls.asked_by_script = 2;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(codes(&verdict, "unproven"), ["script_data_urls"]);
    assert_eq!(cause(&verdict, "script_data_urls")["count"], "2");
    case.content = vec![("request_target".into(), "not_retained_url".into(), 1)];
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(codes(&verdict, "loss"), ["request_content_not_retained"]);
}

/// All that arrived of these is stored, and whether it was the whole answer is
/// not known. While the capture runs, the next record may be the end.
#[test]
fn requests_with_no_end_are_named_once_the_capture_is_over() {
    let mut case = Case::complete();
    case.open_requests = 2;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(codes(&verdict, "exclusion"), ["requests_without_end"]);
    assert_eq!(cause(&verdict, "requests_without_end")["count"], "2");
    assert!(message(&verdict, "requests_without_end").starts_with("2 requests had no end"));
    case.connected = true;
    assert_eq!(codes(&case.verdict(), "exclusion"), Vec::<String>::new());
}

/// Content a content session keeps is lost with the answer; elsewhere only a
/// script's text would be, and nothing says there was one.
#[test]
fn a_service_workers_answer_without_a_record_is_told() {
    let mut case = Case::complete();
    case.worker_answers = WorkerAnswers {
        unrecorded: 3,
        races: 0,
        content: true,
    };
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(codes(&verdict, "loss"), ["worker_answers_not_recorded"]);
    let found = cause(&verdict, "worker_answers_not_recorded");
    assert_eq!(found["count"], "3");
    case.worker_answers.content = false;
    case.worker_answers.unrecorded = 1;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(codes(&verdict, "unproven"), ["worker_answers_not_recorded"]);
    assert!(
        message(&verdict, "worker_answers_not_recorded")
            .starts_with("1 request was answered by a service worker, and that answer is not")
    );
    // The network answered these too, so nothing says that anything is lost.
    case.worker_answers = WorkerAnswers {
        unrecorded: 0,
        races: 2,
        content: true,
    };
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert_eq!(codes(&verdict, "unproven"), ["worker_race_undecided"]);
    assert_eq!(cause(&verdict, "worker_race_undecided")["count"], "2");
}

#[test]
fn a_named_gap_says_what_its_count_counts() {
    let case = |reason: &str, count: u64| {
        let mut case = Case::complete();
        case.totals.named_gaps = vec![NamedGap {
            category: "vm".to_owned(),
            reason: reason.to_owned(),
            count,
        }];
        case
    };
    let told = |reason: &str, count: u64| {
        let verdict = case(reason, count).verdict();
        assert_eq!(verdict["verdict"], "incomplete");
        let found = cause(&verdict, "named_gap");
        assert_eq!(found["count"], count.to_string());
        (
            found["unit"].as_str().unwrap().to_owned(),
            found["message"].as_str().unwrap().to_owned(),
        )
    };
    // The executions its windows left out are of the whole stream.
    for (reason, executions) in [
        ("native_wasm_dispatch_budget_incomplete", Some("521")),
        ("native_wasm_indirect_site_budget_incomplete", Some("40")),
        ("native_wasm_indirect_module_backlog", Some("40")),
        ("native_wasm_execution_budget_incomplete", None),
        ("native_wasm_execution_input_unavailable", None),
    ] {
        let mut case = case(reason, 5);
        case.totals.refused_executions = [(2, 519), (0, 40)]
            .map(|(named, counted)| crate::event_index::RefusedExecutions { named, counted });
        let verdict = case.verdict();
        let found = cause(&verdict, "named_gap");
        assert_eq!(found["unit"], "sampling_windows", "{reason}");
        let message = found["message"].as_str().unwrap();
        assert!(
            message.contains("5 sampling windows") && !message.contains("5 vm records"),
            "{message}"
        );
        assert_eq!(found["stream_executions_left_out"].as_str(), executions);
        let said = executions.map_or("No record says how many executions".to_owned(), |count| {
            format!("at least {count} executions in all")
        });
        assert!(message.contains(&said), "{message}");
    }
    let (unit, message) = told("native_wasm_dispatch_transport_unavailable", 5);
    assert_eq!(unit, "records");
    assert!(message.starts_with("5 vm records were not kept"));
    let (_, message) = told("native_wasm_module_backlog", 1);
    assert!(message.starts_with("1 vm record was not kept"), "{message}");
    assert_eq!(
        told("native_guest_module_backlog", 2).0,
        "guest_adapter_configurations"
    );
    for (reason, held) in [
        ("native_script_cookie_reads_unwritten", "with cookie reads"),
        ("native_vm_step_counts_unwritten", "with VM steps"),
        ("native_gap_reasons_unwritten", "with reasons for gaps"),
    ] {
        let (unit, message) = told(reason, 2);
        assert_eq!(unit, "renderer_processes");
        assert!(
            message.starts_with(&format!("2 renderer processes ended {held}")),
            "{message}"
        );
        assert!(!message.contains("not kept"), "{message}");
    }
}

#[test]
fn what_the_sample_policy_left_out_is_an_exclusion_and_no_loss() {
    let gap = |reason: &str, count| NamedGap {
        category: "vm".to_owned(),
        reason: reason.to_owned(),
        count,
    };
    let mut case = Case::complete();
    case.totals.named_gaps = vec![
        gap("native_wasm_dispatch_filtered", 5),
        gap("native_wasm_indirect_browser_filtered", 1),
    ];
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert_eq!(verdict["summary"]["losses"], "0");
    assert_eq!(verdict["summary"]["exclusions"], "2");
    assert!(!has(&verdict, "named_gap"));
    let told: Vec<_> = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cause| cause["code"] == "sample_policy_excluded")
        .map(|cause| {
            assert_eq!(cause["certainty"], "exclusion");
            (
                cause["unit"].as_str().unwrap(),
                cause["count"].as_str().unwrap(),
                cause["message"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        told,
        [
            (
                "sampling_windows",
                "5",
                "This session's own sample policy left out Wasm executions in 5 sampling windows (native_wasm_dispatch_filtered). This is a named exclusion, not a loss. No record says how many executions that is."
            ),
            (
                "records",
                "1",
                "This session's own sample policy left out 1 vm record (native_wasm_indirect_browser_filtered). This is a named exclusion, not a loss."
            ),
        ]
    );
    // A loss beside it is still the verdict, and the only loss counted.
    case.totals
        .named_gaps
        .push(gap("native_wasm_dispatch_transport_unavailable", 2));
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(verdict["summary"]["losses"], "1");
    assert_eq!(cause(&verdict, "named_gap")["count"], "2");
}

#[test]
fn one_of_a_thing_reads_as_one() {
    let mut case = Case::complete();
    case.exclusions = vec![(REUSES, 1)];
    let mut stop = receiver("stopped", true);
    stop["streams"] = json!({"opened": 3, "finished": 2, "aborted": 1, "abandoned": 0,
        "open_at_stop": 0, "dropped_after_refusal": 0});
    case.files.receiver_stop = Record::Present(stop);
    let verdict = case.verdict();
    assert!(message(&verdict, "capture_exclusion").starts_with("1 memory-cache reuse was counted"));
    let aborted = message(&verdict, "artifact_streams_aborted");
    assert!(
        aborted.starts_with("1 stream was aborted by the sender before it finished")
            && aborted.contains("that artifact is not stored"),
        "{aborted}"
    );
    case.exclusions = vec![(REUSES, 3)];
    assert!(
        message(&case.verdict(), "capture_exclusion")
            .starts_with("3 memory-cache reuses were counted")
    );
}
