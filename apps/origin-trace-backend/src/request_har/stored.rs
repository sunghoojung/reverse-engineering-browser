//! A HAR entry whose body texts stay in their artifacts. A body is checked
//! against its record first, a piece at a time, and read again as the entry is
//! written, so an archive holds one piece of a body in memory at any size.
use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::Value;

use super::messages::Messages;
use crate::error::{Error, Result};
use crate::evidence;

/// Bytes of a body in memory at a time. A multiple of three, so the base64 of
/// the pieces is the base64 of the body.
pub(super) const PIECE: usize = 96 * 1024;

/// The bytes of a retained body, which were the ones its record names when it
/// was opened. The file stays open, so a cleared store cannot take it away.
pub(super) struct Stored {
    file: File,
    modified: Option<SystemTime>,
    artifact: String,
    pub size: u64,
    /// The bytes are not UTF-8, so their text is base64.
    pub base64: bool,
    /// The bytes could not be read again, or were no longer the same.
    failed: Cell<bool>,
}

impl Stored {
    pub fn open(root: &Path, artifact: &Value) -> Result<Self> {
        let (mut text, mut is_text) = (Utf8::default(), true);
        let file = evidence::verified(root, artifact, PIECE, &mut |piece| {
            is_text = is_text && text.push(piece, |_| ());
        })?;
        let metadata = file.metadata()?;
        Ok(Self {
            modified: metadata.modified().ok(),
            size: metadata.len(),
            base64: !(is_text && text.0.is_empty()),
            artifact: artifact["artifact_id"].as_str().unwrap_or("").to_owned(),
            file,
            failed: Cell::new(false),
        })
    }

    /// Reads the bytes again and calls `write` with each piece of their text
    /// until it returns false.
    fn pieces(&self, write: &mut dyn FnMut(&str) -> bool) -> io::Result<()> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))?;
        let mut piece = Vec::with_capacity(PIECE);
        let (mut text, mut read, mut going) = (Utf8::default(), 0, true);
        while going {
            piece.clear();
            if file.take(PIECE as u64).read_to_end(&mut piece)? == 0 {
                let same = file.metadata()?.modified().ok() == self.modified;
                if same && read == self.size && text.0.is_empty() {
                    return Ok(());
                }
                return Err(io::ErrorKind::InvalidData.into());
            }
            read += piece.len() as u64;
            if self.base64 {
                going = write(&STANDARD.encode(&piece));
            } else if !text.push(&piece, |text| going = write(text)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }

    /// An error once the text was written and could not be read whole.
    fn check(&self) -> Result<()> {
        if self.failed.get() {
            return Err(Error::new(
                500,
                format!(
                    "Artifact {} changed or could not be read while its body was written",
                    self.artifact
                ),
            ));
        }
        Ok(())
    }
}

/// The text of the body. A failed read ends it early and is kept for `check`:
/// the JSON string it is written into has to be closed either way.
impl std::fmt::Display for Stored {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut written = Ok(());
        let read = self.pieces(&mut |text| {
            written = out.write_str(text);
            written.is_ok()
        });
        self.failed.set(self.failed.get() || read.is_err());
        written
    }
}
impl Serialize for Stored {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// Bytes that arrive in pieces, as text cut between characters. Holds the
/// start of a character whose end has not arrived.
#[derive(Default)]
struct Utf8(Vec<u8>);
impl Utf8 {
    /// False once the bytes are not UTF-8.
    fn push(&mut self, piece: &[u8], write: impl FnOnce(&str)) -> bool {
        self.0.extend_from_slice(piece);
        let whole = match std::str::from_utf8(&self.0) {
            Ok(text) => {
                write(text);
                self.0.len()
            }
            Err(error) if error.error_len().is_none() => {
                let whole = error.valid_up_to();
                write(std::str::from_utf8(&self.0[..whole]).expect("valid up to here"));
                whole
            }
            Err(_) => return false,
        };
        self.0.drain(..whole);
        true
    }
}

/// One entry of the archive. `document` has an empty string where the text of
/// a stored body goes and an empty list where the messages of a WebSocket go,
/// and is written with them.
pub(crate) struct Entry {
    pub document: Value,
    pub(super) request_body: Option<Stored>,
    pub(super) response_body: Option<Stored>,
    pub(super) messages: Option<Messages>,
}

/// What stays in its artifacts until the entry is written.
#[derive(Clone, Copy)]
enum Kept<'a> {
    Body(&'a Stored),
    Messages(&'a Messages),
}
impl Serialize for Kept<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Body(body) => body.serialize(serializer),
            Self::Messages(messages) => messages.serialize(serializer),
        }
    }
}

