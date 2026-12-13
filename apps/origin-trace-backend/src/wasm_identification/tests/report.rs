//! The report as a whole: cancellation at every phase, pages that fit the
//! inline limit, custom section caps, omissions counted once, and evidence
//! ordered by strength.
use super::super::module::Segment;
use super::*;

#[test]
fn every_phase_stops_when_the_request_is_cancelled() {
    let quarter = raw::words(&wasm_constants::SHA256_K[..4]);
    let segment_bytes = quarter.repeat(4096);
    let segment = Segment {
        index: 0,
        data: &segment_bytes,
        data_offset: 0,
        address: Some(1024),
    };
    let scan = wasm_constants::scan_data(&segment_bytes, &mut || false);
    assert_eq!(scan.runs.len(), 4096);
    let (running, cancelled) = (AtomicBool::new(false), AtomicBool::new(true));
    let mut late = Candidates::default();
    let error = cluster(scan.runs.clone(), &segment, &cancelled, &mut late).unwrap_err();
    assert_eq!(error.status, 499);
    let mut timely = Candidates::default();
    cluster(scan.runs, &segment, &running, &mut timely).unwrap();
    assert_eq!(timely.kept.len(), 4096);
    assert_eq!(
        suppress_data(timely.kept, &cancelled).err().unwrap().status,
        499
    );
    let bytes = raw::module(&[
        raw::memory(2),
        raw::data(&[(1024, quarter.repeat(64))]),
        raw::names(&[(0, "malloc".into())]),
    ]);
    let Err(error) = Report::build(&bytes, &cancelled) else {
        panic!("a cancelled report was built");
    };
    assert_eq!(error.status, 499, "{}", error.message);
}

#[test]
fn every_page_fits_the_mcp_inline_limit() {
    // 130 data matches, and 1200 functions that each name all of them,
    // hold the golden ratio and carry a long label.
    let quarter = raw::words(&wasm_constants::SHA256_K[..4]);
    let mut segment = Vec::new();
    let mut body = Vec::new();
    for index in 0..130u32 {
        segment.extend(&quarter);
        segment.extend([0u8; 16]);
        body.extend(raw::i32_const(65_536 + index * 32));
    }
    for _ in 0..8 {
        body.extend(raw::i32_const(0x9e37_79b9));
    }
    let mut sections = raw::functions(1200, &body);
    sections.insert(2, raw::memory(2));
    sections.push(raw::data(&[(65_536, segment)]));
    let names = (0..1200u32)
        .map(|index| (index, format!("emscripten_{}{index}", "x".repeat(90))))
        .collect::<Vec<_>>();
    sections.push(raw::names(&names));
    let bytes = raw::module(&sections);
    let mut offset = 0;
    let mut rows = 0;
    loop {
        let mut page = identify(&bytes, offset, SUGGESTION_PAGE).unwrap();
        page["artifact_id"] = json!("18446744073709551615");
        page["sha256"] = json!("f".repeat(64));
        // reb-api mcp inlines a result only when both forms fit.
        let compact = serde_json::to_vec(&page).unwrap().len();
        let pretty = serde_json::to_string_pretty(&page).unwrap().len();
        assert!(
            compact <= 131_072 && pretty <= 131_072,
            "page at {offset}: {compact} compact and {pretty} pretty bytes"
        );
        rows += page["functions"]["suggestion_window"]["rows"]
            .as_u64()
            .unwrap();
        match page["functions"]["suggestion_window"]["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert_eq!(rows, 1200);
    assert!(offset > 0, "the rows took more than one page");
}

#[test]
fn feature_and_producer_caps_hold_across_every_section() {
    let many_features = (0..3000)
        .map(|_| custom("target_features", &features(32)))
        .collect::<Vec<_>>();
    let report = identify(&raw::module(&many_features), 0, 16).unwrap();
    assert_eq!(
        report["toolchain"]["target_features"]
            .as_array()
            .unwrap()
            .len(),
        MAX_FEATURES
    );
    assert_eq!(
        report["toolchain"]["custom_sections"]
            .as_array()
            .unwrap()
            .len(),
        MAX_CUSTOM_SECTIONS
    );
    let lines = omission_lines(&report);
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Target feature limit of 32"))
    );
    assert!(serde_json::to_vec(&report).unwrap().len() < 16_384);

    let values = (0..17)
        .map(|index| format!("tool{index}"))
        .collect::<Vec<_>>();
    let values = values.iter().map(String::as_str).collect::<Vec<_>>();
    let mut many_producers = (0..2000)
        .map(|_| producers_section("processed-by", &values))
        .collect::<Vec<_>>();
    // A toolchain named only by the last section is still concluded.
    many_producers.push(producers_section("language", &["Rust"]));
    let report = identify(&raw::module(&many_producers), 0, 16).unwrap();
    assert_eq!(
        report["toolchain"]["producers"].as_array().unwrap().len(),
        MAX_PRODUCERS
    );
    assert_eq!(conclusion(&report, "rust").unwrap()["confidence"], "high");
    let lines = omission_lines(&report);
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Producer limit of 16"))
    );
}

