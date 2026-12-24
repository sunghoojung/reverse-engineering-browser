//! The Console record format between this backend and its bridge
//! (common/native_console_protocol.h): the 32-byte header, moving a record of
//! any size for as long as it keeps moving, and decoding a reply into the
//! JSON an action returns.
use super::frames::annotate_frames;
use crate::error::{Cause, Code, Error, Reason, Result};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStdin, ChildStdout},
};

pub(super) const MAGIC: u32 = 0x43424552;
// Wire version 3 added Stop (operation 5) and the stopped status (7). Version
// 4 drops every command, reply and listing bound and makes target records
// variable length (common/native_console_protocol.h).
pub(super) const VERSION: u16 = 4;

// The one bound left is the record format's own: a header names its payload
// with 32 bits, so a command or a reply is at most this many bytes. Every
// source, value, message and listing below it crosses whole.
pub(super) const RECORD_LIMIT: usize = u32::MAX as usize;

// A target record's fixed part. Its origin, label and URL bytes follow it.
const TARGET_HEADER: usize = 24;

// A record being transferred must keep moving; however large, it fails only
// when it stalls this long. Longer than the bridge's own two-second stall, so
// the hop nearer the browser reports a stall first.
const TRANSFER_STALL: Duration = Duration::from_secs(10);

// How long browser work may take to start answering. The first listing waits
// for the browser's own start. The browser receives and parses the whole
// command before it answers, across two more processes than the HTTP body, so
// the deadline grows by a second per 4 MiB of it: a document-start set is
// never refused for its size, only a browser that stops answering is.
pub(super) fn answer_deadline(first: bool, command_bytes: usize) -> Duration {
    Duration::from_secs(if first { 35 } else { 6 } + (command_bytes >> 22) as u64)
}

// How long a request waits for the answer an earlier one is still owed. The
// earlier one waited its whole deadline already.
pub(super) const LATE_WAIT: Option<Duration> = Some(Duration::from_secs(1));

// How long the browser may take to answer a Stop: past the 5 seconds after which
// it answers for a page that does not (kNativeConsoleStopMillis).
pub(super) const STOP_WAIT: Option<Duration> = Some(Duration::from_secs(7));

// How long an answer may be owed at all. The capture browser connects its
// Console once, so giving up ends it for the session: this is far past any
// answer a browser that still works gives.
pub(super) const LATE_LIMIT: Duration = Duration::from_secs(300);

// How long a request is made again while the browser is too busy to begin with
// it, and how long after each refusal.
pub(super) const BUSY_LIMIT: Duration = Duration::from_secs(6);
pub(super) const BUSY_PAUSE: Duration = Duration::from_millis(200);

// The whole answer to a command that a Stop reached before its page began with
// it (kNativeConsoleNeverBegan). A command stopped later has other words, and
// may have changed the page.
pub(super) const NEVER_BEGAN: &str = "Stopped before it began; nothing ran";
pub(super) fn never_began(answer: &Value) -> bool {
    answer["status"] == "stopped" && answer["text"] == NEVER_BEGAN
}

// What keeps the browser from answering while the connection is sound.
const HELD: &str = "A page does not answer while a dialog is open or while one of its scripts keeps running. The Console connection is kept";

// Refused before anything was sent.
pub(super) fn still_waiting() -> Error {
    Error::new(
        408,
        format!("The capture browser still owes the Console an earlier answer. {HELD}, and nothing was sent: try again in a few seconds."),
    )
    .with_code(Code::Timeout)
}

// The browser refused to begin for all of BUSY_LIMIT.
pub(super) fn too_busy() -> Error {
    Error::new(
        408,
        "The capture browser was too busy for the Console, as while a page opens many frames at once. Nothing was done and the Console connection is kept: try again in a few seconds.",
    )
    .with_code(Code::Timeout)
}

// A page's command that nobody waits for any more was taken back from a page
// that had not begun with it.
pub(super) fn taken_back() -> Error {
    Error::new(
        408,
        "The page did not take this up, so nothing was done. A page does not answer while a dialog is open or while one of its scripts keeps running: try again once it goes on.",
    )
    .with_code(Code::Timeout)
}

// The end of the wait for an answer that never came.
pub(super) fn gave_up() -> Error {
    Error::new(
        408,
        format!(
            "The capture browser has not answered the Console for {} minutes, so this Console connection ended. Start another session to use it again",
            LATE_LIMIT.as_secs() / 60
        ),
    )
    .with_reason(Reason::uncertain(Cause::Timeout))
}

// A request that was sent and is still unanswered.
pub(super) fn no_answer(operation: u16) -> Error {
    if operation == 1 {
        return still_waiting();
    }
    Error::new(
        408,
        format!("The capture browser has not confirmed this yet, so it may still happen. {HELD}: read the state again once the page goes on."),
    )
    .with_reason(Reason::uncertain(Cause::Timeout))
}