/// Where the text of a stored body, or the list of messages, goes from the top
/// of the entry.
type Text<'a> = (&'static [&'static str], Kept<'a>);

impl Entry {
    fn texts(&self) -> Vec<Text<'_>> {
        let request = self.request_body.as_ref().map(|body| {
            let path: &[&str] = if body.base64 {
                &["request", "postData", "_reb_base64"]
            } else {
                &["request", "postData", "text"]
            };
            (path, Kept::Body(body))
        });
        let response = self
            .response_body
            .as_ref()
            .map(|body| (&["response", "content", "text"][..], Kept::Body(body)));
        let messages = self
            .messages
            .as_ref()
            .map(|messages| (&["_webSocketMessages"][..], Kept::Messages(messages)));
        request
            .into_iter()
            .chain(response)
            .chain(messages)
            .collect()
    }

    /// An error once the entry was written and something in it is cut short.
    pub(super) fn check(&self) -> Result<()> {
        self.texts()
            .into_iter()
            .try_for_each(|(_, kept)| match kept {
                Kept::Body(body) => body.check(),
                Kept::Messages(messages) => messages.check(),
            })
    }

    /// The entry with its body texts in memory, for a caller that reads them.
    /// A body of bytes that are no text keeps its place and size, and stays
    /// empty: its base64 says nothing to a reader of texts. It has no messages:
    /// they are of any length.
    pub(super) fn with_texts(mut self) -> Result<Value> {
        let texts: Vec<_> = self
            .texts()
            .into_iter()
            .filter_map(|(path, kept)| match kept {
                Kept::Body(body) if !body.base64 => Some((path, body.to_string())),
                _ => None,
            })
            .collect();
        self.check()?;
        for (path, text) in texts {
            let mut place = &mut self.document;
            for key in path {
                place = &mut place[key];
            }
            *place = Value::String(text);
        }
        Ok(self.document)
    }
}

impl Serialize for Entry {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        Filled {
            value: &self.document,
            texts: self.texts(),
        }
        .serialize(serializer)
    }
}

/// `value` as it serializes itself, but for the texts below it.
struct Filled<'a> {
    value: &'a Value,
    texts: Vec<Text<'a>>,
}
impl Serialize for Filled<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let Some(object) = self.value.as_object().filter(|_| !self.texts.is_empty()) else {
            return self.value.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(object.len()))?;
        for (key, value) in object {
            let texts: Vec<Text<'_>> = self
                .texts
                .iter()
                .filter(|(path, _)| path[0] == key)
                .map(|(path, kept)| (&path[1..], *kept))
                .collect();
            match texts.as_slice() {
                [([], kept)] => map.serialize_entry(key, kept)?,
                _ => map.serialize_entry(key, &Filled { value, texts })?,
            }
        }
        map.end()
    }
}

/// The bytes `entries` take in the archive, or None once they pass `most`: a
/// body is read no further than it takes to know that it is over.
pub(super) fn bytes_within(entries: &[Entry], most: usize) -> Option<usize> {
    struct Left(usize);
    impl io::Write for Left {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let left = self.0.checked_sub(bytes.len());
            self.0 = left.ok_or(io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut left = Left(most);
    for entry in entries {
        serde_json::to_writer(&mut left, entry).ok()?;
        // The comma before the next one.
        left.0 = left.0.checked_sub(1)?;
    }
    Some(most - left.0)
}
