//! The reads of one WebSocket and its messages (protocol/native-websocket-v1.md).
//! The request index names the connection and the segments of its log; its lock
//! is free again before any segment is read.

use super::response::{etag_json, matches_etag, not_modified};
use super::streamed::Spool;
use super::{App, Query};
use crate::{
    artifact_lookup,
    artifact_text::{Encoding, piece},
    error::{Error, Result},
    evidence,
    request_index::{Socket, SocketQuery},
    websocket::{
        document,
        read::{Hole, Item, Log, Message, NOT_IN_STORE},
        records::DIRECTIONS,
        scan::Filter,
        store,
    },
};
use axum::{
    http::{HeaderMap, HeaderValue},
    response::Response,
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const NAMES: [&str; 3] = ["session_id", "request_id", "process_id"];
const MESSAGES: usize = 100;
const MAX_MESSAGES: usize = 1000;
const PREVIEW: &str = "256";
const MAX_PREVIEW: u64 = 4096;
/// How long one call searches a log for what a filter matches. The next call
/// goes on where it stopped.
const SEARCH: Duration = Duration::from_secs(2);

fn wanted(q: &Query) -> Result<SocketQuery> {
    q.number("session_id", None, 64, true)?;
    q.number("request_id", None, 64, true)?;
    Ok(SocketQuery {
        session: q.required("session_id")?.to_owned(),
        request: q.required("request_id")?.to_owned(),
        process: match q.one("process_id")? {
            Some(_) => Some(q.number("process_id", None, 32, true)? as u32),
            None => None,
        },
    })
}

fn choice(q: &Query, name: &str, names: [&str; 2]) -> Result<Option<usize>> {
    match q.one(name)? {
        None => Ok(None),
        Some(value) => match names.iter().position(|known| *known == value) {
            Some(at) => Ok(Some(at)),
            None => Err(Error::bad(format!(
                "{name} must be {} or {}",
                names[0], names[1]
            ))),
        },
    }
}

fn direction(q: &Query) -> Result<Option<usize>> {
    choice(q, "direction", DIRECTIONS)
}

fn optional(q: &Query, name: &str) -> Result<Option<u64>> {
    q.one(name)?
        .is_some()
        .then(|| q.number(name, None, 64, false))
        .transpose()
}

fn filter(q: &Query) -> Result<Filter> {
    let text = q.one("q")?.filter(|text| !text.is_empty());
    if text.is_some_and(|text| text.len() > 4096) {
        return Err(Error::bad("q is longer than 4096 bytes"));
    }
    Ok(Filter {
        direction: direction(q)?,
        opcode: choice(q, "opcode", ["text", "binary"])?.map(|at| at as u8 + 1),
        min_size: optional(q, "min_size")?,
        max_size: optional(q, "max_size")?,
        from_ns: optional(q, "from_ns")?,
        to_ns: optional(q, "to_ns")?,
        text: text.map(str::to_owned),
    })
}

/// What an answer about a connection cannot say, in one sentence that every
/// projection of it keeps.
fn incomplete(socket: &Socket) -> Option<&'static str> {
    if socket.index["complete"] == false {
        return Some("Index behind the store: newer messages may be missing. Ask again.");
    }
    if socket.connection.is_none() {
        return Some(
            "Only the page's request is stored. The browser has no record of this connection, so its messages are not known.",
        );
    }
    (socket.recorder.is_some_and(|recorder| !recorder.logs)
        && socket.connection.as_ref().is_some_and(|c| c.records == 0))
    .then_some("This session kept no message logs. Only the totals of a connection are known.")
}

/// The identity every answer about a connection starts with.
fn head(format: &str, socket: &Socket) -> Value {
    let root = &socket.row["root"];
    json!({
        "format": format,
        "session_id": root["session_id"],
        "process_id": root["process_id"],
        "request_id": root["request_id"],
        "incomplete": incomplete(socket),
        "index": socket.index,
    })
}

