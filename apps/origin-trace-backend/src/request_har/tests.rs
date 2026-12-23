use base64::Engine;
use sha2::Digest;

use super::stored::{Entry, PIECE, Stored, bytes_within};
use super::*;

mod changing_store;

/// Stores `bytes` as an artifact of `root` and returns its manifest record.
fn artifact(root: &Path, bytes: &[u8]) -> Value {
    let hash = hex::encode(sha2::Sha256::digest(bytes));
    std::fs::write(root.join(&hash), bytes).unwrap();
    json!({"artifact_id": "11", "byte_size": bytes.len(), "sha256": hash, "content_path": hash})
}

/// An entry whose request and response bodies are `bytes`, with an empty
/// string for each, and the document it has to be written as.
fn entry_of(root: &Path, bytes: &[u8]) -> (Entry, Value) {
    let artifact = artifact(root, bytes);
    let open = || Stored::open(root, &artifact).unwrap();
    let text = std::str::from_utf8(bytes);
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let document = |body: &str| match text {
        Ok(_) => json!({"request": {"method": "POST", "postData": {"mimeType": "", "text": body}},
            "response": {"content": {"size": bytes.len(), "text": body}}, "time": 1.5, "text": "é"}),
        Err(_) => {
            json!({"request": {"method": "POST", "postData": {"text": "", "_reb_base64": body}},
            "response": {"content": {"encoding": "base64", "text": body}}, "time": 1.5, "text": "é"})
        }
    };
    let entry = Entry {
        document: document(""),
        request_body: Some(open()),
        response_body: Some(open()),
        messages: None,
    };
    (entry, document(text.unwrap_or(&encoded)))
}

/// Chrome's form of a message has no place for what it took on the wire, so no
/// segment is read to find that out: one read to check each, and one to write.
#[test]
fn the_messages_of_a_websocket_are_written_from_one_read_of_each_segment() {
    use crate::websocket::{read::READS, tests::Session};
    let session = Session::open("content");
    let socket = session.socket("many-small");
    let segments = socket.parts.len();
    assert!(segments > 1);
    let before = READS.get();
    let (messages, gaps) = messages::Messages::open(
        &session.artifacts(),
        socket.connection.unwrap(),
        socket.parts,
    )
    .unwrap();
    assert!(gaps.is_empty());
    let written = serde_json::to_value(&messages).unwrap();
    messages.check().unwrap();
    assert_eq!(written.as_array().unwrap().len(), 500);
    assert_eq!(READS.get() - before, 2 * segments);
}

/// The archive has to hold the same bytes as when a body was read into memory
/// and serialized with its entry.
#[test]
fn a_body_written_from_its_artifact_is_the_text_it_has_in_memory() {
    let root = tempfile::tempdir().unwrap();
    // Every byte JSON escapes, and characters of every length in UTF-8.
    let mixed: String = (0..=0x7f_u8)
        .map(char::from)
        .chain("é€\u{2028}\u{feff}🙂\\\"/".chars())
        .cycle()
        .take(PIECE)
        .collect();
    let mut bodies: Vec<Vec<u8>> = vec![Vec::new(), b"short".to_vec(), mixed.into_bytes()];
    for size in [PIECE - 1, PIECE, PIECE + 1, 3 * PIECE - 2] {
        // A three-byte character lies across each end of a piece.
        for lead in 0..3 {
            let mut text = "a".repeat(lead);
            while text.len() + 3 <= size {
                text.push('€');
            }
            bodies.push(text.into_bytes());
        }
        // Not UTF-8 from the first byte, from the last piece, or at the very end.
        bodies.push((0..size).map(|index| (index * 7) as u8).collect());
        let mut late = vec![b'a'; size];
        late[size - 1] = 0xe2;
        bodies.push(late);
    }
    for bytes in bodies {
        let (entry, expected) = entry_of(root.path(), &bytes);
        let label = format!("{} bytes, base64 {}", bytes.len(), {
            entry.request_body.as_ref().unwrap().base64
        });
        // Twice: a body is read from its start each time.
        for _ in 0..2 {
            let written = serde_json::to_vec(&entry).unwrap();
            assert!(written == serde_json::to_vec(&expected).unwrap(), "{label}");
            entry.check().unwrap();
        }
        // A reader of texts gets a text whole, and no base64.
        let expected = match entry.request_body.as_ref().unwrap().base64 {
            true => entry.document.clone(),
            false => expected,
        };
        assert!(entry.with_texts().unwrap() == expected, "{label}");
    }
}

/// A page is ended by the size its next row would have, body and all.
#[test]
fn entries_are_measured_as_they_are_written_and_only_up_to_the_limit() {
    let root = tempfile::tempdir().unwrap();
    let mut entries = Vec::new();
    let mut size = 0;
    for bytes in [
        &b"short"[..],
        "é\n\"".as_bytes(),
        &vec![0xff; 2 * PIECE + 1],
    ] {
        let (entry, _) = entry_of(root.path(), bytes);
        size += serde_json::to_vec(&entry).unwrap().len() + 1;
        entries.push(entry);
        assert_eq!(bytes_within(&entries, size), Some(size));
        assert_eq!(bytes_within(&entries, size + 9), Some(size));
        assert_eq!(bytes_within(&entries, size - 1), None);
    }
    assert_eq!(bytes_within(&entries, size - PIECE), None);
    assert_eq!(bytes_within(&[], 0), Some(0));
    // A body that was not read to its end is not a body that failed.
    for entry in entries {
        entry.check().unwrap();
        entry.with_texts().unwrap();
    }
}

#[test]
fn a_body_that_changes_under_an_export_leaves_valid_json_and_an_error() {
    let root = tempfile::tempdir().unwrap();
    let bytes = vec![b'a'; 2 * PIECE];
    let path = root.path().join(hex::encode(sha2::Sha256::digest(&bytes)));
    for changed in [&b"cut"[..], &vec![0xff; 2 * PIECE], &vec![b'b'; 3 * PIECE]] {
        let (entry, _) = entry_of(root.path(), &bytes);
        std::fs::write(&path, changed).unwrap();
        let written = serde_json::to_vec(&entry).unwrap();
        serde_json::from_slice::<Value>(&written).expect("the entry stays valid JSON");
        let error = entry.check().unwrap_err();
        assert!(
            error.message.contains("Artifact 11 changed"),
            "{}",
            error.message
        );
        assert!(entry.with_texts().is_err());
    }
    // A store cleared under the export leaves the open bodies as they were.
    let (entry, expected) = entry_of(root.path(), &bytes);
    std::fs::remove_file(&path).unwrap();
    assert!(serde_json::to_vec(&entry).unwrap() == serde_json::to_vec(&expected).unwrap());
    entry.check().unwrap();
}

#[test]
fn monotonic_time_is_an_epoch_offset() {
    assert_eq!(iso_date(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_date(1_500_123_456_789), "1970-01-01T00:25:00.123Z");
    // 2000-03-01, past a century leap rule.
    assert_eq!(
        iso_date(951_868_800_000_000_000),
        "2000-03-01T00:00:00.000Z"
    );
}
