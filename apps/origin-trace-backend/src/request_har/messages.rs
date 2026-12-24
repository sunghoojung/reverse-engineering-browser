//! What a WebSocket said, as the messages of its HAR entry. HAR 1.2 has no
//! place for them. Chrome writes them in `_webSocketMessages`, one object for
//! each with `type`, `time`, `opcode` and `data`, and other tools read that
//! form, so it is the one written here. Every segment of the log is checked
//! against its record before the entry is written and read again while it is,
//! one at a time, so an archive holds one segment in memory whatever a
//! connection said.
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use base64::engine::general_purpose::STANDARD;
use base64::write::{EncoderStringWriter, StrConsumer};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::{Value, json};

use super::{Entry, Export, bodies::Gap};
use crate::error::{Error, Result};
use crate::websocket::{
    read::{Item, Log, Message, UNFINISHED},
    store::{Connection, Part},
};

const PART: &str = "websocket_messages";
/// The session kept sizes and no contents.
const NOT_KEPT: &str = "not_kept";
/// The connection has no end yet, so more messages may follow.
const NO_END: &str = "no_end_recorded";
/// Messages read at a time, and the bytes of each that are read with them. A
/// longer one is copied out of its segments a piece at a time.
const PAGE: usize = 4096;
const AT_ONCE: usize = 4096;
/// An export ends when its client goes away, which the writer tells it.
static NEVER: AtomicBool = AtomicBool::new(false);

/// Makes `entry` that of the WebSocket `row` is, with what it said.
pub(super) fn attach(entry: &mut Entry, row: &Value, export: &Export) -> Result<()> {
    entry.document["_resourceType"] = json!("websocket");
    entry.document["_reb"]["websocket"] = row["socket"].clone();
    if !export.messages {
        return Ok(());
    }
    let gaps = match export.requests.with(|index| index.connection_log(row))? {
        Some((connection, parts)) => {
            let (messages, gaps) = Messages::open(export.artifacts, connection, parts)?;
            entry.messages = Some(messages);
            gaps
        }
        // Only the page's request is stored.
        None => vec![Gap::new(PART, "no_record")],
    };
    entry.document["_webSocketMessages"] = json!([]);
    if let Some(missing) = entry.document["_reb"]["missing"].as_array_mut() {
        missing.extend(gaps.iter().map(Gap::document));
    }
    Ok(())
}

/// The messages of one connection, left in the segments of its log.
pub(crate) struct Messages {
    root: PathBuf,
    connection: Connection,
    parts: Vec<Part>,
    failed: RefCell<Option<String>>,
}

impl Messages {
    /// The log of a row's connection, and what of it the archive lacks.
    pub(super) fn open(
        root: &Path,
        connection: Connection,
        mut parts: Vec<Part>,
    ) -> Result<(Self, Vec<Gap>)> {
        let mut gaps: Vec<Gap> = Vec::new();
        let mut gap = |reason: &str, artifact: Option<u64>| {
            if !gaps.iter().any(|gap| gap.reason == reason) {
                let mut new = Gap::new(PART, reason);
                new.artifact = artifact.map(|id| id.to_string());
                gaps.push(new);
            }
        };
        let read = parts.clone();
        let mut log = Log::new(root, connection, read, &NEVER).without_wire_sizes();
        // What single messages lack, in segments that are stored too.
        let mut lacking = BTreeSet::new();
        for (at, part) in parts.iter_mut().enumerate() {
            match log.open(at)? {
                Err(reason) => {
                    gap(&reason, None);
                    part.lost = Some(reason);
                }
                Ok(_) if part.cut => gap("captured_cut", Some(part.artifact)),
                Ok(_) => {}
            }
            let mut offset = part.position();
            while offset < part.end() {
                let items = log.at([(offset, part.end())], PAGE, 0)?;
                let Some(last) = items.last() else { break };
                offset = last.end();
                lacking.extend(items.iter().filter_map(|item| match item {
                    Item::Message(message) => lack(message).map(str::to_owned),
                    Item::Lost { reason, .. } => Some(reason.clone()),
                }));
            }
        }
        for reason in &lacking {
            gap(reason, None);
        }
        let connection = log.connection;
        let said = connection.messages[0].saturating_add(connection.messages[1]) > 0;
        // A session that kept no logs has only the totals.
        if said && (connection.payloads == Some(false) || parts.is_empty()) {
            gap(NOT_KEPT, None);
        }
        if connection.closed.is_none() && connection.refused.is_none() {
            gap(NO_END, None);
        }
        Ok((
            Self {
                root: root.to_owned(),
                connection,
                parts,
                failed: RefCell::new(None),
            },
            gaps,
        ))
    }

    fn fail(&self, error: &Error) {
        self.failed
            .borrow_mut()
            .get_or_insert_with(|| error.message.clone());
    }

    /// An error once the list was written and is cut short.
    pub(super) fn check(&self) -> Result<()> {
        match &*self.failed.borrow() {
            Some(message) => Err(Error::new(
                500,
                format!(
                    "A WebSocket's messages could not be read while they were written: {message}"
                ),
            )),
            None => Ok(()),
        }
    }
}