/// Names the parts whose artifact the manifest does not have, as the parts
/// that failed are named, so a count of what is lost holds for the store.
fn mark_absent(root: &Path, parts: &mut [store::Part]) -> Result<()> {
    let ids: Vec<String> = parts
        .iter()
        .filter(|part| part.lost.is_none())
        .map(|part| part.artifact.to_string())
        .collect();
    let deadline = Instant::now() + artifact_lookup::LOOKUP_DEADLINE;
    let named: Vec<&str> = ids.iter().map(String::as_str).collect();
    let found = artifact_lookup::find_many(root, &named, deadline)?;
    for part in parts.iter_mut().filter(|part| part.lost.is_none()) {
        if !found.contains_key(&part.artifact.to_string()) {
            part.lost = Some(NOT_IN_STORE.into());
        }
    }
    Ok(())
}

impl App {
    async fn socket(&self, q: &Query) -> Result<Socket> {
        let wanted = wanted(q)?;
        // As the list of stored artifacts was before it was asked for the log's
        // segments: one that comes meanwhile gives the next answer another tag.
        let listed = evidence::resource_etag(&self.options.artifacts.join("manifest.jsonl"), "");
        let mut socket = self
            .requests
            .run(move |index| index.websocket(&wanted))
            .await?;
        socket.marker = format!("{listed}:{}", socket.marker);
        Ok(socket)
    }

    fn socket_etag(&self, socket: &Socket, raw_query: &str) -> String {
        evidence::resource_etag(
            &self.options.store,
            &format!("websocket:{}:{raw_query}", socket.marker),
        )
    }

