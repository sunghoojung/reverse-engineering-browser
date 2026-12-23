//! A page whose process went away while its code ran is named, from what the
//! verifier says of the stream and the browser says of the process.
use super::{
    recording::{recorded, report_of, stream},
    *,
};

const CODE: &str = "rest_of_crashed_or_closed_page";
/// The places in `capture_end::REASONS`.
const PROCESS_EXIT: usize = 1;
const BROWSER_SHUTDOWN: usize = 3;

/// A whole stream of process 500 + `number` that was left inside page code.
fn left_inside(number: u64) -> Value {
    let mut stream = stream(number, true);
    stream["state"] = json!("producer_gone");
    stream["ended_in_page_code"] = json!(true);
    stream
}

/// The session of those streams, in which the browser says why each process of
/// `ends` ended.
fn session(streams: Vec<Value>, ends: &[(u32, usize)]) -> Case {
    let mut case = recorded(&report_of(streams));
    for (process, reason) in ends {
        let mut stream = whole(1, 5, 5, [0; 4], *reason);
        stream.process = *process;
        stream.spans[0].end.process = *process;
        case.ends.reported.push(stream);
        case.ends.end_records += 1;
    }
    case
}

#[test]
fn a_page_that_went_away_inside_its_code_is_named() {
    let streams = vec![left_inside(1), left_inside(2), stream(3, true)];
    let ends = [
        (501, PROCESS_EXIT),
        (502, PROCESS_EXIT),
        (503, PROCESS_EXIT),
    ];
    let verdict = session(streams, &ends).verdict();
    let found = cause(&verdict, CODE);
    assert_eq!(found["certainty"], "exclusion", "{verdict:#}");
    assert_eq!(found["count"], "2");
    let message = found["message"].as_str().unwrap();
    for word in [
        "2 processes went away",
        "process 501, main thread",
        "crashed",
    ] {
        assert!(message.contains(word), "{word}: {message}");
    }
    assert_eq!(
        found["streams"],
        json!([{"stream": "1", "process_id": "501", "thread_kind": "main thread"},
            {"stream": "2", "process_id": "502", "thread_kind": "main thread"}])
    );
    // What was recorded is all there: this is no loss.
    assert_eq!(verdict["recording"]["complete"], true);
    assert!(codes(&verdict, "loss").is_empty(), "{verdict:#}");
}

#[test]
fn a_page_the_session_ended_or_that_ended_between_tasks_is_not() {
    // The browser was closed, or its end record is not there.
    for ends in [&[(501, BROWSER_SHUTDOWN)][..], &[]] {
        let verdict = session(vec![left_inside(1)], ends).verdict();
        assert!(!has(&verdict, CODE), "{ends:?}: {verdict:#}");
    }
    // Between two tasks, and in the report of an earlier verifier.
    for said in [json!(false), Value::Null] {
        let mut one = left_inside(1);
        one["ended_in_page_code"] = said;
        let verdict = session(vec![one], &[(501, PROCESS_EXIT)]).verdict();
        assert!(!has(&verdict, CODE), "{verdict:#}");
        assert_eq!(verdict["recording"]["complete"], true);
    }
    // What is no answer is not read.
    let mut one = left_inside(1);
    one["ended_in_page_code"] = json!("yes");
    let verdict = session(vec![one], &[(501, PROCESS_EXIT)]).verdict();
    assert!(has(&verdict, "recording_report_unreadable"), "{verdict:#}");
}
