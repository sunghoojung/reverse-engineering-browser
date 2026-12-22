use super::*;
use serde_json::json;
use std::{fs, io::Write};

fn record(id: u64) -> Vec<u8> {
    let hash = "a".repeat(64);
    let value = json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1",
        "navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0",
        "kind":"javascript","url":"https://synthetic.invalid/source.js","mime_type":"text/javascript",
        "byte_size":1,"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    format!("{value}\n").into_bytes()
}
fn lookup(root: &Path, id: &str) -> Result<Value> {
    find(root, id, Instant::now() + LOOKUP_DEADLINE)
}
/// The lookup against the records of `id` a complete scan finds: none, one, or
/// several under one ID, which a lookup refuses to choose between.
fn compare(root: &Path, id: &str) {
    let scanned = evidence::scan_artifacts(root, id);
    match lookup(root, id) {
        Ok(indexed) => assert_eq!(scanned, [indexed]),
        Err(error) if scanned.is_empty() => assert_eq!(error.status, 404),
        Err(error) => {
            assert!(scanned.len() > 1, "{error:?} for {scanned:?}");
            assert_eq!(
                (error.status, error.reason.code),
                (500, Code::ArtifactIntegrity)
            );
            assert!(error.message.contains(id), "{error:?}");
        }
    }
}
fn append(path: &Path, bytes: &[u8]) {
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

#[test]
fn digests_are_found_by_session_and_content_without_reading_records() {
    let root = tempfile::tempdir().unwrap();
    let line = |id: u64, session: &str, kind: &str, hash: &str| {
        let value = json!({"protocol_version":1,"artifact_id":id.to_string(),
            "session_id":session,"navigation_id":"1","frame_id":"1",
            "parent_artifact_id":"0","creator_event_id":"0","kind":kind,
            "url":"https://synthetic.invalid/source.js","mime_type":"text/javascript",
            "byte_size":1,"sha256":hash,"sensitive":kind == "response_body",
            "content_path":format!("blobs/{hash}.bin")});
        format!("{value}\n")
    };
    let (script, body, other) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
    fs::write(
        root.path().join("manifest.jsonl"),
        [
            line(1, "7", "javascript", &script),
            line(2, "7", "response_body", &body),
            line(3, "8", "response_body", &other),
        ]
        .concat(),
    )
    .unwrap();
    let digest = |hash: &String| <[u8; 32]>::from_hex(hash).unwrap();
    let wanted = [
        (7, digest(&script)),
        (7, digest(&body)),
        // The same digest in another session is another text.
        (7, digest(&other)),
        (8, digest(&other)),
        (8, digest(&script)),
    ];
    let found = presence(
        root.path(),
        &[Content::Source, Content::Body],
        &wanted,
        Instant::now() + LOOKUP_DEADLINE,
    )
    .unwrap();
    assert!(found.caught_up);
    let source = 1 << Content::Source as u8;
    let response = 1 << Content::Body as u8;
    assert_eq!(found.found, [source, response, 0, response, 0]);
    // Only the content asked for is looked up.
    let only_source = presence(
        root.path(),
        &[Content::Source],
        &wanted,
        Instant::now() + LOOKUP_DEADLINE,
    )
    .unwrap();
    assert_eq!(only_source.found, [source, 0, 0, 0, 0]);
}

#[test]
fn the_oldest_record_of_a_long_manifest_is_found() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.jsonl");
    let mut file = fs::File::create(&path).unwrap();
    // Past the old 10,000-row window and, with the background catch-up a
    // backend runs, without a row cap; tools/long-session-fixture covers
    // 300,000 rows through the product path.
    for id in 1..=20_001u64 {
        file.write_all(&record(id)).unwrap();
    }
    drop(file);
    while !catch_up(root.path(), Instant::now() + LOOKUP_DEADLINE).unwrap() {}
    assert_eq!(lookup(root.path(), "1").unwrap()["artifact_id"], "1");
    assert_eq!(
        lookup(root.path(), "20001").unwrap()["artifact_id"],
        "20001"
    );
    assert_eq!(lookup(root.path(), "20002").unwrap_err().status, 404);
    assert!(index_db::sidecar_path(&path, SUFFIX).exists());
}

// An artifact URL can be as long as any URL Chromium carries, 2 MiB.
#[test]
fn a_record_with_a_two_mib_url_is_found_and_listed() {
    let root = tempfile::tempdir().unwrap();
    let url = format!(
        "https://synthetic.invalid/{}",
        "a".repeat(2 * 1024 * 1024 - 26)
    );
    let mut long: Value = serde_json::from_slice(&record(2)).unwrap();
    long["url"] = json!(url);
    let manifest = [record(1), format!("{long}\n").into_bytes()].concat();
    fs::write(root.path().join("manifest.jsonl"), manifest).unwrap();
    compare(root.path(), "2");
    assert_eq!(
        evidence::find_artifact(root.path(), "2").unwrap()["url"],
        url
    );
    let filter = crate::artifact_query::ArtifactFilter::default();
    let (page, left_out) =
        crate::artifact_query::read(root.path(), &filter, crate::event_query::Cursor::Tail, 10)
            .unwrap();
    assert_eq!(left_out, 0);
    assert_eq!(page.records.len(), 2);
    assert_eq!(page.records[1]["url"], url);
}

