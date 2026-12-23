//! The four WebSocket event records, as include/reb/websocket.hpp and
//! tools/evidence_store_validation/websocket.py decode them. A record they
//! refuse decodes to nothing here too.
use serde_json::Value;

/// `loader_kind` of the `request_started` of a WebSocket.
pub(crate) const LOADER_KIND: i64 = 12;
/// A browser request ID of a connection starts here, so it never meets one of
/// a URL request.
pub(crate) const FIRST_REQUEST: u64 = 1 << 48;
/// Why the page's own security refused a connection before the browser was
/// asked: the payload of the renderer's `request_failed`.
pub(crate) const PAGE_REFUSALS: [&str; 4] = [
    "content_security_policy",
    "mixed_content",
    "subresource_filter",
    "too_many_sockets",
];
/// The two directions, by the index every pair in this module uses.
pub(crate) const DIRECTIONS: [&str; 2] = ["sent", "received"];

fn number<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    bytes[at..at + N].try_into().expect("a checked size")
}
fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(number(bytes, at))
}
pub(super) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(number(bytes, at))
}
pub(super) fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(number(bytes, at))
}
fn headed(bytes: &[u8], size: usize) -> bool {
    bytes.len() == size && u16_at(bytes, 0) == 1 && usize::from(u16_at(bytes, 2)) == size
}
fn zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
fn status(code: u16) -> bool {
    code == 0 || (100..=999).contains(&code)
}

/// The bytes of a record's payload.
pub(crate) fn payload(event: &Value) -> Option<Vec<u8>> {
    hex::decode(event["payload"].as_str()?).ok()
}

/// `websocket_recorder`: what the browser said it records and counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Recorder {
    pub(crate) ended: bool,
    pub(crate) payloads: bool,
    pub(crate) logs: bool,
    /// WebTransport and WebRTC connections are counted (classes 73 and 74).
    pub(crate) others: bool,
}
impl Recorder {
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        (headed(bytes, 80)
            && matches!(bytes[4], 1 | 2)
            && bytes[5] & !7 == 0
            && zero(&bytes[6..8])
            && zero(&bytes[72..])
            && (bytes[4] == 2 || zero(&bytes[8..])))
        .then(|| Self {
            ended: bytes[4] == 2,
            payloads: bytes[5] & 1 != 0,
            logs: bytes[5] & 2 != 0,
            others: bytes[5] & 4 != 0,
        })
    }
}

/// `websocket_opened`: what the two sides agreed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) deflate: bool,
    pub(crate) wire_observed: bool,
    pub(crate) status: u16,
    pub(crate) subprotocols_asked: u16,
    pub(crate) subprotocol_length: u16,
    pub(crate) extensions: String,
    pub(crate) extensions_cut: bool,
}
impl Opened {
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if !headed(bytes, 128) || bytes[4] & !15 != 0 || bytes[5] != 0 || !zero(&bytes[14..16]) {
            return None;
        }
        let (flags, asked, selected) = (bytes[4], u16_at(bytes, 8), u16_at(bytes, 10));
        let length = usize::from(u16_at(bytes, 12));
        let text = bytes.get(16..16 + length)?;
        (status(u16_at(bytes, 6))
            && (flags & 1 != 0) == (selected != 0)
            && (selected == 0 || asked != 0)
            && (flags & 2 == 0 || length == 112)
            && text.iter().all(|byte| (0x20..0x7f).contains(byte))
            && zero(&bytes[16 + length..])
            && (flags & 4 == 0 || text.starts_with(b"permessage-deflate")))
        .then(|| Self {
            deflate: flags & 4 != 0,
            wire_observed: flags & 8 != 0,
            status: u16_at(bytes, 6),
            subprotocols_asked: asked,
            subprotocol_length: selected,
            extensions: String::from_utf8_lossy(text).into_owned(),
            extensions_cut: flags & 2 != 0,
        })
    }
}

/// The most messages or bytes a record can count. A larger number is damage: no
/// connection gets there, and up to here sums and JSON numbers stay exact.
pub(super) const MOST: u64 = 1 << 53;

/// The messages of one direction a segment holds: `first` is how many started
/// before it, `started` and `finished` how many began and ended in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) first: u64,
    pub(crate) started: u64,
    pub(crate) finished: u64,
    pub(crate) bytes: u64,
}
impl Range {
    /// How many messages of the direction had started when the segment ended.
    pub(crate) fn end(&self) -> u64 {
        self.first.saturating_add(self.started)
    }
    /// At most one message goes on into the next segment and one came from
    /// the segment before.
    fn valid(&self) -> bool {
        self.started.abs_diff(self.finished) <= 1
            && (self.finished <= self.started || self.first != 0)
            && self.first <= MOST
            && self.end() <= MOST
            && self.bytes <= MOST
    }
}

