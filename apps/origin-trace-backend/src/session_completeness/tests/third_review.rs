//! The cases of the third independent review: artifacts the events name that
//! no manifest entry holds, line counts against the stop record, a stream that
//! starts late, a verdict over an index that is behind, a configuration that
//! does not say, records the category mask turned away, and the counts that
//! are off by exactly one.
use super::*;
use crate::session_completeness::artifact_store::{Contents, Ids};

fn set_broker(case: &mut Case, change: impl FnOnce(&mut Value)) {
    let mut stop = broker("stopped", true, "stop_signal");
    change(&mut stop);
    case.files.broker_stop = Record::Present(stop);
}

fn set_receiver(case: &mut Case, change: impl FnOnce(&mut Value)) {
    let mut stop = receiver("stopped", true);
    change(&mut stop);
    case.files.receiver_stop = Record::Present(stop);
}

fn names(named: u64, stored: u64, failed: u64, unaccounted: u64) -> ArtifactNames {
    ArtifactNames {
        named,
        stored,
        failed,
        answered_late: 0,
        unaccounted,
        examples: (1..=unaccounted.min(8)).map(|id| 100 + id).collect(),
        texts: ScriptTexts::default(),
    }
}

fn certainty<'a>(verdict: &'a Value, code: &str) -> &'a str {
    cause(verdict, code)["certainty"].as_str().unwrap()
}

#[test]
fn an_artifact_the_events_name_that_nothing_holds_is_a_loss() {
    let mut case = Case::complete();
    case.names = Some(names(5, 2, 0, 3));
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let found = cause(&verdict, "artifact_ids_unaccounted");
    assert_eq!(found["certainty"], "loss");
    assert_eq!(found["count"], "3");
    assert_eq!(found["examples"], json!(["101", "102", "103"]));
    assert_eq!(verdict["receiver"]["artifact_ids"]["named"], "5");
    // Exactly one is one: no count is rounded or allowed.
    case.names = Some(names(3, 2, 0, 1));
    assert_eq!(
        cause(&case.verdict(), "artifact_ids_unaccounted")["count"],
        "1"
    );
    // Every id held, or explained by a failure event, is not a cause.
    case.names = Some(names(5, 2, 3, 0));
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "complete", "{verdict:#}");
    assert_eq!(verdict["receiver"]["artifact_ids"]["failed"], "3");
    // Ids that could not be compared say nothing.
    case.names = None;
    assert!(!has(&case.verdict(), "artifact_ids_unaccounted"));
}

/// A `script_compiled` record names its text by digest, so no artifact id is
/// missing when the text never arrived.
#[test]
fn a_script_text_the_records_name_that_nothing_holds_is_a_loss() {
    let texts = |missing, unchecked| {
        Some(ArtifactNames {
            texts: ScriptTexts { missing, unchecked },
            ..names(5, 5, 0, 0)
        })
    };
    let mut case = Case::complete();
    case.names = texts(1, 0);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    let found = cause(&verdict, "script_text_missing");
    assert_eq!(found["certainty"], "loss");
    assert_eq!(found["count"], "1");
    // One that was not looked up is neither lost nor there.
    case.names = texts(0, 2);
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_eq!(cause(&verdict, "script_text_unchecked")["count"], "2");
    // Texts are still arriving while the capture runs, and a lost channel is
    // a loss of its own.
    case.names = texts(1, 2);
    let quiet = |case: &Case| {
        let verdict = case.verdict();
        !has(&verdict, "script_text_missing") && !has(&verdict, "script_text_unchecked")
    };
    case.connected = true;
    assert!(quiet(&case));
    case.connected = false;
    assert!(!quiet(&case));
    case.totals.named_gaps.push(NamedGap {
        category: "artifact".to_owned(),
        reason: "artifact_channel_lost".to_owned(),
        count: 1,
    });
    assert!(quiet(&case));
}

