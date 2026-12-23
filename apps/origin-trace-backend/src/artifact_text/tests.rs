use super::*;

#[test]
fn utf8_pages_keep_characters_whole_and_count_escapes() {
    let (text, used, replaced, lone) = decode_utf8("aé".as_bytes(), 100, true, 100, true);
    assert_eq!((text.as_str(), used, replaced, lone), ("aé", 3, 0, 0));
    // A character that starts inside the page is finished from the lookahead.
    assert_eq!(decode_utf8("aé".as_bytes(), 2, false, 100, true).1, 3);
    // An incomplete character waits for the next page unless nothing follows.
    let bytes = "aé".as_bytes();
    assert_eq!(decode_utf8(&bytes[..2], 100, false, 100, true).1, 1);
    assert_eq!(decode_utf8(&bytes[..2], 100, true, 100, true).2, 1);
    // Control characters cost six JSON bytes each.
    let (_, used, _, _) = decode_utf8(&[1u8; 40], 100, true, 60, true);
    assert_eq!(used, 10);
    let (text, _, replaced, _) = decode_utf8(&[b'a', 0xff, b'b'], 100, true, 100, true);
    assert_eq!((text.as_str(), replaced), ("a\u{FFFD}b", 1));
}

#[test]
fn a_lone_surrogate_is_one_replacement_counted_apart_and_never_split_across_pages() {
    // 'a', a lone lead, a valid pair, a lone trail, 'b'.
    let bytes = b"a\xED\xA0\xBD\xF0\x9F\x98\x80\xED\xB0\x80b";
    let (text, used, replaced, lone) = decode_utf8(bytes, 100, true, 100, true);
    assert_eq!(text, "a\u{FFFD}\u{1F600}\u{FFFD}b");
    assert_eq!((used, replaced, lone), (bytes.len(), 0, 2));
    // A page that ends inside the form finishes it from the lookahead.
    let (text, used, _, lone) = decode_utf8(&bytes[..4], 2, false, 100, true);
    assert_eq!((text.as_str(), used, lone), ("a\u{FFFD}", 4, 1));
    // A form cut by the end of the window waits for the next page.
    for cut in [2usize, 3] {
        let (text, used, replaced, lone) = decode_utf8(&bytes[..cut], 100, false, 100, true);
        assert_eq!((text.as_str(), used, replaced, lone), ("a", 1, 0, 0));
    }
    // With nothing after it the cut bytes are damage, not a surrogate.
    let (text, _, replaced, lone) = decode_utf8(&bytes[..3], 100, true, 100, true);
    assert_eq!((text.as_str(), replaced, lone), ("a\u{FFFD}\u{FFFD}", 2, 0));
    // Other invalid bytes still count as replacements beside a surrogate.
    let (_, _, replaced, lone) = decode_utf8(b"\xFF\xED\xA0\x80\xFE", 100, true, 100, true);
    assert_eq!((replaced, lone), (2, 1));
}

#[test]
fn a_surrogates_form_is_damage_in_anything_but_a_script() {
    // The same bytes in a response body are invalid UTF-8, counted as such.
    let bytes = b"a\xED\xA0\xBDb";
    let (text, used, replaced, lone) = decode_utf8(bytes, 100, true, 100, false);
    assert_eq!(text, "a\u{FFFD}\u{FFFD}\u{FFFD}b");
    assert_eq!((used, replaced, lone), (bytes.len(), 3, 0));
    assert!(is_script(&json!({"kind": "javascript"})));
    assert!(!is_script(&json!({"kind": "response_body"})));
    assert!(!is_script(&json!({"kind": "wasm"})));
}

#[test]
fn search_reads_a_lone_surrogate_as_the_replacement_it_is_shown_as() {
    let stored = b"var s = '\xED\xA0\x80'; // find me";
    let (shown, lone) = lone_surrogates::display(stored);
    assert_eq!(lone, 1);
    assert_eq!(shown.len(), stored.len());
    assert_eq!(starts(&request("\u{FFFD}", false, false), &shown), [9]);
    assert_eq!(starts(&request("s = '.'", true, false), &shown), [4]);
    assert_eq!(
        starts(&request("find", false, false), &shown),
        [stored.len() - 7]
    );
    // The stored bytes are not text, so the stored form matches nothing.
    assert!(starts(&request("\u{FFFD}", false, false), stored).is_empty());
    let position = {
        let mut at = Position::default();
        at.advance(&shown, 13);
        (at.chars, at.units)
    };
    // 'var s = ' is 8, the quote 1, the surrogate 1 character and 1 UTF-16 unit.
    assert_eq!(position, (11, 11));
}

fn request(text: &str, regex: bool, match_case: bool) -> SearchRequest {
    SearchRequest {
        text: text.to_owned(),
        regex,
        match_case,
        filter: ArtifactFilter::default(),
        offset: 0,
        limit: SEARCH_MAX_LIMIT,
        credentials: Credentials::Withheld,
    }
}

fn starts(request: &SearchRequest, bytes: &[u8]) -> Vec<usize> {
    let pattern = request.pattern().unwrap();
    matches(&pattern, bytes, &AtomicBool::new(false))
        .map(|found| found.unwrap().start())
        .collect()
}

