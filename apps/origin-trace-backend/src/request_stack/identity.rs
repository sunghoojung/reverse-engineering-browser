//! Script identities: the newest `script_identity` per script, the retained
//! source it names, and the positions and names read from that source or from
//! a Wasm module's name section.
use super::{IDENTITY_V2_SOURCE_LIMIT, Scope, u32_at, u64_at};
use std::collections::{BTreeSet, HashMap};

/// Script IDs are read per renderer process and isolate.
pub type IdentityKey = (u32, u64, u32);

/// The newest `script_identity` per script ID, from one process's records.
#[derive(Clone, Debug)]
pub struct Identity {
    pub(crate) wasm: bool,
    pub(crate) eval: bool,
    pub(crate) retained: bool,
    /// The source was to be retained, but the renderer's artifact transfer
    /// was backlogged, so its text was not sent.
    pub(crate) backlog: bool,
    pub(crate) start_line: u32,
    pub(crate) start_column: u32,
    /// The execution context ID of the script's realm: one per document,
    /// so a stack that changes realm crossed a frame boundary.
    pub(crate) realm: u64,
    pub(crate) sha256: Option<[u8; 32]>,
}

impl Identity {
    /// A one-based line and column of the script's artifact as a position in
    /// its document: the script's start line is added, and its start column
    /// only on its first line.
    pub(crate) fn document_position(&self, line: u64, column: u64) -> (u64, u64) {
        let column = if line == 1 {
            u64::from(self.start_column) + column
        } else {
            column
        };
        (u64::from(self.start_line) + line, column)
    }
}

/// The retained source of a frame's script, which `find` looks up by the
/// script's identity and digest, or the first reason there is none.
pub(crate) fn find_source<'a, T>(
    identity: Option<&'a Identity>,
    find: impl FnOnce(&'a Identity, &[u8; 32]) -> Option<T>,
) -> std::result::Result<(&'a Identity, T), &'static str> {
    let identity = identity.ok_or("script_identity_missing")?;
    let sha = identity.sha256.as_ref().ok_or("source_unavailable")?;
    let found = find(identity, sha).ok_or(if identity.wasm || identity.retained {
        "source_artifact_missing"
    } else if identity.backlog {
        "source_backlog"
    } else {
        "source_not_retained"
    })?;
    Ok((identity, found))
}

/// A script identity's isolate key (zero on the document main thread), its
/// script ID and what it says about the source. Version 2 names the isolate;
/// version 3 digests a source of any length, so it never sets
/// source_too_large (0x04), and adds source_backlog (0x20).
pub fn decode_identity(payload: &[u8]) -> Option<(u64, u32, Identity)> {
    if payload.len() != 128
        || !matches!(payload[..4], [1..=3, 0, 128, 0])
        || payload[6..8] != [0, 0]
        || payload[20..24] != [0; 4]
    {
        return None;
    }
    let any_length = payload[0] == 3;
    let scope = if payload[0] >= 2 {
        if payload[88..].iter().any(|b| *b != 0) {
            return None;
        }
        Scope::read(&payload[72..88])?
    } else {
        if payload[72..].iter().any(|b| *b != 0) {
            return None;
        }
        Scope::DOCUMENT
    };
    let (kind, flags) = (payload[4], payload[5]);
    let script = u32_at(payload, 8);
    let length = u64_at(payload, 32);
    let digest = &payload[40..72];
    let retention = flags & 0x3e;
    let shape = script != 0
        && u64_at(payload, 24) != 0
        && flags & !0x3f == 0
        && flags & if any_length { 0x04 } else { 0x20 } == 0
        && retention & retention.wrapping_sub(1) == 0
        && matches!(kind, 1 | 2)
        && (kind != 2 || flags & !0x0c == 0)
        && (kind != 1 || retention != 0);
    let digested = match retention {
        0x08 => length == 0 && digest.iter().all(|b| *b == 0),
        0x04 => length > IDENTITY_V2_SOURCE_LIMIT && digest.iter().all(|b| *b == 0),
        _ => {
            length != 0
                && (any_length || length <= IDENTITY_V2_SOURCE_LIMIT)
                && digest.iter().any(|b| *b != 0)
        }
    };
    (shape && digested).then(|| {
        (
            scope.isolate_key,
            script,
            Identity {
                wasm: kind == 2,
                eval: flags & 0x01 != 0,
                retained: flags & 0x02 != 0,
                backlog: flags & 0x20 != 0,
                start_line: u32_at(payload, 12),
                start_column: u32_at(payload, 16),
                realm: u64_at(payload, 24),
                sha256: matches!(retention, 0x00 | 0x02 | 0x10 | 0x20)
                    .then(|| digest.try_into().unwrap()),
            },
        )
    })
}

/// One-based LF lines and UTF-16 columns of sorted UTF-16 offsets in text, as
/// Sources numbers them, with each offset's UTF-8 byte position.
pub(crate) fn positions(text: &str, offsets: &BTreeSet<u32>) -> HashMap<u32, (usize, u64, u64)> {
    let mut out = HashMap::new();
    let mut wanted = offsets.iter().copied().peekable();
    let (mut unit, mut line, mut column) = (0u64, 1u64, 1u64);
    for (byte, ch) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
    {
        while let Some(&next) = wanted.peek() {
            if u64::from(next) < unit {
                wanted.next();
            } else if u64::from(next) == unit {
                out.insert(next, (byte, line, column));
                wanted.next();
            } else {
                break;
            }
        }
        if byte == text.len() || wanted.peek().is_none() {
            break;
        }
        unit += ch.len_utf16() as u64;
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += ch.len_utf16() as u64;
        }
    }
    out
}

