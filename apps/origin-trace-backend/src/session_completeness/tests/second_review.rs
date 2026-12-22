//! The cases of the second independent review: the receiver's stop record
//! against the store, streams that were never closed, an end record out of
//! place, a connection that the counters do not account for, a stop that
//! leaves the browser running, support the browser never confirmed, the three
//! verdict words, and the causes no earlier test would have noticed missing.
use super::*;
use crate::session_completeness::artifact_store::Contents;

fn set_receiver(case: &mut Case, change: impl FnOnce(&mut Value)) {
    let mut stop = receiver("stopped", true);
    change(&mut stop);
    case.files.receiver_stop = Record::Present(stop);
}

fn certainty<'a>(verdict: &'a Value, code: &str) -> &'a str {
    cause(verdict, code)["certainty"].as_str().unwrap()
}

#[test]
fn a_receiver_that_accepted_more_than_the_manifest_lists_is_a_loss() {
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 5, "manifest_bytes": 2500});
    });
    // The manifest on disk holds two entries and 1000 bytes.
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let short = cause(&verdict, "artifact_manifest_short");
    assert_eq!(short["certainty"], "loss");
    assert_eq!(short["count"], "3");
    assert_eq!(short["bytes_missing"], "1500");
    // The bytes alone say it too: as many lines as accepted, but a shorter file.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 2, "manifest_bytes": 1400});
    });
    assert!(has(&case.verdict(), "artifact_manifest_short"));
}

#[test]
fn a_manifest_that_is_gone_after_artifacts_were_accepted_is_a_loss() {
    let mut case = Case::complete();
    case.files.artifact_store = Store::default();
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "artifact_manifest_short"), "loss");
    assert_eq!(
        verdict["receiver"]["artifact_store"]["manifest"]["state"],
        "absent"
    );
    // A receiver that accepted nothing wrote no manifest, and that is whole.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 0, "manifest_bytes": 0});
    });
    case.files.artifact_store = Store::default();
    assert_eq!(case.verdict()["verdict"], "complete");
}

#[test]
fn a_manifest_longer_than_the_receiver_left_it_is_unproven() {
    let mut case = Case::complete();
    case.files.artifact_store = stored(2, 1200);
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "artifact_manifest_grown"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
}

#[test]
fn manifest_lines_that_do_not_read_are_unproven_and_never_complete() {
    let mut case = Case::complete();
    case.files.artifact_store.scan = Pass {
        entries: 1,
        damaged: 1,
        proven: 1,
        done: true,
        first: Some("a manifest line is not an artifact record (it does not read)".into()),
        ..Pass::default()
    };
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "artifact_manifest_damaged"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
    // A torn last line is damage too.
    let mut case = Case::complete();
    case.files.artifact_store.scan.torn = true;
    assert!(has(&case.verdict(), "artifact_manifest_damaged"));
    // And a manifest that cannot be opened is not read as an empty one.
    let mut case = Case::complete();
    case.files.artifact_store.manifest = Manifest::Unreadable("it is not a regular file".into());
    assert_eq!(
        certainty(&case.verdict(), "artifact_manifest_unreadable"),
        "unproven"
    );
}

#[test]
fn a_store_read_only_part_of_the_way_is_not_read_as_whole() {
    let mut case = Case::complete();
    case.files.artifact_store.scan.done = false;
    case.files.artifact_store.scan.offset = 400;
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "artifact_store_unchecked"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
}

