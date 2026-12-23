//! A WebSocket of the planted session. Its messages, close reasons, failure
//! and sub-protocol hold the secret (protocol/native-websocket-v1.md).
use super::detector::SECRET;
use super::store::Capture;
use serde_json::json;
use sha2::{Digest, Sha256};

pub(crate) const SOCKET: &str = "18";
const LOG: &str = "62";

fn put(record: &mut [u8], at: usize, bytes: &[u8]) {
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

/// One entry: kind, direction, opcode, whether it is a whole message, code,
/// what it holds.
fn entry(log: &mut Vec<u8>, head: [u8; 3], whole: bool, code: u32, held: &[u8]) {
    log.extend(head);
    log.push(1 | if whole { 0b110 } else { 0 });
    log.extend(code.to_le_bytes());
    log.extend(0u64.to_le_bytes());
    log.extend((20_000_000 + log.len() as u64).to_le_bytes());
    log.extend((held.len() as u64).to_le_bytes());
    log.extend(held);
}

/// Adds the connection behind the records `capture` holds.
pub(super) fn plant(capture: &mut Capture) {
    let secret = SECRET.as_bytes();
    let length = secret.len() as u64;
    let mut recorder = [0u8; 80];
    put(&mut recorder, 0, &[1, 0, 80, 0, 1, 0b111]);
    capture.event("network", "websocket_recorder", "0", &recorder);
    let about_nothing = capture.events.last_mut().unwrap();
    about_nothing["request_id"] = json!("0");
    about_nothing["parent_event_id"] = json!("0");

    capture.request = SOCKET;
    capture.start = capture.events.len() as u64 + 1;
    let started = capture.event("network", "request_started", "0", b"GET owned.test");
    let start = capture.events.last_mut().unwrap();
    start["loader_kind"] = json!(12);
    start["scheme_class"] = json!(4);
    start["resource_type"] = json!(6);
    let mut target = [0u8; 128];
    put(&mut target, 0, &[2, 0, 128, 0, 5, 0, 0, 0, 4]);
    put(&mut target, 12, b"/live");
    capture.event("network", "request_target", "0", &target);
    let protocol = format!("Sec-WebSocket-Protocol: {SECRET}\r\n");
    capture.headers("60", "request_headers", &protocol);
    capture.event("network", "response_started", "0", b"");
    capture.events.last_mut().unwrap()["status_code"] = json!(101);
    capture.headers("61", "response_headers", &protocol);
    let mut opened = [0u8; 128];
    put(
        &mut opened,
        0,
        &[1, 0, 128, 0, 0b1001, 0, 101, 0, 1, 0, secret.len() as u8],
    );
    capture.event("network", "websocket_opened", "0", &opened);

    let mut log = b"REBWSLOG\x01\0\x20\0".to_vec();
    log.extend([0; 20]);
    entry(&mut log, [1, 1, 1], true, 0, secret);
    entry(&mut log, [1, 2, 2], true, 0, secret);
    entry(&mut log, [3, 1, 0], false, 1000, secret);
    entry(&mut log, [4, 2, 0], false, 1000, secret);
    entry(&mut log, [5, 0, 0], false, 1000, secret);
    entry(&mut log, [6, 0, 0], false, -100i32 as u32, secret);
    let mut segment = [0u8; 128];
    put(&mut segment, 0, &[1, 0, 128, 0, 1, 1]);
    put(&mut segment, 12, &6u32.to_le_bytes());
    for at in [16, 40] {
        put(&mut segment, at + 8, &[1, 0, 0, 0, 1]);
        put(&mut segment, at + 16, &length.to_le_bytes());
    }
    put(&mut segment, 64, &(log.len() as u64).to_le_bytes());
    put(&mut segment, 72, &log[48..56]);
    put(&mut segment, 96, &Sha256::digest(&log));
    capture.event("network", "websocket_messages", LOG, &segment);
    capture.artifact(LOG, "websocket_messages", "websocket", started, &log);

    let mut closed = [0u8; 128];
    put(&mut closed, 0, &[1, 0, 128, 0, 2, 0b1_1111]);
    put(&mut closed, 6, &1000u16.to_le_bytes());
    put(&mut closed, 12, &[101, 0, secret.len() as u8]);
    put(&mut closed, 16, &[1]);
    for at in [24, 56] {
        put(&mut closed, at, &[1]);
        put(&mut closed, at + 8, &length.to_le_bytes());
        put(&mut closed, at + 16, &length.to_le_bytes());
    }
    capture.event("network", "websocket_closed", "0", &closed);
    capture.event("network", "request_completed", "0", b"");
    let end = capture.events.last_mut().unwrap();
    end["status_code"] = json!(101);
    end["encoded_data_length"] = json!(length.to_string());
    end["decoded_body_length"] = json!(length.to_string());
}