fn identifier_end(bytes: &[u8], mut end: usize) -> Option<(usize, usize)> {
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && ident(bytes[start - 1]) {
        start -= 1;
    }
    (start < end && !bytes[start].is_ascii_digit()).then_some((start, end))
}

/// The name the source gives the function starting at byte `start`: the
/// declaration or method name, or the binding an anonymous function or arrow
/// is assigned to. None for an anonymous function.
pub(crate) fn function_name(text: &str, start: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut cursor = start.min(bytes.len());
    if let Some((name_start, name_end)) = identifier_end(bytes, cursor) {
        let name = &text[name_start..name_end];
        let before = identifier_end(bytes, name_start).map(|(s, e)| &text[s..e]);
        let keyword = [
            "function", "async", "get", "set", "static", "if", "for", "while", "switch", "catch",
            "return", "with",
        ];
        if !keyword.contains(&name) {
            return Some(match before {
                Some("get" | "set") => format!("{} {name}", before.unwrap()),
                _ => name.to_owned(),
            });
        }
        if name != "function" && name != "async" {
            return None;
        }
        cursor = name_start;
        if name == "function"
            && let Some((s, e)) = identifier_end(bytes, cursor)
            && &text[s..e] == "async"
        {
            cursor = s;
        }
    }
    // `x = function`, `x: (a) =>`, `this.x = function`.
    while cursor > 0 && bytes[cursor - 1].is_ascii_whitespace() {
        cursor -= 1;
    }
    let operator = *bytes.get(cursor.checked_sub(1)?)?;
    if operator != b'=' && operator != b':' {
        return None;
    }
    if operator == b'=' && cursor >= 2 && matches!(bytes[cursor - 2], b'=' | b'!' | b'<' | b'>') {
        return None;
    }
    let mut end = cursor - 1;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end > 0 && matches!(bytes[end - 1], b'"' | b'\'') {
        let quote = bytes[end - 1];
        let open = text[..end - 1].rfind(quote as char)?;
        return Some(text[open + 1..end - 1].to_owned());
    }
    let (mut chain_start, chain_end) = identifier_end(bytes, end)?;
    while chain_start > 0 && bytes[chain_start - 1] == b'.' {
        match identifier_end(bytes, chain_start - 1) {
            Some((s, _)) => chain_start = s,
            None => break,
        }
    }
    Some(text[chain_start..chain_end].to_owned())
}

pub(crate) fn wasm_names(bytes: &[u8]) -> HashMap<u32, String> {
    let mut names = HashMap::new();
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        let Ok(wasmparser::Payload::CustomSection(section)) = payload else {
            continue;
        };
        if let wasmparser::KnownCustom::Name(reader) = section.as_known() {
            for name in reader.into_iter().flatten() {
                if let wasmparser::Name::Function(map) = name {
                    for naming in map.into_iter().flatten() {
                        names.insert(naming.index, naming.name.to_owned());
                    }
                }
            }
        }
    }
    names
}
