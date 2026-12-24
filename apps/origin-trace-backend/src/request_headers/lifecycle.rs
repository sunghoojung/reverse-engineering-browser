//! Why a hop has no header block or cookie list: what a request's browser
//! records say about how it ended ("Missing final blocks" in
//! protocol/native-network-v3.md), and the session's queue drops, which make a
//! reason inferred from an absence unsure.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::block_facts;
use crate::event_window;
use crate::request_cookies::list_facts;
use crate::websocket::records::LOADER_KIND;

/// Why a hop of a content session's request has no `network` request block,
/// from the request's own browser lifecycle records ("Missing final blocks"
/// in protocol/native-network-v3.md), in the order they are decided.
pub(super) const MISSING_REASONS: [(&str, &str); 9] = [
    (
        "in_progress",
        "the request has not ended, so the network service may still report what it sent",
    ),
    (
        "download",
        "downloads load through the browser's own factory, which has no DevTools observer at the pinned Chromium",
    ),
    (
        "service_worker",
        "a service worker answered it, so no request reached the network",
    ),
    (
        "from_cache",
        "the HTTP cache answered it without sending a request, so there are no sent headers or cookies",
    ),
    (
        "failed",
        "it failed before the network service reported the headers it sent",
    ),
    (
        "redirect_not_sent",
        "nothing was sent for this redirect hop: it was an internal redirect, such as an HSTS upgrade, or one the HTTP cache answered, while a later hop of the request reported what it sent",
    ),
    (
        "not_reported",
        "the network service reported no sent headers for this hop: its factory had no DevTools observer, or the block arrived for a request the capture no longer tracked",
    ),
    (
        "record_dropped",
        "a full queue dropped records while this request ran, so its block or list may have been lost",
    ),
    // A hop with a sent cookie list and no received one.
    (
        "no_raw_response",
        "the network service reported what was sent for this hop but no response headers: no response arrived, or it arrived after the capture stopped tracking the request",
    ),
];

/// What the browser adds to the payload of a `request_failed` when nothing
/// asked for the target of the redirect before it.
pub(crate) const REDIRECT_NOT_FOLLOWED: &str = "; redirect_not_followed";

/// What one request's browser records say about how it ended.
#[derive(Default)]
pub(crate) struct Lifecycle {
    pub(crate) ended: bool,
    pub(crate) failed: bool,
    /// Its last hop was answered, by a response or a redirect not followed.
    pub(crate) responded: bool,
    pub(crate) from_cache: bool,
    pub(crate) from_service_worker: bool,
    pub(crate) download: bool,
    /// Its start is recorded, and it is no WebSocket: one of those has an end
    /// of its own, which its connection tells.
    pub(crate) loading: bool,
}

impl Lifecycle {
    /// Folds one lifecycle record of the request into what is known.
    pub(crate) fn record(&mut self, event: &Value) {
        let flags = event["flags"].as_u64().unwrap_or(0);
        match event["type"].as_str() {
            Some("request_started") => {
                self.download |= event["loader_kind"] == 2;
                self.loading |= event["loader_kind"].as_i64() != Some(LOADER_KIND);
            }
            Some("response_started") => {
                self.responded = true;
                self.from_cache |= flags & 2 != 0;
                self.from_service_worker |= flags & 4 != 0;
            }
            Some("request_completed" | "response_completed") => self.ended = true,
            Some("request_failed") => {
                self.ended = true;
                self.failed = true;
                let payload = event["payload"].as_str().unwrap_or("");
                self.responded |= payload == hex::encode("redirect_handoff")
                    || payload.ends_with(&hex::encode(REDIRECT_NOT_FOLLOWED));
            }
            _ => {}
        }
    }

    /// Whether it started and nothing says that it ended.
    pub(crate) fn open(&self) -> bool {
        self.loading && !self.ended
    }

    /// The facts as bits, for a stored row.
    pub(crate) fn bits(&self) -> u8 {
        [
            self.ended,
            self.failed,
            self.responded,
            self.from_cache,
            self.from_service_worker,
            self.download,
            self.loading,
        ]
        .iter()
        .enumerate()
        .fold(0, |bits, (bit, set)| bits | (u8::from(*set) << bit))
    }

    pub(crate) fn from_bits(bits: u8) -> Self {
        let set = |bit: u32| bits & (1 << bit) != 0;
        Self {
            ended: set(0),
            failed: set(1),
            responded: set(2),
            from_cache: set(3),
            from_service_worker: set(4),
            download: set(5),
            loading: set(6),
        }
    }