#[test]
fn what_the_receiver_counts_as_refused_or_unfinished_explains_that_many_ids_only() {
    let mut case = Case::complete();
    case.names = Some(names(6, 2, 0, 4));
    // Three refused and one stream left open: all four are the receiver's own
    // causes, and nothing is counted twice.
    set_receiver(&mut case, |stop| {
        stop["refusals"]["invalid"] = json!(3);
        stop["streams"]["open_at_stop"] = json!(1);
    });
    let verdict = case.verdict();
    assert!(!has(&verdict, "artifact_ids_unaccounted"), "{verdict:#}");
    assert!(has(&verdict, "artifacts_refused"));
    // One more id than the receiver can account for is a loss of its own.
    case.names = Some(names(7, 2, 0, 5));
    let verdict = case.verdict();
    assert_eq!(
        cause(&verdict, "artifact_ids_unaccounted")["count"],
        "1",
        "{verdict:#}"
    );
    assert_eq!(
        cause(&verdict, "artifact_ids_unaccounted")["receiver_accounted"],
        "4"
    );
}

#[test]
fn a_lost_artifact_channel_or_a_running_capture_explains_the_ids() {
    let mut case = Case::complete();
    case.names = Some(names(5, 2, 0, 3));
    case.totals.named_gaps.push(NamedGap {
        category: "artifact".to_owned(),
        reason: "artifact_channel_lost".to_owned(),
        count: 1,
    });
    let verdict = case.verdict();
    assert!(!has(&verdict, "artifact_ids_unaccounted"), "{verdict:#}");
    assert_eq!(
        verdict["receiver"]["artifact_ids"]["explained_by"],
        "artifact_channel_lost"
    );
    assert!(has(&verdict, "named_gap"));
    // Transfers are in flight while the capture runs.
    let mut case = Case::complete();
    case.names = Some(names(5, 2, 0, 3));
    case.connected = true;
    let verdict = case.verdict();
    assert!(!has(&verdict, "artifact_ids_unaccounted"), "{verdict:#}");
    assert_eq!(verdict["receiver"]["artifact_ids"]["compared"], false);
}

#[test]
fn a_store_whose_lines_differ_from_the_brokers_count_is_named_by_how() {
    // The bytes agree and one line is gone (or one was added): the stop
    // record's own line count is what shows it.
    let mut case = Case::complete();
    case.totals.lines = 100;
    let verdict = case.verdict();
    let found = cause(&verdict, "store_lines_missing");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("1"))
    );
    assert_eq!(verdict["verdict"], "incomplete");
    let mut case = Case::complete();
    case.totals.lines = 102;
    let verdict = case.verdict();
    let found = cause(&verdict, "store_lines_extra");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("unproven"), Some("1"))
    );
    assert_eq!(verdict["verdict"], "unproven");
    // Not read while the bytes differ (another cause names that), after a
    // clear, or while the index has not reached the end of the store.
    let mut case = Case::complete();
    case.totals.lines = 100;
    case.files.events_bytes = Some(1001);
    assert!(!has(&case.verdict(), "store_lines_missing"));
    let mut case = Case::complete();
    case.totals.lines = 100;
    case.files.clears = Some(Clears {
        clears: 1,
        event_bytes: 0,
        damaged: false,
    });
    assert!(!has(&case.verdict(), "store_lines_missing"));
    let mut case = Case::complete();
    case.totals.lines = 50;
    case.index.caught_up = false;
    case.index.indexed_to = 500;
    assert!(!has(&case.verdict(), "store_lines_missing"));
}

#[test]
fn the_brokers_own_counts_must_agree_with_each_other_and_with_the_stored_refusals() {
    let mut case = Case::complete();
    set_broker(&mut case, |stop| {
        stop["counters"]["accepted"] = json!(100);
        stop["connection"]["records_received"] = json!(100);
    });
    let verdict = case.verdict();
    assert_eq!(
        certainty(&verdict, "broker_line_counts_disagree"),
        "unproven"
    );
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    // A refusal the broker stored and the store does not hold.
    let mut case = Case::complete();
    set_broker(&mut case, |stop| {
        stop["counters"]["accepted"] = json!(100);
        stop["counters"]["refusals_recorded"] = json!(1);
        stop["counters"]["invalid"] = json!(1);
        stop["connection"]["records_received"] = json!(101);
    });
    let verdict = case.verdict();
    assert_eq!(certainty(&verdict, "refusal_records_differ"), "unproven");
    assert!(!has(&verdict, "broker_line_counts_disagree"), "{verdict:#}");
    // One that matches reads whole.
    case.totals.broker_refusals = vec![RefusalCount {
        category: "canvas".to_owned(),
        reason: "validation",
        count: 1,
    }];
    assert!(!has(&case.verdict(), "refusal_records_differ"));
}