#[cfg(unix)]
#[test]
fn appends_rewrites_replacement_and_removal_match_a_complete_scan() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.jsonl");
    let mut bytes = [record(1), record(u64::MAX)].concat();
    fs::write(&path, &bytes).unwrap();
    compare(root.path(), &u64::MAX.to_string());
    compare(root.path(), "1");
    compare(root.path(), "2");
    compare(root.path(), "01");
    append(&path, &record(2));
    compare(root.path(), "2");
    bytes.extend(record(2));
    // A same-size rewrite with restored mtime must not keep the old IDs.
    let modified = path.metadata().unwrap().modified().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap().replacen(
        "\"artifact_id\":\"1\"",
        "\"artifact_id\":\"3\"",
        1,
    );
    fs::write(&path, text).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    compare(root.path(), "3");
    compare(root.path(), "1");
    let replacement = root.path().join("replacement");
    fs::write(&replacement, &bytes).unwrap();
    fs::rename(&replacement, &path).unwrap();
    compare(root.path(), "1");
    fs::write(&path, record(1)).unwrap();
    compare(root.path(), "2");
    fs::remove_file(&path).unwrap();
    compare(root.path(), "1");
    fs::write(&path, &bytes).unwrap();
    compare(root.path(), "1");
}

/// A line that is no record, or repeats an ID, hides only that: every other
/// record is found, listed and scanned, before and after it.
#[test]
fn a_damaged_line_hides_only_itself() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.jsonl");
    let filter = crate::artifact_query::ArtifactFilter::default();
    let long = [vec![b' '; RECORD_BYTES + 1], b"\n".to_vec()].concat();
    // Damage, the lines left out of a list, and the byte range named.
    for (damage, left_out, names) in [
        (record(1), 1, false),
        (b"{\"protocol_version\":\n".to_vec(), 1, true),
        (b"{}\n".to_vec(), 1, true),
        (long, 1, true),
    ] {
        let first = record(1);
        fs::write(&path, [&first[..], &record(2), &damage].concat()).unwrap();
        for appended in [record(3), Vec::new()] {
            append(&path, &appended);
            for id in ["1", "2", "3", "4"] {
                compare(root.path(), id);
            }
        }
        assert_eq!(lookup(root.path(), "1").is_err(), !names);
        assert!(lookup(root.path(), "2").is_ok() && lookup(root.path(), "3").is_ok());
        let missing = lookup(root.path(), "4").unwrap_err();
        let start = first.len() + record(2).len();
        let range = format!("bytes {start} to {}", start + damage.len());
        assert_eq!(missing.message.contains(&range), names, "{missing:?}");
        let (page, skipped) =
            crate::artifact_query::read(root.path(), &filter, crate::event_query::Cursor::Tail, 10)
                .unwrap();
        assert_eq!((page.records.len(), skipped), (3, left_out));
        assert_eq!(
            evidence::select_artifacts(root.path(), |_| true)
                .unwrap()
                .len(),
            3
        );
        let (records, end) = evidence::manifest_from(root.path(), 0).unwrap();
        assert_eq!(records.len(), if names { 3 } else { 4 });
        assert_eq!(end, path.metadata().unwrap().len());
        let summary = summary(root.path(), 10, Instant::now() + LOOKUP_DEADLINE).unwrap();
        assert_eq!(summary.unreadable.lines, 1);
    }
}

/// The newest line can be cut off, by a crash or a full disk, at any byte.
/// What came before it is found, and the rest once it is written.
#[test]
fn a_cut_off_last_line_hides_only_itself() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.jsonl");
    let last = record(2);
    for kept in [1, 20, last.len() / 2, last.len() - 1] {
        fs::write(&path, [&record(1)[..], &last[..kept]].concat()).unwrap();
        compare(root.path(), "1");
        // A last record without only its newline is still a record.
        compare(root.path(), "2");
        let (whole, end) = (kept == last.len() - 1, path.metadata().unwrap().len());
        let torn = format!("bytes {} to {end} (the last line, cut off", record(1).len());
        let named = |lines: String| assert!(lines.contains(&torn), "{lines}");
        assert_eq!(lookup(root.path(), "2").is_ok(), whole);
        let counted = summary(root.path(), 10, Instant::now() + LOOKUP_DEADLINE).unwrap();
        assert_eq!(counted.unreadable.lines, u64::from(!whole));
        if !whole {
            named(counted.unreadable.places());
            named(lookup(root.path(), "2").unwrap_err().message);
        }
        assert_eq!(
            evidence::manifest_from(root.path(), 0).unwrap().1,
            record(1).len() as u64
        );
        append(&path, &last[kept..]);
        compare(root.path(), "2");
        assert!(lookup(root.path(), "2").is_ok());
    }
    // A long line that was cut off, which no newline can make a record.
    fs::write(&path, [record(1), vec![b'x'; RECORD_BYTES + 9]].concat()).unwrap();
    compare(root.path(), "1");
    compare(root.path(), "2");
    assert_eq!(
        evidence::select_artifacts(root.path(), |_| true)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_lookup_past_its_deadline_keeps_its_progress() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("manifest.jsonl");
    fs::write(&path, [record(1), record(2)].concat()).unwrap();
    assert_eq!(
        find(root.path(), "1", Instant::now()).unwrap_err().status,
        408
    );
    assert_eq!(lookup(root.path(), "2").unwrap()["artifact_id"], "2");
}