#[test]
fn blobs_that_are_missing_changed_or_corrupt_are_losses() {
    for (code, change) in [
        (
            "artifact_blobs_missing",
            Box::new(|store: &mut Store| store.scan.missing = 1) as Box<dyn Fn(&mut Store)>,
        ),
        (
            "artifact_blobs_changed",
            Box::new(|store: &mut Store| store.scan.changed = 2),
        ),
        (
            "artifact_blobs_corrupt",
            Box::new(|store: &mut Store| {
                store.deep = Some(Pass {
                    entries: 2,
                    mismatched: 1,
                    proven: 1,
                    done: true,
                    ..Pass::default()
                });
            }),
        ),
    ] {
        let mut case = Case::complete();
        change(&mut case.files.artifact_store);
        let verdict = case.verdict();
        assert_eq!(verdict["verdict"], "incomplete", "{code}: {verdict:#}");
        assert_eq!(certainty(&verdict, code), "loss", "{code}");
        // Whatever else the stop record says, the blobs are judged on their own.
        assert!(verdict["qualifier"].is_null(), "{code}");
    }
    // A killed receiver left no counts to compare, but a missing blob is still one.
    let mut case = Case::complete();
    case.files.receiver_stop = Record::Present(receiver_killed());
    case.files.artifact_store.scan.missing = 1;
    assert!(has(&case.verdict(), "artifact_blobs_missing"));
}

#[test]
fn a_verdict_whose_blobs_were_not_read_back_says_so_beside_the_word() {
    let mut case = Case::complete();
    // Files present, nothing proven by its digest.
    case.files.artifact_store.scan.proven = 0;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete");
    assert_eq!(
        verdict["qualifier"],
        "stored files present, contents not checked"
    );
    assert_eq!(
        verdict["receiver"]["artifact_store"]["contents"]["state"],
        "not_checked"
    );
    assert_eq!(
        super::super::digest(&verdict)["qualifier"],
        "stored files present, contents not checked"
    );
    // A deep read under way says how far it is, and still qualifies.
    case.files.artifact_store.deep = Some(Pass {
        entries: 1,
        proven: 1,
        ..Pass::default()
    });
    let verdict = case.verdict();
    let contents = &verdict["receiver"]["artifact_store"]["contents"];
    assert_eq!(
        (
            contents["state"].as_str(),
            contents["checked"].as_str(),
            contents["of"].as_str()
        ),
        (Some("checking"), Some("1"), Some("2"))
    );
    assert!(!verdict["qualifier"].is_null());
    // Read back, it is checked and nothing qualifies the word.
    case.files.artifact_store = stored(2, 1000);
    assert_eq!(case.files.artifact_store.contents(), Contents::Checked);
    let verdict = case.verdict();
    assert!(verdict["qualifier"].is_null(), "{verdict:#}");
    // Named exclusions keep the qualifier; a loss does not need it.
    case.files.artifact_store.scan.proven = 0;
    case.exclusions = vec![("memory-cache reuses", 1)];
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    assert!(!verdict["qualifier"].is_null());
    case.ends.reported[0] = whole(1, 100, 90, [0; 4], 0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert!(verdict["qualifier"].is_null());
    // A session that stored nothing has nothing to qualify.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 0, "manifest_bytes": 0});
    });
    case.files.artifact_store = Store::default();
    assert!(case.verdict()["qualifier"].is_null());
}

#[test]
fn a_receiver_that_is_still_running_is_not_compared_with_its_manifest() {
    let mut case = Case::complete();
    case.files.receiver_active = Some(true);
    case.files.artifact_store.scan.missing = 3;
    let verdict = case.verdict();
    assert!(has(&verdict, "receiver_running"));
    assert!(!has(&verdict, "artifact_blobs_missing"));
}

#[test]
fn a_stream_whose_last_span_was_reconfigured_was_never_closed() {
    let mut case = Case::complete();
    // The first span ends reconfigured (reason 6) and nothing follows.
    case.ends.reported[0] = stream_of(vec![span(1, 100, 100, [0; 4], 5, 900)], vec![], 0);
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "stream_not_closed"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
    // A real end after it closes the stream.
    case.ends.reported[0] = stream_of(
        vec![
            span(1, 50, 50, [0; 4], 5, 800),
            span(52, 101, 50, [0; 4], 0, 900),
        ],
        vec![],
        0,
    );
    case.ends.end_records = 2;
    case.broker_counts_ends(2);
    let verdict = case.verdict();
    assert!(!has(&verdict, "stream_not_closed"), "{verdict:#}");
    // A restated stalled span does not count as the last one.
    case.ends.reported[0] = stream_of(vec![span(1, 100, 100, [0; 4], 0, 900)], vec![], 0);
    assert!(!has(&case.verdict(), "stream_not_closed"));
}