    pub(super) async fn websocket_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        q.only(&NAMES, &[])?;
        let mut socket = self.socket(&q).await?;
        let etag = Some(self.socket_etag(&socket, raw_query));
        if matches_etag(headers, etag.as_deref()) {
            return Ok(not_modified(etag.as_deref().unwrap()));
        }
        let root = self.options.artifacts.clone();
        let value = self
            .cancellable(move |cancelled| {
                let mut answer = head("reb-websocket-v1", &socket);
                answer["recorder"] = document::recorder(socket.recorder);
                if let Some(connection) = socket.connection.take() {
                    // While a connection goes on its newest segment may not be
                    // confirmed yet, which is no loss.
                    if connection.closed.is_some() {
                        mark_absent(&root, &mut socket.parts)?;
                    }
                    let loss = store::loss_of(&connection, &socket.parts, |_| false);
                    socket.row["socket"] = document::connection(&connection, &loss);
                    let mut log = Log::new(&root, connection, socket.parts, cancelled);
                    let (endings, whole) = log.endings()?;
                    answer["connection"] =
                        document::detail(&log.connection, &log.parts, &endings, whole);
                } else {
                    answer["connection"] = Value::Null;
                }
                answer["request"] = socket.row;
                Ok(answer)
            })
            .await?;
        etag_json(value, headers, etag)
    }

    pub(super) async fn websocket_messages_route(
        &self,
        q: Query,
        raw_query: &str,
        headers: &HeaderMap,
    ) -> Result<Response> {
        q.only(
            &NAMES,
            &[
                "offset",
                "limit",
                "direction",
                "opcode",
                "min_size",
                "max_size",
                "from_ns",
                "to_ns",
                "q",
                "preview_bytes",
            ],
        )?;
        let filter = filter(&q)?;
        let offset = q.number("offset", Some("0"), 64, false)?;
        let limit = q.limit(MESSAGES, MAX_MESSAGES)?;
        let preview = q.number("preview_bytes", Some(PREVIEW), 64, false)?;
        if preview > MAX_PREVIEW {
            return Err(Error::bad(format!(
                "preview_bytes must be at most {MAX_PREVIEW}. Read a whole message with get_websocket_message"
            )));
        }
        let mut socket = self.socket(&q).await?;
        let etag = Some(self.socket_etag(&socket, raw_query));
        if matches_etag(headers, etag.as_deref()) {
            return Ok(not_modified(etag.as_deref().unwrap()));
        }
        let (root, scans) = (self.options.artifacts.clone(), self.socket_scans.clone());
        let (value, settled) = self
            .cancellable(move |cancelled| {
                let mut answer = head("reb-websocket-messages-v1", &socket);
                answer["socket"] = socket.row["socket"].take();
                let connection = socket.connection.take();
                let Some(connection) = connection else {
                    page(&mut answer, offset, limit, &Page::default());
                    return Ok((answer, true));
                };
                let mut log = Log::new(&root, connection, socket.parts, cancelled);
                let goes_on = !log.is_over();
                let total = log.total();
                let page_of = if filter.active() {
                    let deadline = Instant::now() + SEARCH;
                    let found =
                        scans.find(&socket.epoch, &mut log, &filter, deadline, cancelled)?;
                    let from = offset.min(found.matches.len());
                    let items = log.at(found.matches.from(from), limit, preview as usize)?;
                    let end = from + items.iter().map(Item::count).sum::<u64>();
                    let more = end < found.matches.len() || !found.complete;
                    Page {
                        items,
                        total,
                        matching: found.matches.len(),
                        next: more.then_some(end),
                        resume: goes_on.then_some(found.settled),
                        search: json!({
                            "complete": found.complete,
                            "searched": found.searched,
                            "searched_segments": found.segments,
                            "not_judged": found.unjudged,
                        }),
                        settled: found.complete,
                    }
                } else {
                    let items = log.page(offset, limit, preview as usize)?;
                    let end = items.last().map_or(offset, |item| item.end());
                    Page {
                        items,
                        total,
                        matching: total,
                        next: (end < total).then_some(end),
                        resume: goes_on.then(|| log.settled()).transpose()?,
                        search: Value::Null,
                        settled: true,
                    }
                };
                page(&mut answer, offset, limit, &page_of);
                Ok((answer, page_of.settled))
            })
            .await?;
        etag_json(value, headers, etag.filter(|_| settled))
    }

    pub(super) async fn websocket_message_route(&self, q: Query) -> Result<Value> {
        q.only(
            &NAMES,
            &["direction", "number", "offset", "length", "encoding"],
        )?;
        let (direction, number) = named_message(&q)?;
        let offset = q.number("offset", Some("0"), 64, false)?;
        let encoding = q.one("encoding")?.map(|raw| Encoding::parse(Some(raw)));
        let encoding = encoding.transpose()?;
        let length = optional(&q, "length")?;
        if length == Some(0) {
            return Err(Error::bad("length must be positive"));
        }
        let socket = self.socket(&q).await?;
        let root = self.options.artifacts.clone();
        self.cancellable(move |cancelled| {
            let mut answer = head("reb-websocket-message-v1", &socket);
            let (mut log, found) = message(&root, socket, direction, number, cancelled)?;
            let message = match found {
                Ok(message) => message,
                Err(reason) => {
                    answer["message"] = Value::Null;
                    answer["direction"] = json!(DIRECTIONS[direction]);
                    answer["number"] = json!(number);
                    answer["missing"] = json!(reason);
                    return Ok(answer);
                }
            };
            if offset > message.length {
                return Err(Error::bad(format!(
                    "offset is past the end of the message, which has {} bytes",
                    message.length
                )));
            }
            // Text reads as text and a binary message as hex, unless the
            // caller says otherwise.
            let encoding = encoding.unwrap_or(if message.opcode == 1 {
                Encoding::Utf8
            } else {
                Encoding::Hex
            });
            let length = usize::try_from(length.unwrap_or(u64::MAX))
                .unwrap_or(usize::MAX)
                .min(encoding.page_bytes());
            // Three more bytes let a UTF-8 page finish its last character.
            let ahead = if encoding == Encoding::Utf8 { 3 } else { 0 };
            let (window, holes) = log.bytes(&message, offset, length + ahead)?;
            let end = offset + window.len() as u64;
            let at_end = end >= message.length || holes.iter().any(|hole| hole.offset == end);
            let read = piece(&window, offset > 0, length, at_end, encoding, false);
            let from = offset + read.start as u64;
            let next = after(from + read.used as u64, &message, &holes);
            answer["message"] = document::message(&message);
            answer["encoding"] = json!(encoding.name());
            answer["offset"] = json!(from);
            answer["length"] = json!(read.used);
            answer["next_offset"] = json!(next);
            answer["complete"] =
                json!(message.finished && from == 0 && read.used as u64 == message.length);
            answer["replacements"] = json!(read.replacements);
            answer["holes"] = json!(document::holes(&holes));
            answer["page_limit_bytes"] = json!(encoding.page_bytes());
            answer["text"] = json!(read.text);
            Ok(answer)
        })
        .await
    }

    /// The bytes of one message, for the application: from `offset` up to the
    /// first place where some are missing, however large it is.
    pub(super) async fn websocket_message_content_route(&self, q: Query) -> Result<Response> {
        q.only(&NAMES, &["direction", "number", "offset", "limit"])?;
        let (direction, number) = named_message(&q)?;
        let offset = q.number("offset", Some("0"), 64, false)?;
        let limit = optional(&q, "limit")?.unwrap_or(u64::MAX);
        let socket = self.socket(&q).await?;
        let root = self.options.artifacts.clone();
        self.cancellable(move |cancelled| {
            let (mut log, found) = message(&root, socket, direction, number, cancelled)?;
            let message = found.map_err(|reason| {
                Error::new(404, format!("The message is not stored: {reason}"))
            })?;
            let mut answer = Spool::bytes(cancelled);
            let mut written = 0u64;
            log.copy(&message, offset, offset.saturating_add(limit), |bytes| {
                written += bytes.len() as u64;
                answer.write(bytes);
            })?;
            let mut response = answer.finish("message")?;
            let headers = response.headers_mut();
            headers.insert(
                "content-security-policy",
                HeaderValue::from_static("sandbox"),
            );
            headers.insert(
                "content-disposition",
                HeaderValue::from_static("attachment; filename=\"message.bin\""),
            );
            headers.insert("x-message-bytes", HeaderValue::from(message.length));
            headers.insert(
                "x-message-whole",
                HeaderValue::from_static(
                    if message.finished && offset == 0 && written == message.length {
                        "true"
                    } else {
                        "false"
                    },
                ),
            );
            Ok(response)
        })
        .await
    }
}