#[test]
fn a_duplicate_identity_is_never_read_as_complete() {
    let mut case = Case::complete();
    case.totals.duplicate_identities = 1;
    let verdict = case.verdict();
    let found = cause(&verdict, "duplicate_event_identity");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("unproven"), Some("1"))
    );
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
}

#[test]
fn a_stream_whose_first_span_starts_above_one_is_unproven() {
    let mut case = Case::complete();
    case.ends.reported = vec![whole(5, 100, 96, [0; 4], 0)];
    let verdict = case.verdict();
    let found = cause(&verdict, "stream_starts_late");
    assert_eq!(found["certainty"], "unproven");
    assert_eq!(found["streams"][0]["first_sequence"], "5");
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    // Number 2 is above 1 as well: no tolerance.
    case.ends.reported = vec![whole(2, 100, 99, [0; 4], 0)];
    assert!(has(&case.verdict(), "stream_starts_late"));
    // A stream that starts at 1 is whole, and a later span may start anywhere.
    case.ends.reported = vec![whole(1, 100, 100, [0; 4], 0)];
    assert!(!has(&case.verdict(), "stream_starts_late"));
}

#[test]
fn an_index_that_is_behind_reports_only_that_and_what_the_files_say() {
    let mut case = Case::complete();
    // Nothing computed from the part of the store not indexed: not a missing
    // end record, not the broker's end records short, not a stream's ledger.
    case.ends = Ends::default();
    case.totals.lines = 3;
    case.totals.malformed_lines = 2;
    case.totals.duplicate_identities = 1;
    case.names = None;
    case.index.caught_up = false;
    case.index.indexed_to = 300;
    case.index.scanned_to = 300;
    case.exclusions = vec![(REUSES, 4)];
    let verdict = case.verdict();
    let codes: Vec<_> = verdict["causes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cause| cause["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["index_behind"], "{verdict:#}");
    // What the files prove is still said: a loss in a stop record stands.
    set_broker(&mut case, |stop| stop["counters"]["expired"] = json!(2));
    let verdict = case.verdict();
    assert_eq!(verdict["verdict"], "incomplete", "{verdict:#}");
    assert!(has(&verdict, "records_expired") && has(&verdict, "index_behind"));
    assert!(!has(&verdict, "malformed_records"));
    // Once caught up the same session says what the events say.
    case.index.caught_up = true;
    case.index.indexed_to = 1000;
    assert!(has(&case.verdict(), "malformed_records"));
}

#[test]
fn a_blob_that_could_not_be_read_back_is_a_cause_not_a_pass() {
    let mut case = Case::complete();
    case.files.artifact_store.deep = Some(Pass {
        entries: 2,
        changed: 1,
        done: true,
        first: Some("artifact 2 names blob ab, which cannot be read back".to_owned()),
        ..Pass::default()
    });
    let verdict = case.verdict();
    let found = cause(&verdict, "artifact_blobs_unreadable");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("unproven"), Some("1"))
    );
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    // A blob both reads found changed is named once, by its own cause.
    case.files.artifact_store.scan.changed = 1;
    assert!(!has(&case.verdict(), "artifact_blobs_unreadable"));
    assert_ne!(case.files.artifact_store.contents(), Contents::Checked);
}

