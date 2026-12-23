//! A complete recording of two threads, protocol/native-recording-stream-v1.md.
use super::detector::SECRET;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A stream V8 wrote for a program of its own tests: eight functions of one
/// script, whose text the stream holds, and the Wasm they call.
const V8_STREAM: &[u8] =
    include_bytes!("../../../src/recording_stream/tests/vectors/v8-version1-stream.words");

/// The br_table indexes one run of the module's interpreter took: every
/// handler, then the default that leaves the loop.
const TAKEN: [u64; 7] = [0, 1, 2, 1, 0, 2, 3];

fn header(kind: u64, count: u64, payload: u64) -> u64 {
    1 << 63 | kind << 56 | count << 48 | payload
}

fn packed(bytes: &[u8]) -> Vec<u64> {
    let mut bytes = bytes.to_vec();
    bytes.resize(bytes.len().next_multiple_of(8), 0);
    bytes
        .chunks(8)
        .map(|word| u64::from_le_bytes(word.try_into().unwrap()))
        .collect()
}

/// A script's text and name, a value the page read, a module with one run of
/// its interpreter, and a copy of an event.
fn written(module: &[u8]) -> Vec<u64> {
    let secret = SECRET.as_bytes();
    let mut words = vec![header(0x01, 4, 1), 1_000, 0x000f_0007_0001_0002, 0xabcd, 3];
    // Source, name, input value and module.
    for (number, kind, bytes) in [
        (1, 4, secret),
        (2, 4, secret),
        (3, 5, secret),
        (4, 3, module),
    ] {
        let length = bytes.len() as u64;
        words.extend([header(0x04, 2, kind), number, length]);
        words.push(header(0x05, length.div_ceil(8), length));
        words.extend(packed(bytes));
        words.push(header(0x06, 0, 0));
    }
    words.extend([header(0x17, 5, 1), 1, secret.len() as u64, 2, 0, 0]);
    words.push(header(0x20, 6, 1));
    words.extend(packed(&Sha256::digest(module)));
    words.extend([module.len() as u64, 4]);
    // Instance 1, whose import is a host function, and an entry of function 3.
    words.extend([header(0x21, 2, 1), 1, 0]);
    words.extend([header(0x22, 1, 1 << 20 | 3), u64::from(u32::MAX)]);
    // Its prologue, then each index in two bits and the jump back to the loop.
    words.push(TAKEN.iter().fold(0b11, |bits, index| match index {
        3 => bits << 2 | index,
        _ => bits << 3 | index << 1 | 1,
    }));
    // Process 7, thread 1, sequence 12, and the secret as its payload.
    let mut event = [0u64; 40];
    (event[2], event[3], event[5]) = (12, 1_000, 1 << 32 | 7);
    event[20..23].copy_from_slice(&packed(secret));
    words.push(header(0x03, 40, 0));
    words.extend(event);
    words.extend([header(0x08, 1, 2), words.len() as u64]);
    words
}

/// V8's stream with the secret in its script, in place of as many bytes of an
/// array, so every position still holds.
fn from_v8() -> Vec<u64> {
    let mut bytes = V8_STREAM.to_vec();
    let array = b"0x00,0x61,0x73,0x6d,0x01,0x00,0x00,0x00,";
    let at = bytes
        .windows(array.len())
        .position(|bytes| bytes == array)
        .unwrap();
    let item = format!("{:<1$},", format!("\"{SECRET}\""), array.len() - 1);
    assert_eq!(item.len(), array.len());
    bytes[at..at + item.len()].copy_from_slice(item.as_bytes());
    packed(&bytes)
}

/// Writes a stream in one chunk and returns its row of the manifest.
pub(crate) fn write_stream(folder: &std::path::Path, stream: u64, body: &[u8]) -> Value {
    let words = body.len() as u64 / 8;
    let mut chunk = b"REBCHNK1".to_vec();
    chunk.extend_from_slice(&1u32.to_le_bytes());
    chunk.extend_from_slice(&0u32.to_le_bytes());
    for field in [stream, 0, 0, words] {
        chunk.extend_from_slice(&field.to_le_bytes());
    }
    chunk.resize(64, 0);
    chunk.extend_from_slice(body);
    let place = folder.join(format!("streams/{stream}"));
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("0.rebr"), &chunk).unwrap();
    json!({"stream": stream, "process_id": 7, "thread_id": stream, "thread_kind": 1,
        "state": "ended", "words": words, "discarded_words": 0,
        "chunks": [{"words": words, "sha256": hex::encode(Sha256::digest(body))}]})
}

fn manifest(streams: &[Value]) -> String {
    json!({"schema": "reb-recording-manifest-v1", "session_id": "1",
        "closed": true, "incomplete": [], "streams": streams})
    .to_string()
}

fn bytes(words: &[u64]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// Writes both streams and their manifest, and a replay of the first.
pub(super) fn write(session: &std::path::Path, module: &[u8]) {
    let first = bytes(&written(module));
    let streams = [first.clone(), bytes(&from_v8())]
        .iter()
        .zip(1u64..)
        .map(|(body, stream)| write_stream(&session.join("recording"), stream, body))
        .collect::<Vec<Value>>();
    std::fs::write(session.join("recording/manifest.json"), manifest(&streams)).unwrap();
    write_replay(&session.join("recording-replays/1"), module, &first);
}

/// A replay that ran the stream again and read values of the page in a
/// script, one of them the secret and one an object that holds it, and a local of
/// the module.
fn write_replay(folder: &std::path::Path, module: &[u8], body: &[u8]) {
    let stream = write_stream(&folder.join("recording"), 1, body);
    let run = json!({"schema": "reb-recording-replay-run-v1", "derived": true,
        "verdict": "matched", "stream": 1, "word": body.len() / 8});
    let site = |at: u64, language: &str, digest: &[u8], names: Value, offset: u64| {
        json!({"site": at, "language": language, "sha256": hex::encode(Sha256::digest(digest)),
            "names": names, "follow": false, "found": true, "copies": 1, "asked": offset,
            "offset": offset, "states": 1, "left_out": 0, "problem": SECRET})
    };
    let head = json!({"schema": "reb-replayed-values-v1", "verdict": "matched", "sites": [
        site(0, "javascript", SECRET.as_bytes(), json!(["pc", {"is": SECRET}, SECRET]), 3),
        site(1, "wasm", module, json!(["bookmark", "opcode", "local 0"]), 60),
    ]});
    let held = json!({"is": "object", "class": SECRET, "properties": {SECRET: [SECRET]}});
    let rows = format!(
        "{head}\n\
         {{\"site\": 0, \"step\": 0, \"word\": 9, \"bits\": 0, \"agreed\": true, \"values\": [{{\"is\": \"undefined\"}}, \"{SECRET}\", {held}]}}\n\
         {{\"site\": 1, \"step\": 1, \"word\": 9, \"bits\": 0, \"agreed\": true, \"values\": [60, 14, 7]}}\n"
    );
    for (name, text) in [
        ("recording/manifest.json", manifest(&[stream])),
        ("run.json", run.to_string()),
        ("values.jsonl", rows),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
}