#[test]
fn an_end_record_that_took_another_number_than_last_plus_one_is_unproven() {
    let mut case = Case::complete();
    let mut off = span(1, 100, 100, [0; 4], 0, 900);
    // The stream's own end record took 104: three numbers were issued after the count.
    off.sequence = 104;
    case.ends.reported[0] = stream_of(vec![off.clone()], vec![], 0);
    let verdict = case.verdict();
    let found = cause(&verdict, "end_record_number_off");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("unproven"), Some("1"))
    );
    assert_eq!(found["records"][0]["end_record_sequence"], "104");
    assert_eq!(verdict["verdict"], "unproven");
    // One that lies below it is as wrong.
    off.sequence = 90;
    case.ends.reported[0] = stream_of(vec![off.clone()], vec![], 0);
    assert!(has(&case.verdict(), "end_record_number_off"));
    // A record the browser wrote for a renderer takes a number in the browser's
    // own stream, which this rule does not judge.
    off.carrier = 1;
    case.ends.reported[0] = stream_of(vec![off], vec![], 0);
    assert!(!has(&case.verdict(), "end_record_number_off"));
}

#[test]
fn what_the_connection_read_must_be_what_the_counters_account_for() {
    let mut case = Case::complete();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["connection"]["records_received"] = json!(50);
    stop["counters"]["accepted"] = json!(3);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    let found = cause(&verdict, "broker_records_unaccounted");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("47"))
    );
    assert_eq!(verdict["verdict"], "incomplete");
    // Refused, rejected and expired records are accounted for too.
    let mut stop = broker("stopped", true, "stop_signal");
    stop["connection"]["records_received"] = json!(110);
    stop["counters"]["invalid"] = json!(4);
    stop["counters"]["refusals_recorded"] = json!(4);
    stop["counters"]["category_rejected"] = json!(3);
    stop["counters"]["expired"] = json!(2);
    case.files.broker_stop = Record::Present(stop);
    assert!(!has(&case.verdict(), "broker_records_unaccounted"));
    // More counted than read cannot be true either.
    let mut stop = broker("stopped", true, "stop_signal");
    stop["connection"]["records_received"] = json!(100);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    assert_eq!(
        certainty(&verdict, "broker_counters_exceed_records"),
        "unproven"
    );
    // An ending in the middle of a batch leaves records read and not counted.
    let mut stop = broker("failed", false, "session_mismatch");
    stop["connection"]["records_received"] = json!(500);
    case.files.broker_stop = Record::Present(stop);
    assert!(!has(&case.verdict(), "broker_records_unaccounted"));
    // Standard input has no connection to count.
    let mut stop = broker("stopped", true, "end_of_stream");
    stop["mode"] = json!("standard_input");
    stop["connection"]["records_received"] = json!(0);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    assert!(!has(&verdict, "broker_records_unaccounted"));
    assert!(!has(&verdict, "broker_counters_exceed_records"));
}

#[test]
fn a_stop_record_for_another_session_proves_nothing_about_this_store() {
    let mut case = Case::complete();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["session_id"] = json!("999999");
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    let found = cause(&verdict, "stop_record_other_session");
    assert_eq!(found["certainty"], "unproven");
    assert_eq!(found["session_id"], "999999");
    assert_eq!(found["store_sessions"], json!(["7"]));
    // A stream the browser never reported is of a session too.
    let mut case = Case::complete();
    case.ends.unreported = vec![UnreportedStream {
        session: 8,
        process: 11,
        low: 1,
        high: 10,
        holes: 0,
    }];
    assert!(has(&case.verdict(), "stop_record_other_session"));
    // A broker reading standard input is bound to no session and says 0.
    let mut case = Case::complete();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["mode"] = json!("standard_input");
    stop["session_id"] = json!("0");
    stop["connection"]["records_received"] = json!(0);
    case.files.broker_stop = Record::Present(stop);
    assert!(!has(&case.verdict(), "stop_record_other_session"));
    // The receiver and the broker are of one session.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| stop["session_id"] = json!("8"));
    assert_eq!(
        certainty(&case.verdict(), "stop_records_disagree_on_session"),
        "unproven"
    );
    // Reading standard input the receiver is bound to no session and says 0.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["session_id"] = json!("0");
        stop["mode"] = json!("standard_input");
    });
    assert!(!has(&case.verdict(), "stop_records_disagree_on_session"));
}