#[test]
fn target_features_sections_past_the_cap_are_not_read() {
    // Once 32 features are listed, later sections are skipped unread, so
    // a malformed one after them is never parsed or reported.
    let mut sections = vec![custom("target_features", &features(32))];
    sections.extend((0..100).map(|_| custom("target_features", &[0x80])));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let lines = omission_lines(&report);
    assert!(
        !lines.iter().any(|line| line.contains("malformed")),
        "{lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Target feature limit of 32")),
        "{lines:#?}"
    );
}

#[test]
fn strong_evidence_displaces_weak_evidence_in_a_full_list() {
    let mut names = (0..8u32)
        .map(|index| (index, format!("core::fmt::f{index}")))
        .collect::<Vec<_>>();
    names.push((8, "core::fmt::write::h0123456789abcdef".into()));
    let mut sections = raw::functions(9, &[]);
    sections.push(raw::names(&names));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let rust = conclusion(&report, "rust").unwrap();
    assert_eq!(rust["confidence"], "high");
    assert_eq!(rust["evidence_count"], 9);
    assert_eq!(rust["evidence"][0]["confidence"], "high", "{rust:#}");
}

#[test]
fn many_malformed_sections_make_one_counted_omission() {
    let sections = (0..70_000)
        .map(|_| custom("target_features", &[0x80]))
        .collect::<Vec<_>>();
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let lines = omission_lines(&report);
    assert!(lines.len() <= 3, "{lines:#?}");
    assert!(
        lines.contains(
            &"A target_features section is malformed; it was not read. (70000 times)".to_owned()
        ),
        "{lines:#?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Custom section limit of 32 reached")),
        "{lines:#?}"
    );
    assert!(serde_json::to_vec(&report).unwrap().len() < 16_384);
}

#[test]
fn reading_and_custom_sections_stop_when_cancelled() {
    // Enough imports to reach the reader's poll, which runs every 4096 records.
    let imports = (0..5000)
        .map(|index| {
            [
                raw::name("env"),
                raw::name(&format!("f{index}")),
                vec![0, 0],
            ]
            .concat()
        })
        .collect::<Vec<_>>();
    let bytes = raw::module(&[
        raw::section(1, &[1, 0x60, 0, 0]),
        raw::section(2, &raw::vector(&imports)),
    ]);
    let cancelled = AtomicBool::new(true);
    assert_eq!(read_module(&bytes, &cancelled).err().unwrap().status, 499);
    let report = identify(&bytes, 0, 16).unwrap();
    assert_eq!(report["functions"]["imported_functions"], 5000);
    let sections = (0..4)
        .map(|_| custom("target_features", &features(2)))
        .collect::<Vec<_>>();
    let Err(error) = Report::build(&raw::module(&sections), &cancelled) else {
        panic!("a cancelled report was built");
    };
    assert_eq!(error.status, 499);
}

#[test]
fn the_strongest_evidence_comes_first() {
    let imports = raw::vector(&[
        [raw::name("env"), raw::name("invoke_vi"), vec![0, 0]].concat(),
        [raw::name("env"), raw::name("invoke_ii"), vec![0, 0]].concat(),
    ]);
    let exports = raw::vector(&[[raw::name("emscripten_stack_init"), vec![0, 2]].concat()]);
    let mut sections = raw::functions(1, &[]);
    sections.insert(1, raw::section(2, &imports));
    sections.insert(3, raw::section(7, &exports));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let emscripten = conclusion(&report, "emscripten").unwrap();
    assert_eq!(emscripten["confidence"], "high");
    assert_eq!(
        emscripten["evidence"][0]["confidence"], "high",
        "{emscripten:#}"
    );
    assert_eq!(emscripten["evidence"][0]["record"], "export");
}
