//! `excluded_events` of a stream end: numbers the browser left out on purpose
//! by a session rule. They close the ledger, they are a named exclusion only
//! where the session holds an exclusion record for the process, and they never
//! hide a loss.
use super::*;

/// Stream 10 of session 7 issued 1 to 100 and the store holds `stored` of
/// them; `excluded` more were left out by a session rule.
fn excluding(case: &mut Case, stored: u64, excluded: u64) {
    let mut stream = whole(1, 100, stored, [0; 4], 0);
    stream.spans[0].end.excluded = excluded;
    case.ends.reported = vec![stream];
}

fn word(verdict: &Value) -> &str {
    verdict["verdict"].as_str().unwrap()
}

#[test]
fn excluded_events_with_an_exclusion_record_are_a_named_exclusion() {
    let mut case = Case::complete();
    excluding(&mut case, 90, 10);
    case.exclusion_record(10, 10);
    let verdict = case.verdict();
    assert_eq!(
        word(&verdict),
        "complete_with_named_exclusions",
        "{verdict:#}"
    );
    let found = cause(&verdict, "events_excluded");
    assert_eq!(found["certainty"], "exclusion");
    assert_eq!(found["count"], "10");
    assert_eq!(found["streams"][0]["process_id"], 10);
    // The ledger closes: nothing is missing, and the span says what it held.
    assert!(!has(&verdict, "stream_records_missing"), "{verdict:#}");
    let span = &verdict["streams"]["listed"][0]["spans"][0];
    assert_eq!(
        (span["excluded"].as_str(), span["missing"].as_str()),
        (Some("10"), Some("0"))
    );
    assert_eq!(verdict["summary"]["losses"], "0");
    assert_eq!(verdict["summary"]["unproven"], "0");
}

#[test]
fn excluded_events_without_an_exclusion_record_are_unproven_not_an_exclusion() {
    let mut case = Case::complete();
    excluding(&mut case, 90, 10);
    let verdict = case.verdict();
    assert_eq!(word(&verdict), "unproven", "{verdict:#}");
    let found = cause(&verdict, "events_excluded_unbacked");
    assert_eq!(found["certainty"], "unproven");
    assert_eq!(found["count"], "10");
    assert!(!has(&verdict, "events_excluded"));
    // The numbers are still accounted for, so nothing is called missing.
    assert!(!has(&verdict, "stream_records_missing"));
    // A record of another process, of another session, or one carried by
    // another stream than the one that carries the end record, backs nothing.
    for held in [(7, 10, 11), (8, 10, 10), (7, 11, 10)] {
        let mut case = Case::complete();
        excluding(&mut case, 90, 10);
        case.exclusion_records.insert(
            held,
            vec![ExclusionCount {
                class: "extension_worker",
                unit: "requests",
                count: 12,
            }],
        );
        let verdict = case.verdict();
        assert_eq!(word(&verdict), "unproven", "{held:?}: {verdict:#}");
        assert!(has(&verdict, "events_excluded_unbacked"), "{held:?}");
    }
}

#[test]
fn excluded_events_never_hide_a_loss_or_read_as_plain_complete() {
    // Ten numbers excluded and ten more missing from the store.
    let mut case = Case::complete();
    excluding(&mut case, 80, 10);
    case.exclusion_record(10, 10);
    let verdict = case.verdict();
    assert_eq!(word(&verdict), "incomplete", "{verdict:#}");
    assert_eq!(cause(&verdict, "stream_records_missing")["count"], "10");
    assert_eq!(cause(&verdict, "events_excluded")["count"], "10");
    // More excluded than were issued cannot all be true.
    let mut case = Case::complete();
    excluding(&mut case, 100, 5);
    case.exclusion_record(10, 10);
    let verdict = case.verdict();
    assert_eq!(cause(&verdict, "stream_ledger_overclaims")["count"], "5");
    assert_ne!(word(&verdict), "complete");
    assert_ne!(word(&verdict), "complete_with_named_exclusions");
    // No excluded events and no record: nothing to say.
    let mut case = Case::complete();
    excluding(&mut case, 100, 0);
    case.exclusion_record(10, 10);
    let verdict = case.verdict();
    assert_eq!(word(&verdict), "complete", "{verdict:#}");
    assert!(!has(&verdict, "events_excluded"));
}

#[test]
fn excluded_events_are_summed_over_every_span_of_a_process() {
    let mut case = Case::complete();
    let (mut first, mut second) = (
        span(1, 50, 45, [0; 4], 5, 900),
        span(52, 101, 48, [0; 4], 0, 901),
    );
    first.end.excluded = 5;
    second.end.excluded = 2;
    case.ends.reported = vec![stream_of(vec![first, second], vec![], 0)];
    case.ends.end_records = 2;
    case.broker_counts_ends(2);
    case.exclusion_record(10, 10);
    let verdict = case.verdict();
    assert_eq!(
        cause(&verdict, "events_excluded")["count"],
        "7",
        "{verdict:#}"
    );
}