fn named_message(q: &Query) -> Result<(usize, u64)> {
    let direction =
        direction(q)?.ok_or_else(|| Error::bad("direction is required: sent or received"))?;
    Ok((direction, q.number("number", None, 64, false)?))
}

type Found<'a> = (Log<'a>, std::result::Result<Message, String>);

fn message<'a>(
    root: &'a Path,
    socket: Socket,
    direction: usize,
    number: u64,
    cancelled: &'a AtomicBool,
) -> Result<Found<'a>> {
    let Some(connection) = socket.connection else {
        return Err(Error::new(
            404,
            "The browser has no record of this connection, so it has no messages",
        ));
    };
    let mut log = Log::new(root, connection, socket.parts, cancelled);
    let found = log.message(direction, number)?;
    Ok((log, found))
}

/// Where the next page of a message starts: past a hole, when its size is
/// known, and nowhere after the last byte.
fn after(reached: u64, message: &Message, holes: &[Hole]) -> Option<u64> {
    let next = match holes.iter().find(|hole| hole.offset == reached) {
        Some(hole) => reached + hole.length?,
        None => reached,
    };
    (next < message.length).then_some(next)
}

#[derive(Default)]
struct Page {
    items: Vec<Item>,
    total: u64,
    matching: u64,
    next: Option<u64>,
    /// Where to read on later, while the connection goes on.
    resume: Option<u64>,
    search: Value,
    settled: bool,
}

fn page(answer: &mut Value, offset: u64, limit: usize, page: &Page) {
    answer["total"] = json!(page.total);
    answer["matching"] = json!(page.matching);
    answer["search"] = page.search.clone();
    answer["offset"] = json!(offset);
    answer["limit"] = json!(limit);
    answer["returned"] = json!(page.items.len());
    answer["next_offset"] = json!(page.next);
    answer["resume_offset"] = json!(page.resume);
    answer["messages"] = page.items.iter().map(document::item).collect();
}