/// A broker stop record whose drain did not complete, of the kind given.
fn drained(kind: &str, open: bool, partial: u64) -> Value {
    let mut stop = broker("stopped", true, "stop_signal");
    stop["drain"]["completed"] = json!(false);
    stop["drain"]["kind"] = json!(kind);
    stop["drain"]["browser_open"] = json!(open);
    stop["drain"]["partial_bytes"] = json!(partial);
    stop
}

#[test]
fn a_stop_that_left_the_browser_running_is_a_named_exclusion_not_a_loss() {
    for kind in ["capture_stop", "deadline"] {
        let mut case = Case::complete();
        case.files.broker_stop = Record::Present(drained(kind, true, 0));
        let verdict = case.verdict();
        assert_eq!(
            verdict["verdict"], "complete_with_named_exclusions",
            "{kind}: {verdict:#}"
        );
        assert_eq!(certainty(&verdict, "browser_running_at_stop"), "exclusion");
        assert!(!has(&verdict, "broker_drain_incomplete"));
    }
    // Streams the browser had open could not report: named, not unproven.
    let mut case = Case::complete();
    let mut stop = drained("deadline", true, 0);
    stop["counters"]["stream_ends"] = json!(0);
    case.files.broker_stop = Record::Present(stop);
    case.ends = Ends {
        reported: Vec::new(),
        unreported: vec![UnreportedStream {
            session: 7,
            process: 10,
            low: 1,
            high: 10,
            holes: 0,
        }],
        end_records: 0,
    };
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "streams_open_at_stop"), "exclusion");
    assert_eq!(
        cause(&verdict, "streams_open_at_stop")["streams"][0]["recorded_whole_up_to"],
        "10"
    );
    assert!(!has(&verdict, "browser_end_missing"));
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
}

/// A stop that left the browser running, over streams that never reported.
fn stopped_over(kind: &str, streams: Vec<UnreportedStream>) -> Case {
    let mut case = Case::complete();
    let mut stop = drained(kind, true, 0);
    stop["counters"]["stream_ends"] = json!(0);
    case.files.broker_stop = Record::Present(stop);
    case.ends = Ends {
        reported: Vec::new(),
        unreported: streams,
        end_records: 0,
    };
    case
}

fn unreported(process: u32, low: u64, high: u64, holes: u64) -> UnreportedStream {
    UnreportedStream {
        session: 7,
        process,
        low,
        high,
        holes,
    }
}