pub(super) fn timed_out() -> Error {
    Error::new(
        408,
        "Native console timed out; execution may have occurred. Restart the session",
    )
    .with_reason(Reason::uncertain(Cause::Timeout))
}

// One step of a transfer, failed only when it makes no progress for
// TRANSFER_STALL.
pub(super) async fn stalled<T>(step: impl std::future::Future<Output = T>) -> Result<T> {
    tokio::time::timeout(TRANSFER_STALL, step)
        .await
        .map_err(|_| timed_out())
}

pub(super) async fn write_moving(input: &mut ChildStdin, bytes: &[u8]) -> Result<()> {
    for chunk in bytes.chunks(1 << 20) {
        stalled(input.write_all(chunk)).await??;
    }
    Ok(())
}

// Reads an answer's header, waiting at most `limit` for it to begin. `None`
// says no byte of it came, so whoever reads next gets it whole.
pub(super) async fn read_head(
    output: &mut ChildStdout,
    limit: Option<Duration>,
) -> Result<Option<[u8; 32]>> {
    let mut head = [0u8; 32];
    let mut filled = match limit {
        Some(limit) => match tokio::time::timeout(limit, output.read(&mut head)).await {
            Ok(count) => count?,
            Err(_) => return Ok(None),
        },
        None => output.read(&mut head).await?,
    };
    while filled > 0 && filled < head.len() {
        match stalled(output.read(&mut head[filled..])).await?? {
            0 => filled = 0,
            count => filled += count,
        }
    }
    if filled == 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
    }
    Ok(Some(head))
}

// Reads a `bytes`-long payload. The buffer grows with the bytes that actually
// arrived, so a header's length alone allocates nothing.
pub(super) async fn read_moving(output: &mut ChildStdout, bytes: usize) -> Result<Vec<u8>> {
    let mut payload = Vec::new();
    while payload.len() < bytes {
        let mut filled = payload.len();
        payload.resize(bytes.min((filled * 2).max(1 << 20)), 0);
        while filled < payload.len() {
            let count = stalled(output.read(&mut payload[filled..])).await??;
            if count == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
            }
            filled += count;
        }
    }
    Ok(payload)
}