#[test]
fn literals_fold_unicode_case_and_regular_expressions_skip_empty_matches() {
    let text = "Token token TOKEN a.b axb".as_bytes();
    assert_eq!(starts(&request("token", false, false), text), [0, 6, 12]);
    assert_eq!(starts(&request("token", false, true), text), [6]);
    assert_eq!(
        starts(&request("a.b", false, false), text),
        [18],
        "pattern syntax in a literal is text"
    );
    assert_eq!(starts(&request("a.b", true, false), text), [18, 22]);
    // Unicode simple case folding, as a JavaScript `giu` Find folds: the
    // Kelvin sign is a K, and Σ folds to σ and ς.
    assert_eq!(
        starts(&request("kelvin", false, false), "\u{212A}elvin".as_bytes()),
        [0]
    );
    assert_eq!(
        starts(&request("σ", false, false), "ΣΑΣ ς".as_bytes()),
        [0, 4, 7]
    );
    // `a*` matches the empty string everywhere; only its nonempty matches count.
    assert_eq!(starts(&request("a*", true, false), b"xaaxa"), [1, 4]);
    // `^` and `$` are line anchors.
    assert_eq!(starts(&request("^b", true, false), b"ab\nbc\nb"), [3, 6]);
    // Invalid UTF-8 never stops a search.
    assert_eq!(
        starts(&request("ok", false, false), b"\xff\xfeok\x80ok"),
        [2, 5]
    );
    for refused in ["", "a\nb", "a\rb", "a\u{2028}b"] {
        assert!(SearchRequest::query(refused).is_err(), "{refused:?}");
    }
    assert!(
        SearchRequest::query(&"x".repeat(100_000)).is_ok(),
        "a literal of any length"
    );
    assert!(request("(", true, false).pattern().is_err());
    assert!(request("(", false, false).pattern().is_ok());
}

#[test]
fn positions_continue_along_one_line_and_count_utf16_like_the_editor() {
    let mut bytes = "a😀b\nxé\u{FEFF}c".as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\xffd\ne");
    let mut at = Position::default();
    at.advance(&bytes, 5); // "b" after the astral character
    assert_eq!((at.line, at.chars, at.units), (0, 2, 3));
    let c = bytes.iter().position(|byte| *byte == b'c').unwrap();
    at.advance(&bytes, c);
    assert_eq!(
        (at.line, at.chars, at.units),
        (1, 3, 3),
        "a kept BOM is one unit"
    );
    let d = bytes.iter().position(|byte| *byte == b'd').unwrap();
    at.advance(&bytes, d);
    assert_eq!(
        (at.line, at.chars, at.units),
        (1, 6, 6),
        "each invalid byte is one U+FFFD"
    );
    at.advance(&bytes, bytes.len() - 1);
    assert_eq!((at.line, at.line_start, at.chars), (2, bytes.len() - 1, 0));
    assert_eq!(measure("😀".as_bytes()), (1, 2));
}

#[test]
fn rows_clip_context_on_one_long_line_and_show_the_start_of_a_long_match() {
    let line = format!("{}needle{}", "x".repeat(400), "y".repeat(400));
    let artifact = json!({"artifact_id":"1","session_id":"1","kind":"javascript"});
    let start = 400;
    let mut at = Position::default();
    at.advance(line.as_bytes(), start);
    let row = match_row(&artifact, line.as_bytes(), &at, start, start + 6);
    assert_eq!(row["before"], "x".repeat(SNIPPET_BYTES));
    assert_eq!(row["after"], "y".repeat(SNIPPET_BYTES));
    assert_eq!(
        (
            row["clipped_before"].as_bool(),
            row["clipped_after"].as_bool()
        ),
        (Some(true), Some(true))
    );
    assert_eq!(
        (
            row["line"].as_u64(),
            row["column"].as_u64(),
            row["utf16_column"].as_u64()
        ),
        (Some(1), Some(401), Some(401))
    );
    let row = match_row(&artifact, line.as_bytes(), &at, start, line.len());
    assert_eq!(row["match"].as_str().unwrap().len(), MATCH_TEXT_BYTES);
    assert_eq!(
        (
            row["match_complete"].as_bool(),
            row["byte_length"].as_u64(),
            row["utf16_length"].as_u64()
        ),
        (Some(false), Some(406), Some(406))
    );
    let short = "  const a = fetch(b);\nnext";
    let mut at = Position::default();
    at.advance(short.as_bytes(), 12);
    let row = match_row(&artifact, short.as_bytes(), &at, 12, 17);
    assert_eq!(
        (row["before"].as_str(), row["after"].as_str()),
        (Some("const a = "), Some("(b);"))
    );
    assert_eq!(
        (
            row["clipped_before"].as_bool(),
            row["clipped_after"].as_bool()
        ),
        (Some(false), Some(false))
    );
}

#[test]
fn the_in_flight_budget_lets_one_file_of_any_size_through() {
    let budget = Budget {
        held: Mutex::new(0),
        freed: Condvar::new(),
    };
    let cancelled = AtomicBool::new(false);
    let huge = budget.take(IN_FLIGHT_BYTES * 4, &cancelled).unwrap();
    drop(huge);
    let first = budget.take(IN_FLIGHT_BYTES - 1, &cancelled).unwrap();
    thread::scope(|scope| {
        let waiting = scope.spawn(|| budget.take(2, &cancelled).map(|held| held.1));
        thread::sleep(Duration::from_millis(100));
        assert!(
            !waiting.is_finished(),
            "a second file waits while the budget is spent"
        );
        drop(first);
        assert_eq!(waiting.join().unwrap().unwrap(), 2);
    });
    let _held = budget.take(IN_FLIGHT_BYTES, &cancelled).unwrap();
    cancelled.store(true, Ordering::Relaxed);
    assert_eq!(budget.take(1, &cancelled).err().unwrap().status, 499);
}
