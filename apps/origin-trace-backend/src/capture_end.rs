//! The browser's per-stream end record (protocol/capture-completeness-v1.md):
//! what a producer says about one of its event streams when that stream ends,
//! so that loss at the start or end of a stream is evidence rather than
//! silence. Every rule here mirrors `IsValidCaptureStreamEnd` in
//! src/capture/event.cpp; a record it refuses is neither decoded nor counted.
use crate::event_window::unsigned;
use serde_json::Value;

pub const TYPE: &str = "capture_stream_end";
const PAYLOAD_BYTES: usize = 64;
const PROTOCOL_VERSION: u64 = 3;
/// The broker's own stream (`kBrokerProcessId`).
const BROKER_PROCESS: u64 = 0xffff_ffff;
/// Reasons 1 to 5, as the payload numbers them.
pub const REASONS: [&str; 5] = [
    "clean_stop",
    "process_exit",
    "session_expired",
    "browser_shutdown",
    "stalled",
];

/// What one stream's end record says. The ledger it supports is
/// `issued = stored + queue_drops + burned + refused`, where issued is
/// `last - first + 1` and zero when `last` is `first - 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamEnd {
    /// The process whose stream this ends, which is not always the writer.
    pub process: u32,
    pub first: u64,
    pub last: u64,
    pub drops: u64,
    pub burned: u64,
    pub refused: u64,
    /// The place of the reason in `REASONS`.
    pub reason: usize,
}

impl StreamEnd {
    /// How many sequence numbers the stream issued.
    pub fn issued(&self) -> u64 {
        self.last.saturating_add(1).saturating_sub(self.first)
    }

    /// The producer's own account of numbers that are not stored events.
    pub fn explained(&self) -> u64 {
        self.drops
            .saturating_add(self.burned)
            .saturating_add(self.refused)
    }

    pub fn reason_name(&self) -> &'static str {
        REASONS[self.reason]
    }

    /// A stalled end describes the stream when its producer gave up waiting,
    /// not where the stream finished, so it cannot show a stream complete.
    pub fn is_final(&self) -> bool {
        self.reason != 4
    }
}

fn le(payload: &[u8], at: usize, size: usize) -> u64 {
    payload[at..at + size]
        .iter()
        .rev()
        .fold(0, |value, byte| (value << 8) | u64::from(*byte))
}

fn zero(event: &Value, key: &str) -> bool {
    // An envelope field the encoder left out is zero.
    event
        .get(key)
        .is_none_or(|value| unsigned(value) == Some(0))
}

/// The end record `event` holds, or None when it is another type or a record
/// the broker would have refused.
pub fn decode(event: &Value) -> Option<StreamEnd> {
    if event["type"] != TYPE
        || event["category"] != "runtime"
        || event["protocol_version"].as_u64() != Some(PROTOCOL_VERSION)
        || event["payload_size"].as_u64() != Some(PAYLOAD_BYTES as u64)
        || event["payload_encoding"] != "hex"
        || event["payload_truncated"] != false
        || event["flags"].as_u64() != Some(0)
        || ![
            "scheme_class",
            "loader_kind",
            "encoded_data_length",
            "decoded_body_length",
            "status_code",
            "error_code",
            "resource_type",
            "initiator_request_id",
            "initiator_process_id",
        ]
        .iter()
        .all(|key| zero(event, key))
    {
        return None;
    }
    let bytes = hex::decode(event["payload"].as_str()?).ok()?;
    let payload: [u8; PAYLOAD_BYTES] = bytes.try_into().ok()?;
    let field = |at, size| le(&payload, at, size);
    let reason = field(4, 2) as usize;
    let process = field(8, 4);
    let (first, last) = (field(16, 8), field(24, 8));
    // Bytes 6 to 8, 12 to 16 and 56 to 64 are reserved zero.
    let reserved = field(6, 2) == 0 && field(12, 4) == 0 && field(56, 8) == 0;
    if field(0, 2) != 1
        || field(2, 2) != PAYLOAD_BYTES as u64
        || !(1..=REASONS.len()).contains(&reason)
        || !reserved
        || process == 0
        || process == BROKER_PROCESS
        || first == 0
        || last.saturating_add(1) < first
    {
        return None;
    }
    Some(StreamEnd {
        process: process as u32,
        first,
        last,
        drops: field(32, 8),
        burned: field(40, 8),
        refused: field(48, 8),
        reason: reason - 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn payload(
        reason: u16,
        process: u32,
        first: u64,
        last: u64,
        counts: [u64; 3],
    ) -> String {
        let mut bytes = [0u8; PAYLOAD_BYTES];
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&(PAYLOAD_BYTES as u16).to_le_bytes());
        bytes[4..6].copy_from_slice(&reason.to_le_bytes());
        bytes[8..12].copy_from_slice(&process.to_le_bytes());
        bytes[16..24].copy_from_slice(&first.to_le_bytes());
        bytes[24..32].copy_from_slice(&last.to_le_bytes());
        for (at, count) in [32, 40, 48].into_iter().zip(counts) {
            bytes[at..at + 8].copy_from_slice(&count.to_le_bytes());
        }
        hex::encode(bytes)
    }

    fn record(payload: String) -> Value {
        json!({"type": TYPE, "category": "runtime", "protocol_version": 3, "payload_size": 64,
            "payload_encoding": "hex", "payload_truncated": false, "flags": 0, "payload": payload})
    }

    #[test]
    fn decodes_the_payload_layout() {
        let end = decode(&record(payload(1, 10, 5, 104, [3, 2, 1]))).expect("a valid end");
        assert_eq!(
            end,
            StreamEnd {
                process: 10,
                first: 5,
                last: 104,
                drops: 3,
                burned: 2,
                refused: 1,
                reason: 0
            }
        );
        assert_eq!((end.issued(), end.explained()), (100, 6));
        assert_eq!(end.reason_name(), "clean_stop");
        assert!(end.is_final());
        let empty = decode(&record(payload(2, 10, 1, 0, [0, 0, 0]))).expect("an empty stream");
        assert_eq!(empty.issued(), 0);
        assert!(
            !decode(&record(payload(5, 10, 1, 9, [0, 0, 0])))
                .unwrap()
                .is_final()
        );
    }

    #[test]
    fn refuses_what_the_broker_refuses() {
        let good = payload(1, 10, 5, 104, [0, 0, 0]);
        assert!(decode(&record(good.clone())).is_some());
        for refused in [
            payload(0, 10, 5, 104, [0; 3]),
            payload(6, 10, 5, 104, [0; 3]),
            payload(1, 0, 5, 104, [0; 3]),
            payload(1, 0xffff_ffff, 5, 104, [0; 3]),
            payload(1, 10, 0, 104, [0; 3]),
            payload(1, 10, 5, 3, [0; 3]),
        ] {
            assert!(decode(&record(refused)).is_none());
        }
        let mut bytes = hex::decode(&good).unwrap();
        bytes[63] = 1;
        assert!(
            decode(&record(hex::encode(&bytes))).is_none(),
            "reserved byte"
        );
        let mut other = record(good.clone());
        other["category"] = json!("network");
        assert!(decode(&other).is_none());
        let mut other = record(good.clone());
        other["flags"] = json!(1);
        assert!(decode(&other).is_none());
        let mut other = record(good);
        other["status_code"] = json!(200);
        assert!(decode(&other).is_none());
    }
}
