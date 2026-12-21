//! What can go wrong while reading a recording stream. The reader never
//! guesses past a failure: each one names the first place it was found, and
//! the verifier turns it into the stream's verdict.
use super::words::Pos;
use std::fmt;

/// Stable reasons, spelled the same in every result that reports one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// The file system refused a read.
    Io,
    /// A chunk header, manifest or file name is not what the contract says.
    Container,
    /// A word that no writer stores, or a field that must be 0 and is not.
    BadWord,
    /// A record names words the stream does not hold.
    CutRecord,
    /// A record that must name its own index names another.
    BadSelfIndex,
    /// A stream that does not start with `stream_begin`.
    BadStart,
    /// A blob that is not begin, data and end in a row, or is numbered wrong.
    BadBlob,
    /// A function, module, instance or blob the decoder needs is not defined.
    Undefined,
    /// A definition that disagrees with an earlier one or with its bytes.
    Inconsistent,
    /// The decoder cannot continue: the words do not describe an execution of
    /// the stored code.
    Desync,
    /// The stored code itself cannot be read.
    BadCode,
    /// A record kind this reader steps over without decoding.
    UnknownKind,
    /// A limit of the reader, not of the stream.
    Limit,
    /// The index beside the stream cannot be used; it is rebuilt from the
    /// stream, which stays the only authority.
    Index,
    /// The index has grown since the read this one goes on from, and what it
    /// says about the place asked for has changed.
    Changed,
    /// The steps were asked of a light recording, which holds none.
    StepsNotRecorded,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Reason::Io => "io",
            Reason::Container => "container",
            Reason::BadWord => "bad_word",
            Reason::CutRecord => "cut_record",
            Reason::BadSelfIndex => "bad_self_index",
            Reason::BadStart => "bad_start",
            Reason::BadBlob => "bad_blob",
            Reason::Undefined => "undefined",
            Reason::Inconsistent => "inconsistent",
            Reason::Desync => "desync",
            Reason::BadCode => "bad_code",
            Reason::UnknownKind => "unknown_kind",
            Reason::Limit => "limit",
            Reason::Index => "index",
            Reason::Changed => "changed",
            Reason::StepsNotRecorded => "steps_not_recorded",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StreamError {
    pub reason: Reason,
    pub message: String,
    /// The first place the failure was found, when it has one.
    pub pos: Option<Pos>,
}

pub type Result<T> = std::result::Result<T, StreamError>;

impl StreamError {
    pub fn new(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            pos: None,
        }
    }
    pub fn at(reason: Reason, pos: Pos, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            pos: Some(pos),
        }
    }
    pub fn at_word(reason: Reason, word: u64, message: impl Into<String>) -> Self {
        Self::at(reason, Pos::new(word, 0), message)
    }
    pub fn with_pos(mut self, pos: Pos) -> Self {
        self.pos.get_or_insert(pos);
        self
    }
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.pos {
            Some(pos) => write!(
                f,
                "{} at word {} bit {}: {}",
                self.reason.name(),
                pos.word,
                pos.bits,
                self.message
            ),
            None => write!(f, "{}: {}", self.reason.name(), self.message),
        }
    }
}

impl std::error::Error for StreamError {}

impl From<std::io::Error> for StreamError {
    fn from(error: std::io::Error) -> Self {
        StreamError::new(Reason::Io, error.to_string())
    }
}