#[test]
fn a_stream_proven_whole_up_to_its_highest_number_is_named_with_that_number() {
    for kind in ["capture_stop", "deadline"] {
        let case = stopped_over(kind, vec![unreported(10, 1, 4_200, 0)]);
        let verdict = case.verdict();
        assert_eq!(
            verdict["verdict"], "complete_with_named_exclusions",
            "{kind}"
        );
        let found = cause(&verdict, "streams_open_at_stop");
        assert_eq!(found["certainty"], "exclusion");
        assert_eq!(found["streams"][0]["recorded_whole_up_to"], "4200");
        let message = found["message"].as_str().unwrap();
        assert!(message.contains("up to number 4200"), "{message}");
        assert!(!has(&verdict, "browser_end_missing"));
        // The records the stop cut away, and a process that stored nothing,
        // are named once, by the stop, and say they are not listed.
        let stop = cause(&verdict, "browser_running_at_stop")["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(stop.contains("stored nothing is not listed"), "{stop}");
    }
}

#[test]
fn a_stream_with_a_hole_or_a_later_start_is_unproven_under_a_stop_too() {
    for kind in ["capture_stop", "deadline"] {
        for (what, stream) in [
            ("a hole", unreported(10, 1, 4_200, 1)),
            ("many holes", unreported(10, 1, 4_200, 3_000)),
            ("a start after 1", unreported(10, 2, 4_200, 0)),
            ("a start far after 1", unreported(10, 900, 4_200, 0)),
        ] {
            let verdict = stopped_over(kind, vec![stream]).verdict();
            assert_eq!(verdict["verdict"], "unproven", "{kind} {what}: {verdict:#}");
            assert_eq!(certainty(&verdict, "browser_end_missing"), "unproven");
            assert!(
                !has(&verdict, "streams_open_at_stop"),
                "{kind} {what}: {verdict:#}"
            );
            assert!(codes(&verdict, "loss").is_empty(), "{what}");
            let found = cause(&verdict, "browser_end_missing");
            assert_eq!(found["streams"][0]["process_id"], 10);
            assert_eq!(found["streams"][0]["highest_sequence"], "4200");
            let message = found["message"].as_str().unwrap();
            assert!(message.contains("cannot be shown whole"), "{message}");
            assert!(message.contains("not named an exclusion"), "{message}");
        }
    }
}

#[test]
fn whole_and_unprovable_streams_under_one_stop_are_split_between_the_two_causes() {
    let verdict = stopped_over(
        "capture_stop",
        vec![
            unreported(10, 1, 50, 0),
            unreported(11, 1, 90, 2),
            unreported(12, 1, 70, 0),
            unreported(13, 5, 70, 0),
        ],
    )
    .verdict();
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    let whole = cause(&verdict, "streams_open_at_stop");
    assert_eq!(whole["count"], "2");
    let named: Vec<_> = whole["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stream| {
            (
                stream["process_id"].as_u64().unwrap(),
                stream["recorded_whole_up_to"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(named, [(10, "50".to_owned()), (12, "70".to_owned())]);
    let missing = cause(&verdict, "browser_end_missing");
    assert_eq!(missing["count"], "2");
    let ids: Vec<_> = missing["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stream| stream["process_id"].as_u64().unwrap())
        .collect();
    assert_eq!(ids, [11, 13]);
    // Without the stop on purpose, even a whole stream stays unproven.
    let mut case = Case::complete();
    case.ends = Ends {
        reported: Vec::new(),
        unreported: vec![unreported(10, 1, 50, 0)],
        end_records: 0,
    };
    case.broker_counts_ends(0);
    let verdict = case.verdict();
    assert!(!has(&verdict, "streams_open_at_stop"));
    assert_eq!(certainty(&verdict, "browser_end_missing"), "unproven");
}

#[test]
fn only_a_stop_that_leaves_the_browser_running_is_named_every_other_drain_is_not() {
    // A session end waits for the browser to close, and one that does not is unproven.
    let mut case = Case::complete();
    case.files.broker_stop = Record::Present(drained("session_end", true, 0));
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "broker_drain_incomplete"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
    // A failed read, or a record cut short, is not "the browser ran on".
    let mut case = Case::complete();
    case.files.broker_stop = Record::Present(drained("capture_stop", false, 0));
    assert!(has(&case.verdict(), "broker_drain_incomplete"));
    let mut case = Case::complete();
    case.files.broker_stop = Record::Present(drained("deadline", false, 120));
    let verdict = case.verdict();
    assert!(
        cause(&verdict, "broker_drain_incomplete")["message"]
            .as_str()
            .unwrap()
            .contains("120 bytes")
    );
    assert!(!has(&verdict, "browser_running_at_stop"));
    assert_eq!(verdict["verdict"], "unproven");
    // A browser left running does not excuse a stream that was never reported
    // when the broker was not stopped that way.
    let mut case = Case::complete();
    case.ends = Ends {
        reported: Vec::new(),
        unreported: vec![UnreportedStream {
            session: 7,
            process: 10,
            low: 1,
            high: 10,
            holes: 0,
        }],
        end_records: 0,
    };
    case.broker_counts_ends(0);
    assert_eq!(
        certainty(&case.verdict(), "browser_end_missing"),
        "unproven"
    );
}

#[test]
fn a_capture_the_browser_never_confirmed_is_not_read_as_recorded() {
    let names = [
        ("request_content", "request_content"),
        ("canvas_images", "canvas_images"),
        ("wasm_dispatch", "wasm_dispatch"),
        ("wasm_call_indirect", "wasm_call_indirect"),
        ("request_stacks", "request_stacks"),
        ("promise_stacks", "promise_stacks"),
        ("js_invocation_sites", "js_invocation"),
    ];
    for (capture, reported) in names {
        let with = |state: Option<&str>| {
            let mut case = Case::complete();
            let mut configuration = configuration();
            configuration["captures"][capture] = json!(true);
            configuration["support"][reported] = json!(state);
            case.files.configuration = Record::Present(configuration);
            case.verdict()
        };
        for state in ["unknown", "off"] {
            let verdict = with(Some(state));
            assert_eq!(
                certainty(&verdict, "capture_support_unconfirmed"),
                "unproven",
                "{capture} {state:?}"
            );
            assert_eq!(
                cause(&verdict, "capture_support_unconfirmed")["captures"],
                json!([capture])
            );
            assert_eq!(verdict["verdict"], "unproven", "{capture} {state:?}");
        }
        for state in ["on", "armed"] {
            let verdict = with(Some(state));
            assert!(
                !has(&verdict, "capture_support_unconfirmed"),
                "{capture} {state}"
            );
            assert_eq!(
                verdict["verdict"], "complete",
                "{capture} {state}: {verdict:#}"
            );
        }
        // A browser that says it lacks the capture: named, and never also "switched off".
        let verdict = with(Some("browser_unsupported"));
        assert_eq!(
            certainty(&verdict, "captures_unsupported"),
            "exclusion",
            "{capture}"
        );
        assert!(
            !has(&verdict, "capture_support_unconfirmed") && !has(&verdict, "captures_disabled")
        );
        assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    }
    // A capture that was not asked for needs no support, and a browser that
    // lacks one nobody asked for is not blamed twice.
    let mut case = Case::complete();
    let mut configuration = configuration();
    configuration["captures"]["request_stacks"] = json!(false);
    configuration["support"]["request_stacks"] = json!("browser_unsupported");
    case.files.configuration = Record::Present(configuration);
    let verdict = case.verdict();
    assert_eq!(
        cause(&verdict, "captures_unsupported")["captures"],
        json!(["request_stacks"])
    );
    assert!(!has(&verdict, "captures_disabled"));
}

#[test]
fn the_verdict_has_three_words_for_three_kinds_of_shortfall() {
    // Nothing missing.
    assert_eq!(Case::complete().verdict()["verdict"], "complete");
    // Only what was left out on purpose.
    let mut case = Case::complete();
    case.exclusions = vec![("memory-cache reuses", 1)];
    assert_eq!(case.verdict()["verdict"], "complete_with_named_exclusions");
    // Only what cannot be shown.
    let mut case = Case::complete();
    case.files.receiver_stop = Record::Absent;
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven");
    assert!(codes(&verdict, "loss").is_empty());
    // Anything proven lost wins over what is unproven.
    case.ends.reported[0] = whole(1, 100, 90, [0; 4], 0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete");
    assert_eq!(verdict["summary"]["unproven"], "1");
    assert_eq!(verdict["summary"]["losses"], "1");
    // The summary's digest and an answer with no event store use them too.
    assert_eq!(super::super::digest(&verdict)["verdict"], "incomplete");
    assert_eq!(super::super::no_store()["verdict"], "unproven");
}

#[test]
fn the_losses_a_receiver_and_a_broker_count_each_read_as_a_loss_with_their_number() {
    // The broker refused records and left a marker for fewer of them.
    let mut case = Case::complete();
    let mut stop = broker("stopped", true, "stop_signal");
    stop["counters"]["invalid"] = json!(5);
    stop["counters"]["refusals_recorded"] = json!(2);
    stop["connection"]["records_received"] = json!(106);
    case.files.broker_stop = Record::Present(stop);
    let verdict = case.verdict();
    let found = cause(&verdict, "refusals_unrecorded");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("3"))
    );
    // Refusals the store holds a record for.
    let mut case = Case::complete();
    case.totals.broker_refusals = vec![RefusalCount {
        category: "network".into(),
        reason: "payload_size",
        count: 4,
    }];
    let verdict = case.verdict();
    let found = cause(&verdict, "broker_refusals");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("4"))
    );
    // A counter that stopped counting.
    for (queue, gaps) in [(true, false), (false, true)] {
        let mut case = Case::complete();
        case.totals.queue_drops_saturated = queue;
        case.totals.sequence_gaps_saturated = gaps;
        let verdict = case.verdict();
        assert_eq!(certainty(&verdict, "counters_saturated"), "unproven");
        assert_eq!(verdict["verdict"], "unproven");
    }
    // The broker's own counters that stopped counting say so in its record.
    for flag in ["queue_drops_saturated", "sequence_gaps_saturated"] {
        let mut case = Case::complete();
        let mut stop = broker("stopped", true, "stop_signal");
        stop["counters"][flag] = json!(true);
        case.files.broker_stop = Record::Present(stop);
        let verdict = case.verdict();
        let found = cause(&verdict, "counters_saturated");
        assert_eq!(found["certainty"], "unproven", "{flag}");
        assert!(
            found["message"]
                .as_str()
                .unwrap()
                .starts_with("A broker counter"),
            "{flag}: {found}"
        );
        assert_eq!(verdict["verdict"], "unproven", "{flag}");
    }
    // Every refusal the receiver counts is an artifact that is not stored.
    for name in ["invalid", "conflicts", "io_errors", "disk_reserve"] {
        let mut case = Case::complete();
        set_receiver(&mut case, |stop| stop["refusals"][name] = json!(2));
        let verdict = case.verdict();
        let found = cause(&verdict, "artifacts_refused");
        assert_eq!(
            (found["certainty"].as_str(), found["count"].as_str()),
            (Some("loss"), Some("2")),
            "{name}"
        );
        assert_eq!(verdict["verdict"], "incomplete", "{name}");
    }
    // Sensitive artifacts withheld are a named exclusion, not that.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["refusals"]["sensitive_rejected"] = json!(2)
    });
    let verdict = case.verdict();
    assert!(!has(&verdict, "artifacts_refused"));
    assert_eq!(
        certainty(&verdict, "sensitive_artifacts_withheld"),
        "exclusion"
    );
    // A receiver that stopped abnormally, and streams the sender aborted.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["state"] = json!("failed");
        stop["clean"] = json!(false);
        stop["reason"] = json!("accept_error");
    });
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "receiver_stopped_unclean"), "unproven");
    assert_eq!(verdict["verdict"], "unproven");
    // The ones the receiver checked lost nothing, and are a named exclusion.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["streams"]["aborted"] = json!(3);
        stop["streams"]["aborted_empty"] = json!(2);
        stop["streams"]["aborted_stored"] = json!(1);
    });
    let verdict = case.verdict();
    assert_eq!(
        certainty(&verdict, "artifact_streams_not_needed"),
        "exclusion"
    );
    assert_eq!(verdict["verdict"], "complete_with_named_exclusions");
    // The rest are lost, and the receiver's names are passed on.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["streams"]["aborted"] = json!(2);
        stop["streams"]["aborted_empty"] = json!(1);
        stop["aborted_streams"] = json!([{"artifact_id": "9", "creator_event_id": "4",
            "kind": "response_body", "bytes": 12}]);
    });
    let verdict = case.verdict();
    let found = cause(&verdict, "artifact_streams_aborted");
    assert_eq!(found["count"].as_str(), Some("1"));
    assert_eq!(found["streams"][0]["artifact_id"], "9");
    assert_eq!(verdict["verdict"], "incomplete");
    // A record from before the receiver checked proves nothing.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| stop["streams"]["aborted"] = json!(2));
    let verdict = case.verdict();
    let found = cause(&verdict, "artifact_streams_aborted");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("2"))
    );
    assert_eq!(verdict["verdict"], "incomplete");
}