/// Why a message is not whole here, if it is not.
fn lack(message: &Message) -> Option<&str> {
    match &message.lost {
        Some(reason) => Some(reason),
        None if !message.finished => Some(UNFINISHED),
        None => (!message.kept).then_some(NOT_KEPT),
    }
}

impl Serialize for Messages {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let (connection, parts) = (self.connection.clone(), self.parts.clone());
        let log = Log::new(&self.root, connection, parts, &NEVER).without_wire_sizes();
        let log = RefCell::new(log);
        let total = log.borrow().total();
        let mut list = serializer.serialize_seq(None)?;
        let mut offset = 0;
        while offset < total && self.failed.borrow().is_none() {
            let page = log.borrow_mut().page(offset, PAGE, AT_ONCE);
            let items = match page {
                Ok(items) => items,
                Err(error) => {
                    self.fail(&error);
                    break;
                }
            };
            let Some(last) = items.last() else { break };
            offset = last.end();
            for item in &items {
                if let Item::Message(message) = item {
                    list.serialize_element(&Written {
                        list: self,
                        log: &log,
                        message,
                    })?;
                }
            }
        }
        list.end()
    }
}

/// One message in Chrome's form. The fields Chrome has no name for start with
/// `_reb`: its number among those of its direction, so that a message the store
/// lacks shows as a step in them, and what one that is not whole lacks.
struct Written<'a, 'l> {
    list: &'a Messages,
    log: &'a RefCell<Log<'l>>,
    message: &'a Message,
}
impl Serialize for Written<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let message = self.message;
        let mut map = serializer.serialize_map(None)?;
        let kind = if message.direction == 0 {
            "send"
        } else {
            "receive"
        };
        map.serialize_entry("type", kind)?;
        map.serialize_entry("time", &(message.time_ns as f64 / 1e9))?;
        map.serialize_entry("opcode", &message.opcode)?;
        map.serialize_entry("data", &Data(self))?;
        map.serialize_entry("_reb_number", &message.number)?;
        if let Some(missing) = lack(message) {
            map.serialize_entry("_reb_length", &message.length)?;
            map.serialize_entry("_reb_missing", missing)?;
        }
        map.end()
    }
}

/// What a message said: a text as it is and a binary one in base64, as Chrome
/// writes them, up to the first place where bytes are missing.
struct Data<'a, 'l>(&'a Written<'a, 'l>);
impl Serialize for Data<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}
impl fmt::Display for Data<'_, '_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Written { list, log, message } = self.0;
        let mut writer = Writer::new(out, message.opcode == 1);
        if message.stored == message.preview.len() as u64 {
            writer.put(&message.preview);
        } else {
            let mut log = log.borrow_mut();
            if let Err(error) = log.copy(message, 0, u64::MAX, |bytes| writer.put(bytes)) {
                list.fail(&error);
            }
        }
        writer.end()
    }
}

type Encoder<'a, 'f> =
    EncoderStringWriter<'static, base64::engine::GeneralPurpose, Strings<'a, 'f>>;
/// Bytes that arrive in pieces, written as text cut between characters or as
/// one base64 string.
enum Writer<'a, 'f> {
    Text { out: Strings<'a, 'f>, rest: Vec<u8> },
    Binary(Box<Encoder<'a, 'f>>),
}
struct Strings<'a, 'f> {
    out: &'a mut fmt::Formatter<'f>,
    failed: Cell<bool>,
}
impl StrConsumer for Strings<'_, '_> {
    fn consume(&mut self, text: &str) {
        // Once the client has gone nothing more is written.
        if !self.failed.get() {
            self.failed.set(self.out.write_str(text).is_err());
        }
    }
}

impl<'a, 'f> Writer<'a, 'f> {
    fn new(out: &'a mut fmt::Formatter<'f>, text: bool) -> Self {
        let out = Strings {
            out,
            failed: Cell::new(false),
        };
        if text {
            Self::Text {
                out,
                rest: Vec::new(),
            }
        } else {
            Self::Binary(Box::new(Encoder::from_consumer(out, &STANDARD)))
        }
    }

    fn put(&mut self, bytes: &[u8]) {
        match self {
            Self::Text { out, rest } => {
                rest.extend_from_slice(bytes);
                let cut = whole_characters(rest);
                out.consume(&String::from_utf8_lossy(&rest[..cut]));
                rest.drain(..cut);
            }
            Self::Binary(encoder) => {
                use std::io::Write;
                encoder
                    .write_all(bytes)
                    .expect("a string writer takes every byte");
            }
        }
    }

    fn end(self) -> fmt::Result {
        let out = match self {
            Self::Text { mut out, rest } => {
                out.consume(&String::from_utf8_lossy(&rest));
                out
            }
            Self::Binary(encoder) => encoder.into_inner(),
        };
        if out.failed.get() {
            Err(fmt::Error)
        } else {
            Ok(())
        }
    }
}

/// How many of the bytes come before a character that is still arriving.
fn whole_characters(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find_map(|back| {
            let at = bytes.len() - back;
            let width = match bytes[at] {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                0x80..=0xbf => return None,
                _ => 1,
            };
            Some(if width > back { at } else { bytes.len() })
        })
        .unwrap_or(bytes.len())
}