    /// The reason a hop without a `network` block has none; `last` is whether
    /// it is the request's final hop, the one its response belongs to, and
    /// `later_reported` whether a later hop of the request has a block.
    pub(crate) fn missing_reason(&self, last: bool, later_reported: bool) -> &'static str {
        if last && !self.ended {
            "in_progress"
        } else if self.download {
            "download"
        } else if !last && later_reported {
            // The factory observes and tracks this request, so nothing was sent.
            "redirect_not_sent"
        } else if last && self.from_service_worker {
            "service_worker"
        } else if last && self.from_cache {
            "from_cache"
        } else if last && self.failed && !self.responded {
            "failed"
        } else {
            "not_reported"
        }
    }
}

impl Lifecycle {
    /// The reason a hop with a sent cookie list has no received one: the
    /// network service reports it with the response headers.
    pub(crate) fn missing_received_reason(&self, last: bool) -> &'static str {
        if last && !self.ended {
            "in_progress"
        } else if last && self.failed && !self.responded {
            "failed"
        } else {
            "no_raw_response"
        }
    }
}

/// The records of a hop that the network service's reports make.
#[derive(Clone, Copy)]
pub(crate) enum Part {
    /// The request block the browser asked with, which a content session
    /// records for every hop.
    Provisional,
    /// The request block that was sent.
    Network,
    SentCookies,
    ReceivedCookies,
}

/// Which hops of one request have each record. Chromium follows at most 20
/// redirects, so a bit per hop holds them; a later one shares the last bit.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HopRecords([u64; 4]);

/// Why each record of one hop is missing, None for one that is there or that
/// nothing says the hop had.
#[derive(Clone, Copy, Default)]
pub(crate) struct Missing {
    pub(crate) network: Option<&'static str>,
    pub(crate) sent: Option<&'static str>,
    /// Decided only beside a sent list: without one the hop's `sent` says why.
    pub(crate) received: Option<&'static str>,
}

impl Part {
    /// The part a header block or cookie list record is, and its hop.
    fn of(event: &Value) -> Option<(Self, u32)> {
        match event["type"].as_str()? {
            "request_headers" => block_facts(event).map(|block| {
                let sent = block.source != 1;
                let part = if sent {
                    Self::Network
                } else {
                    Self::Provisional
                };
                (part, block.hop)
            }),
            "cookie_list" => list_facts(event).map(|list| {
                let part = if list.sent {
                    Self::SentCookies
                } else {
                    Self::ReceivedCookies
                };
                (part, list.hop)
            }),
            _ => None,
        }
    }
}

impl HopRecords {
    /// Notes the record a header block or cookie list event is, if it is one.
    pub(crate) fn record(&mut self, event: &Value) -> Option<Part> {
        let (part, hop) = Part::of(event)?;
        self.0[part as usize] |= 1 << hop.min(63);
        Some(part)
    }

    pub(crate) fn has(&self, part: Part, hop: u32) -> bool {
        self.0[part as usize] & 1 << hop.min(63) != 0
    }

    /// The hops the browser asked with, first to last.
    pub(crate) fn asked(&self) -> impl DoubleEndedIterator<Item = u32> + use<> {
        let asked = self.0[Part::Provisional as usize];
        (0..64).filter(move |hop| asked & 1 << hop != 0)
    }

    /// Why the records of `hop` are missing, by how the request ended: the one
    /// rule of `get_request_headers`, `get_request_cookies`, a row's
    /// `headers_lost` and a cookie's `list_coverage`.
    pub(crate) fn missing(&self, hop: u32, lifecycle: &Lifecycle) -> Missing {
        if !self.has(Part::Provisional, hop) {
            return Missing::default();
        }
        let last = self.asked().next_back() == Some(hop);
        // The network service reports the block and the sent list together:
        // one alone says that the hop was sent. A later hop's say that the
        // factory observed and tracked this request.
        let reported = self.0[Part::Network as usize] | self.0[Part::SentCookies as usize];
        let sent = self.has(Part::Network, hop) || self.has(Part::SentCookies, hop);
        let later = reported >> hop.min(63) > 1;
        let unsent = |part: Part| {
            (!self.has(part, hop)).then(|| match lifecycle.missing_reason(last, later) {
                reason @ "in_progress" => reason,
                _ if sent => "not_reported",
                reason => reason,
            })
        };
        Missing {
            network: unsent(Part::Network),
            sent: unsent(Part::SentCookies),
            received: (self.has(Part::SentCookies, hop) && !self.has(Part::ReceivedCookies, hop))
                .then(|| lifecycle.missing_received_reason(last)),
        }
    }
}

