//! What a row says about who asked for its request (protocol/native-network-v3.md
//! "Request initiator stacks", version 4).
use super::*;

/// The version, state, flags and starter byte of each row's stack record, with
/// the initiator it reads as. All of them started on a document's main thread.
const ROWS: [(u8, u8, u8, u8, &str); 8] = [
    // Earlier versions record that no script ran, not what asked.
    (3, 2, 0, 0, "not_known"),
    (4, 2, 0, 0, "not_known"),
    (4, 2, 0, 1, "parser"),
    (4, 2, 0, 2, "style"),
    (4, 2, 0, 3, "module_import"),
    (4, 2, 0, 4, "script_not_held"),
    (4, 1, 0, 0, "script"),
    // Script asked for it, and the browser started it in a later task.
    (4, 1, 0x20, 0, "script"),
];

pub(super) fn starters(store: &mut Store) {
    for (at, (version, state, flags, starter, ..)) in ROWS.into_iter().enumerate() {
        let request = 60 + at as u64;
        let initiated = store.push(41, request, "request_initiated", b"GET s.test", json!({}));
        let mut stack = vec![0u8; 128];
        (stack[0], stack[2], stack[4], stack[5]) = (version, 128, state, flags);
        if state == 1 {
            (stack[32], stack[64], stack[68]) = (9, 1, 7);
            if flags == 0 {
                (stack[8], stack[12]) = (1, 1);
            } else {
                (stack[6], stack[22]) = (1, 1);
            }
        }
        (stack[80], stack[96]) = (1, starter);
        store.push(
            41,
            request,
            "request_initiator_stack",
            &stack,
            json!({"parent_event_id": initiated}),
        );
    }
}

#[test]
fn a_row_says_parser_only_when_the_parser_asked() {
    let (_root, mut index) = stopped::store(starters);
    let document = page(&mut index, "sort=capture&order=asc");
    let rows = document["requests"].as_array().unwrap();
    assert_eq!(rows.len(), ROWS.len());
    for (row, (.., initiator)) in rows.iter().zip(ROWS) {
        assert_eq!(row["initiator"], initiator);
        assert_eq!(
            row["initiator_frame"].is_object(),
            initiator == "script",
            "{row}"
        );
    }
    // The column sorts by what it shows: CSS, Module import, Not known, Parser.
    let sorted = page(&mut index, "sort=initiator&order=asc");
    let first: Vec<_> = (0..5)
        .map(|at| sorted["requests"][at]["initiator"].as_str().unwrap())
        .collect();
    let labels = ["style", "module_import", "not_known", "not_known", "parser"];
    assert_eq!(first, labels);
}