#[test]
fn a_configuration_that_does_not_say_is_unreadable_never_complete() {
    type Damage = fn(&mut Value);
    let broken: [(&str, Damage); 9] = [
        ("empty captures", |c| c["captures"] = json!({})),
        ("empty limits", |c| c["limits"] = json!({})),
        ("empty support", |c| c["support"] = json!({})),
        ("a capture that is not a boolean", |c| {
            c["captures"]["request_content"] = json!("yes");
        }),
        ("a limit of the wrong type", |c| {
            c["limits"]["wasm_samples_per_function"] = json!([1]);
        }),
        ("a support state nobody writes", |c| {
            c["support"]["request_content"] = json!("maybe");
        }),
        ("a mask that is not a number", |c| {
            c["category_mask"] = json!("all")
        }),
        ("a mask that disagrees with its flag", |c| {
            c["category_mask_complete"] = json!(false);
        }),
        ("a duration of the wrong type", |c| {
            c["duration_seconds"] = json!("30")
        }),
    ];
    for (name, change) in broken {
        let mut case = Case::complete();
        let mut configuration = configuration();
        change(&mut configuration);
        case.files.configuration = Record::Present(configuration);
        let verdict = case.verdict();
        assert_eq!(
            certainty(&verdict, "configuration_unreadable"),
            "unproven",
            "{name}"
        );
        assert_eq!(verdict["verdict"], "unproven", "{name}: {verdict:#}");
    }
    // A configuration that says no receiver ran, over a receiver's own files.
    let mut case = Case::complete();
    case.files.configuration = Record::Present({
        let mut configuration = configuration();
        configuration["artifact_receiver"] = json!(false);
        configuration
    });
    let verdict = case.verdict();
    assert_eq!(
        certainty(&verdict, "configuration_contradicts_store"),
        "unproven"
    );
    assert_eq!(verdict["verdict"], "unproven", "{verdict:#}");
    assert_ne!(verdict["receiver"]["state"], "not_used");
}

#[test]
fn records_the_category_mask_turned_away_are_not_also_a_loss() {
    let mut case = Case::complete();
    // The ledger holds 95 of 100 and the broker's mask turned away five.
    case.ends.reported = vec![whole(1, 100, 95, [0; 4], 0)];
    set_broker(&mut case, |stop| {
        stop["counters"]["category_rejected"] = json!(5);
        stop["connection"]["records_received"] = json!(106);
    });
    let verdict = case.verdict();
    assert!(!has(&verdict, "stream_records_missing"), "{verdict:#}");
    assert_eq!(certainty(&verdict, "category_mask"), "exclusion");
    assert_eq!(
        verdict["verdict"], "complete_with_named_exclusions",
        "{verdict:#}"
    );
    // One more missing than the mask accounts for is a loss of that one.
    case.ends.reported = vec![whole(1, 100, 94, [0; 4], 0)];
    let verdict = case.verdict();
    let found = cause(&verdict, "stream_records_missing");
    assert_eq!(found["count"], "1", "{verdict:#}");
    assert_eq!(found["explained_by_category_mask"], "5");
    assert_eq!(verdict["verdict"], "incomplete");
}

#[test]
fn a_count_that_is_off_by_exactly_one_is_a_cause_everywhere() {
    // One event of a stream the browser issued and the store lacks.
    let mut case = Case::complete();
    case.ends.reported = vec![whole(1, 100, 99, [0; 4], 0)];
    let verdict = case.verdict();
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "1");
    assert_eq!(verdict["verdict"], "incomplete");
    // One record the broker read that none of its counters accounts for.
    let mut case = Case::complete();
    set_broker(&mut case, |stop| {
        stop["connection"]["records_received"] = json!(102);
    });
    let verdict = case.verdict();
    assert_eq!(cause(&verdict, "broker_records_unaccounted")["count"], "1");
    assert_eq!(verdict["verdict"], "incomplete");
    // One artifact the receiver accepted that the manifest does not list, with
    // the manifest as long as the receiver said.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 3, "manifest_bytes": 1000});
    });
    let verdict = case.verdict();
    let found = cause(&verdict, "artifact_manifest_short");
    assert_eq!(
        (found["certainty"].as_str(), found["count"].as_str()),
        (Some("loss"), Some("1"))
    );
    // And one more than the receiver accepted is not read as whole either.
    let mut case = Case::complete();
    set_receiver(&mut case, |stop| {
        stop["artifacts"] = json!({"accepted": 1, "manifest_bytes": 1000});
    });
    let verdict = case.verdict();
    assert!(!has(&verdict, "artifact_manifest_short"));
}

#[test]
fn ids_are_shared_not_copied_and_listed_in_order() {
    let ids = Ids::from(vec![3, 1, 2]);
    let again = ids.clone();
    assert_eq!(again.as_slice(), [3, 1, 2]);
    assert!(std::ptr::eq(ids.as_slice(), again.as_slice()));
}