/// The records of `request` by hop, from those `attached` says belong to it,
/// and its browser process.
pub(crate) fn arrived(
    events: &[Value],
    session: &str,
    request: &str,
    attached: impl Fn(&Value) -> bool,
) -> (HopRecords, Option<u64>) {
    let mut records = HopRecords::default();
    let mut process = None;
    for event in events.iter().filter(|event| {
        event["session_id"] == session
            && event["request_id"] == request
            && event["category"] == "network"
            && attached(event)
    }) {
        if matches!(records.record(event), Some(Part::Provisional)) {
            process.get_or_insert(event["process_id"].as_u64().unwrap_or(0));
        }
    }
    (records, process)
}

/// How long after a request's last record a drop of one of its records can
/// still be reported: the browser's writer reports drops on its next wake, at
/// most 250 ms later, then sends its batch.
pub(crate) const DROP_REPORT_SLACK_NS: u64 = 1_000_000_000;

/// The session's records lost to full queues, by the time of the gap that
/// reported them, from gap records of any category and process.
#[derive(Default)]
pub(crate) struct Drops(Vec<(u64, u64)>);

impl Drops {
    /// From (gap time, records dropped) pairs of one session.
    pub(crate) fn new(mut drops: Vec<(u64, u64)>) -> Self {
        drops.sort_unstable();
        Self(drops)
    }
    #[cfg(test)]
    pub(crate) fn of(gaps: &[Value], session: &str) -> Self {
        let mut drops: Vec<(u64, u64)> = gaps
            .iter()
            .filter(|gap| gap["session_id"] == session)
            .filter_map(|gap| {
                let count = event_window::dropped_records(gap);
                let time = event_window::unsigned(&gap["monotonic_time_ns"])?;
                (count > 0).then_some((time, count))
            })
            .collect();
        drops.sort_unstable();
        Self(drops)
    }
    /// Records lost at or after `from`, and at or before `to` when given.
    pub(crate) fn between(&self, from: u64, to: Option<u64>) -> u64 {
        self.0
            .iter()
            .filter(|(time, _)| *time >= from && to.is_none_or(|to| *time <= to))
            .fold(0u64, |sum, (_, count)| sum.saturating_add(*count))
    }
    /// Whether a record of a request spanning `first` to `last` may have been
    /// lost: a drop while it ran, or reported just after; any later one while
    /// it has not ended.
    pub(crate) fn during(&self, first: u64, last: u64, ended: bool) -> bool {
        self.between(
            first,
            ended.then(|| last.saturating_add(DROP_REPORT_SLACK_NS)),
        ) > 0
    }
}

/// A reason inferred from a block's absence, which a dropped record makes
/// unsure; a reason from a record that is there (cache, service worker,
/// download, failure, still open) stands.
pub(crate) fn qualified(reason: &'static str, dropped: bool) -> &'static str {
    if dropped
        && matches!(
            reason,
            "redirect_not_sent" | "not_reported" | "no_raw_response"
        )
    {
        "record_dropped"
    } else {
        reason
    }
}

pub(crate) fn missing_meaning(reason: &str) -> &'static str {
    MISSING_REASONS
        .iter()
        .find(|(code, _)| *code == reason)
        .map_or("", |(_, meaning)| meaning)
}

/// The first and last record times of `request` in its browser `process`.
pub(crate) fn span_of(
    events: &[Value],
    session: &str,
    request: &str,
    process: Option<u64>,
) -> Option<(u64, u64)> {
    let process = process?;
    let times = events
        .iter()
        .filter(|event| {
            event["session_id"] == session
                && event["request_id"] == request
                && event["process_id"].as_u64() == Some(process)
        })
        .filter_map(|event| event_window::unsigned(&event["monotonic_time_ns"]));
    times.fold(None, |span, time| match span {
        None => Some((time, time)),
        Some((first, last)) => Some((first.min(time), last.max(time))),
    })
}

/// The lifecycle of `request` as its browser `process` recorded it.
pub(crate) fn lifecycle_of(
    events: &[Value],
    session: &str,
    request: &str,
    process: Option<u64>,
) -> Lifecycle {
    let mut lifecycle = Lifecycle::default();
    let Some(process) = process else {
        return lifecycle;
    };
    for event in events.iter().filter(|event| {
        event["session_id"] == session
            && event["request_id"] == request
            && event["category"] == "network"
            && event["process_id"].as_u64() == Some(process)
    }) {
        lifecycle.record(event);
    }
    lifecycle
}