pub(super) struct ResponseHeader {
    pub(super) status: u16,
    pub(super) kind: u16,
    pub(super) truncated: bool,
    pub(super) document_start: bool,
    pub(super) stop_answered: bool,
    pub(super) count: usize,
    pub(super) bytes: usize,
}
impl ResponseHeader {
    pub(super) fn parse(bytes: &[u8; 32], request: u64, operation: u16) -> Result<Self> {
        let u16_at = |i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
        let u32_at = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let flags = u16_at(18);
        let parsed = Self {
            status: u16_at(6),
            kind: u16_at(16),
            truncated: flags & 1 != 0,
            document_start: flags & 2 != 0,
            stop_answered: flags & 4 != 0,
            count: u32_at(20) as usize,
            bytes: u32_at(24) as usize,
        };
        if u32_at(0) != MAGIC
            || u16_at(4) != VERSION
            || u64::from_le_bytes(bytes[8..16].try_into().unwrap()) != request
            || u32_at(28) != 0
            || parsed.status > 7
            || parsed.kind > 12
            || (parsed.kind == 11 && operation != 3)
            || (parsed.kind == 12 && operation != 4)
            || (operation == 3 && parsed.status == 0 && parsed.kind != 11)
            || (operation == 4 && parsed.status == 0 && parsed.kind != 12)
            || flags > 7
            // The flags describe a listing, so a command reply can never
            // smuggle in a claim that this browser supports the experiment,
            // and nothing else is ever cut to fit a record.
            || (flags != 0 && parsed.kind != 10)
            // Each target's own lengths are checked as it is read; the count
            // can only be as large as the fixed parts the payload has room for.
            || (parsed.kind == 10
                && (operation != 1
                    || parsed.status != 0
                    || parsed.count * TARGET_HEADER > parsed.bytes))
            || (parsed.kind != 10 && (parsed.count != 0 || (operation == 1 && parsed.status == 0)))
        {
            return Err(Error::protocol(
                "Native console returned a malformed record",
            ));
        }
        if operation == 1 && parsed.kind != 10 && !parsed.is_too_busy() {
            return Err(Error::conflict(
                "Native document listing failed; restart the session",
            ));
        }
        // An empty timeout or disconnect record is the browser retiring this
        // wire connection. With text, either is one command's outcome, such as
        // a renderer that went away mid-command; the connection stays usable
        // and `value` reports the outcome as unknown.
        if parsed.bytes == 0 && (parsed.status == 5 || parsed.status == 6) {
            return Err(Error::conflict(
                "Native session retired; restart it. Execution may have occurred",
            )
            .with_reason(Reason::uncertain(if parsed.status == 5 {
                Cause::Timeout
            } else {
                Cause::Disconnected
            })));
        }
        Ok(parsed)
    }
    // The browser did not begin with a listing or a document-start request,
    // because its own thread was busy for the half second it gives one
    // (kNativeConsoleDispatchMillis). A page's command waits instead, and is
    // answered this way only when it had begun and did not answer its Stop.
    pub(super) fn is_too_busy(&self) -> bool {
        self.status == 5 && self.bytes > 0
    }
    pub(super) fn value(&self, payload: &[u8], session: &str) -> Result<Value> {
        if self.kind == 10 {
            // Each target is its fixed part followed by its whole origin, label
            // and URL (NativeConsoleTarget), however long.
            let malformed = || Error::protocol("Native target listing is malformed");
            let mut targets = Vec::with_capacity(self.count);
            let mut ids = std::collections::BTreeSet::new();
            let mut offset = 0;
            for _ in 0..self.count {
                let record = payload
                    .get(offset..offset + TARGET_HEADER)
                    .ok_or_else(malformed)?;
                let id = u64::from_le_bytes(record[..8].try_into().unwrap());
                let size =
                    |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap()) as usize;
                let (origin_size, label_size, url_size) = (size(8), size(12), size(16));
                let flags = u16::from_le_bytes(record[20..22].try_into().unwrap());
                if id == 0 || flags & !2 != 0 || record[22..24] != [0; 2] || !ids.insert(id) {
                    return Err(malformed());
                }
                offset += TARGET_HEADER;
                let mut text = |size: usize, what: &str| -> Result<&str> {
                    let bytes = payload.get(offset..offset + size).ok_or_else(malformed)?;
                    offset += size;
                    std::str::from_utf8(bytes)
                        .map_err(|_| Error::protocol(format!("Native {what} is not UTF-8")))
                };
                let origin = text(origin_size, "origin")?;
                let label = text(label_size, "label")?;
                let url = text(url_size, "URL")?;
                targets.push(json!({"id":id.to_string(),"origin":origin,"label":label,"url":url,"main_frame":flags & 2 != 0}));
            }
            if offset != payload.len() {
                return Err(malformed());
            }
            annotate_frames(&mut targets);
            return Ok(
                json!({"contract_version":2,"session_id":session,"state":"ready","targets":targets,"truncated":self.truncated,
                    "document_start_supported":self.document_start}),
            );
        }
        if self.kind == 11 {
            let runtime: Value = serde_json::from_slice(payload)
                .map_err(|_| Error::protocol("Native runtime result is not JSON"))?;
            if !runtime.is_object() || self.status != 0 {
                return Err(Error::protocol("Invalid runtime envelope"));
            }
            let failed = matches!(
                runtime["status"].as_str(),
                Some("error" | "exception" | "rejected")
            );
            let mut result = json!({"contract_version":2,"session_id":session,"state":"ready","runtime":runtime});
            if failed {
                Reason::new(Code::ApplicationFailed).annotate(&mut result);
            }
            return Ok(result);
        }
        if self.kind == 12 {
            let document_start: Value = serde_json::from_slice(payload)
                .map_err(|_| Error::protocol("Native document-start result is not JSON"))?;
            if !document_start.is_object() || self.status != 0 {
                return Err(Error::protocol("Invalid document-start envelope"));
            }
            let failed = document_start["status"] != json!("ok");
            let mut result = json!({"contract_version":4,"session_id":session,"state":"ready","document_start":document_start});
            if failed {
                Reason::new(Code::ApplicationFailed).annotate(&mut result);
            }
            return Ok(result);
        }
        let types = [
            "undefined",
            "null",
            "boolean",
            "number",
            "string",
            "bigint",
            "symbol",
            "function",
            "object",
            "promise",
        ];
        let statuses = [
            "ok",
            "malformed",
            "stale_target",
            "forbidden",
            "exception",
            "timeout",
            "disconnected",
            "stopped",
        ];
        let text = std::str::from_utf8(payload)
            .map_err(|_| Error::protocol("Native result is not UTF-8"))?;
        let mut result = json!({"contract_version":2,"session_id":session,"state":"ready","status":statuses[self.status as usize],
            "type":types[self.kind as usize],"text":text});
        let reason = match self.status {
            1 => Some(Reason::new(Code::InvalidRequest)),
            2 => Some(Reason::new(Code::TargetUnavailable)),
            3 => Some(Reason::new(Code::StateConflict)),
            4 => Some(Reason::new(Code::ApplicationFailed)),
            5 => Some(Reason::uncertain(Cause::Timeout)),
            6 => Some(Reason::uncertain(Cause::Disconnected)),
            7 => Some(Reason::new(Code::Cancelled)),
            _ => None,
        };
        if let Some(reason) = reason {
            reason.annotate(&mut result);
        }
        Ok(result)
    }
}