/// `websocket_messages`: one segment of a connection's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Segment {
    pub(crate) state: u8,
    /// The log keeps what the messages held, not only their sizes.
    pub(crate) payloads: bool,
    pub(crate) index: u32,
    pub(crate) entries: u32,
    pub(crate) ranges: [Range; 2],
    pub(crate) length: u64,
    pub(crate) first_ns: u64,
    pub(crate) sha256: [u8; 32],
}
impl Segment {
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if !headed(bytes, 128)
            || !matches!(bytes[4], 1 | 2 | 10 | 11 | 13)
            || bytes[5] & !1 != 0
            || !zero(&bytes[6..8])
            || !zero(&bytes[80..96])
        {
            return None;
        }
        let range = |at: usize| Range {
            first: u64_at(bytes, at),
            started: u64::from(u32_at(bytes, at + 8)),
            finished: u64::from(u32_at(bytes, at + 12)),
            bytes: u64_at(bytes, at + 16),
        };
        let segment = Self {
            state: bytes[4],
            payloads: bytes[5] & 1 != 0,
            index: u32_at(bytes, 8),
            entries: u32_at(bytes, 12),
            ranges: [range(16), range(40)],
            length: u64_at(bytes, 64),
            first_ns: u64_at(bytes, 72),
            sha256: number(bytes, 96),
        };
        (segment.stored() != zero(&segment.sha256)
            && segment.entries != 0
            && segment.length >= 32 + 32 * u64::from(segment.entries)
            && segment.first_ns != 0
            && segment.ranges.iter().all(Range::valid)
            // Each message that starts and each that ends is an entry.
            && segment.total(|range| range.started) <= u64::from(segment.entries)
            && segment.total(|range| range.finished) <= u64::from(segment.entries))
        .then_some(segment)
    }
    fn total(&self, of: impl Fn(&Range) -> u64) -> u64 {
        self.ranges.iter().map(of).sum()
    }
    /// The browser gave the segment to the receiver.
    pub(crate) fn stored(&self) -> bool {
        matches!(self.state, 1 | 2)
    }
    /// Why the browser did not.
    pub(crate) fn refusal(&self) -> Option<&'static str> {
        Some(match self.state {
            10 => "artifact_unavailable",
            11 => "transfer_refused",
            13 => "disk_reserve",
            _ => return None,
        })
    }
}

/// One direction's totals at the end of a connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Total {
    pub(crate) messages: u64,
    pub(crate) bytes: u64,
    pub(crate) wire_bytes: u64,
    /// Messages of which no byte or not every byte was stored, as far as the
    /// browser knew when it wrote the record.
    pub(crate) lost: u64,
}

/// `websocket_closed`: who ended the connection, how, and what was said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Closed {
    pub(crate) closer: u8,
    pub(crate) opened: bool,
    pub(crate) clean: bool,
    pub(crate) code: Option<u16>,
    pub(crate) reason_stored: bool,
    pub(crate) wire_complete: bool,
    pub(crate) net_error: i32,
    pub(crate) status: u16,
    pub(crate) reason_length: u16,
    pub(crate) segments: u32,
    pub(crate) lost_segments: u32,
    pub(crate) totals: [Total; 2],
    pub(crate) control_frames: u64,
}
impl Closed {
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if !headed(bytes, 128)
            || !(1..=6).contains(&bytes[4])
            || bytes[5] & !31 != 0
            || !zero(&bytes[96..])
        {
            return None;
        }
        let flags = bytes[5];
        let total = |at: usize| Total {
            messages: u64_at(bytes, at),
            bytes: u64_at(bytes, at + 8),
            wire_bytes: u64_at(bytes, at + 16),
            lost: u64_at(bytes, at + 24),
        };
        let code = u16_at(bytes, 6);
        let closed = Self {
            closer: bytes[4],
            opened: flags & 1 != 0,
            clean: flags & 2 != 0,
            code: (flags & 4 != 0).then_some(code),
            reason_stored: flags & 8 != 0,
            wire_complete: flags & 16 != 0,
            net_error: i32::from_le_bytes(number(bytes, 8)),
            status: u16_at(bytes, 12),
            reason_length: u16_at(bytes, 14),
            segments: u32_at(bytes, 16),
            lost_segments: u32_at(bytes, 20),
            totals: [total(24), total(56)],
            control_frames: u64_at(bytes, 88),
        };
        let open = closed.still_open();
        (closed.code.is_some() == (code != 0)
            && (code == 0 || closed.opened)
            && (!closed.clean || (closed.opened && !open))
            && status(closed.status)
            && closed.net_error <= 0
            && (!open || (closed.net_error == 0 && closed.reason_length == 0))
            && (closed.reason_length != 0 || !closed.reason_stored)
            && closed.lost_segments <= closed.segments
            && closed.totals.iter().all(|total| {
                total.lost <= total.messages
                    && (closed.opened || total.messages == 0)
                    && [total.messages, total.bytes, total.wire_bytes]
                        .iter()
                        .all(|count| *count <= MOST)
            }))
        .then_some(closed)
    }
    /// The capture ended before the connection did.
    pub(crate) fn still_open(&self) -> bool {
        self.closer == 6
    }
    pub(crate) fn closer_name(&self) -> &'static str {
        [
            "page",
            "server",
            "network",
            "page_gone",
            "browser",
            "still_open",
        ][usize::from(self.closer) - 1]
    }
}
