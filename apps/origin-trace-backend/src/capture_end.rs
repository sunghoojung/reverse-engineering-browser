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
/// Reasons 1 to 6, as the payload numbers them.
pub const REASONS: [&str; 6] = [
    "clean_stop",
    "process_exit",
    "session_expired",
    "browser_shutdown",
    "stalled",
    "reconfigured",
];
/// The place of `stalled` in `REASONS`.
const STALLED: usize = 4;

/// What one span's end record says. The ledger it supports is
/// `issued = stored + queue_drops + burned + refused + unpublished`, where
/// issued is `last - first + 1` and zero when `last` is `first - 1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamEnd {
    /// The process whose stream this ends, which is not always the writer.
    pub process: u32,
    pub first: u64,
    pub last: u64,
    pub drops: u64,
    pub burned: u64,
    pub refused: u64,
    /// Numbers issued for events the process was still writing when it died.
    pub unpublished: u64,
    /// The place of the reason in `REASONS`.
    pub reason: usize,
}

impl StreamEnd {
    /// How many sequence numbers the stream issued.
    pub fn issued(&self) -> u64 {
        self.last.saturating_add(1).saturating_sub(self.first)
    }

    /// The producer's own account of numbers that are not stored events. A
    /// u128, because four counters of any size must not wrap and hide the
    /// events they cannot all be true of.
    pub fn explained(&self) -> u128 {
        u128::from(self.drops)
            + u128::from(self.burned)
            + u128::from(self.refused)
            + u128::from(self.unpublished)
    }

    pub fn reason_name(&self) -> &'static str {
        REASONS[self.reason]
    }

    /// A stalled end describes the stream when its producer gave up waiting,
    /// not where the stream finished, so it cannot show a stream complete.
    pub fn is_final(&self) -> bool {
        self.reason != STALLED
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
    // Bytes 6 to 8 and 12 to 16 are reserved zero.
    let reserved = field(6, 2) == 0 && field(12, 4) == 0;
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
        unpublished: field(56, 8),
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
        counts: [u64; 4],
    ) -> String {
        let mut bytes = [0u8; PAYLOAD_BYTES];
        bytes[0..2].copy_from_slice(&1u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&(PAYLOAD_BYTES as u16).to_le_bytes());
        bytes[4..6].copy_from_slice(&reason.to_le_bytes());
        bytes[8..12].copy_from_slice(&process.to_le_bytes());
        bytes[16..24].copy_from_slice(&first.to_le_bytes());
        bytes[24..32].copy_from_slice(&last.to_le_bytes());
        for (at, count) in [32, 40, 48, 56].into_iter().zip(counts) {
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
        let end = decode(&record(payload(1, 10, 5, 104, [3, 2, 1, 4]))).expect("a valid end");
        assert_eq!(
            end,
            StreamEnd {
                process: 10,
                first: 5,
                last: 104,
                drops: 3,
                burned: 2,
                refused: 1,
                unpublished: 4,
                reason: 0
            }
        );
        assert_eq!((end.issued(), end.explained()), (100, 10));
        assert_eq!(end.reason_name(), "clean_stop");
        assert!(end.is_final());
        let empty = decode(&record(payload(2, 10, 1, 0, [0; 4]))).expect("an empty stream");
        assert_eq!(empty.issued(), 0);
        assert!(
            !decode(&record(payload(5, 10, 1, 9, [0; 4])))
                .unwrap()
                .is_final()
        );
        let reconfigured = decode(&record(payload(6, 10, 1, 9, [0; 4]))).expect("reason 6");
        assert_eq!(reconfigured.reason_name(), "reconfigured");
        assert!(
            reconfigured.is_final(),
            "a reconfigured span's counters are final"
        );
    }

    #[test]
    fn counters_that_cannot_all_be_true_do_not_wrap() {
        let end = decode(&record(payload(1, 10, 1, 10, [u64::MAX; 4]))).expect("a valid end");
        assert_eq!(end.explained(), 4 * u128::from(u64::MAX));
    }

    #[test]
    fn refuses_what_the_broker_refuses() {
        let good = payload(1, 10, 5, 104, [0; 4]);
        assert!(decode(&record(good.clone())).is_some());
        for refused in [
            payload(0, 10, 5, 104, [0; 4]),
            payload(7, 10, 5, 104, [0; 4]),
            payload(1, 0, 5, 104, [0; 4]),
            payload(1, 0xffff_ffff, 5, 104, [0; 4]),
            payload(1, 10, 0, 104, [0; 4]),
            payload(1, 10, 5, 3, [0; 4]),
        ] {
            assert!(decode(&record(refused)).is_none());
        }
        for reserved in [6, 7, 12, 13, 14, 15] {
            let mut bytes = hex::decode(&good).unwrap();
            bytes[reserved] = 1;
            assert!(
                decode(&record(hex::encode(&bytes))).is_none(),
                "reserved byte {reserved}"
            );
        }
        // Bytes 56 to 64 hold unpublished_events, which any value fills.
        let mut bytes = hex::decode(&good).unwrap();
        bytes[63] = 1;
        assert!(decode(&record(hex::encode(&bytes))).is_some());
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

    /// The bytes the C++ header's test and the browser overlay's test decode
    /// too (protocol/capture-stream-end-v1.vectors.json).
    #[test]
    fn decodes_the_shared_byte_vectors() {
        let file: Value = serde_json::from_str(include_str!(
            "../../../protocol/capture-stream-end-v1.vectors.json"
        ))
        .expect("the vector file is JSON");
        let vectors = file["vectors"].as_array().expect("vectors");
        let (mut valid, mut refused) = (0, 0);
        for vector in vectors {
            let name = vector["name"].as_str().unwrap();
            let decoded = decode(&record(vector["hex"].as_str().unwrap().to_owned()));
            if vector["valid"] == true {
                valid += 1;
                let end = decoded.unwrap_or_else(|| panic!("{name} was refused"));
                let fields = &vector["fields"];
                let number = |key: &str| -> u64 {
                    fields[key]
                        .as_str()
                        .map_or_else(|| fields[key].as_u64(), |text| text.parse().ok())
                        .unwrap_or_else(|| panic!("{name}: {key}"))
                };
                assert_eq!(
                    u64::from(end.process),
                    number("stream_process_id"),
                    "{name}"
                );
                assert_eq!(end.first, number("first_sequence"), "{name}");
                assert_eq!(end.last, number("last_sequence"), "{name}");
                assert_eq!(end.drops, number("queue_drops"), "{name}");
                assert_eq!(end.burned, number("burned_sequences"), "{name}");
                assert_eq!(end.refused, number("refused_events"), "{name}");
                assert_eq!(end.unpublished, number("unpublished_events"), "{name}");
                assert_eq!(end.reason as u64 + 1, number("reason"), "{name}");
                assert_eq!(
                    end.reason_name(),
                    fields["reason_name"].as_str().unwrap(),
                    "{name}"
                );
            } else {
                refused += 1;
                assert!(decoded.is_none(), "{name} was accepted");
            }
        }
        assert!(
            valid >= 10 && refused >= 8,
            "{valid} valid, {refused} refused"
        );
    }
}
