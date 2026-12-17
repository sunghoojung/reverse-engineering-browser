// Copyright 2026 The Reverse Engineering Browser Authors
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this file,
// You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stored JavaScript source keeps each unpaired UTF-16 surrogate as its own
//! three-byte sequence (`ED A0 80` for U+D800 through `ED BF BF` for U+DFFF),
//! as V8 writes UTF-8 without asking it to replace them, so the bytes and
//! their digest are exactly what V8 compiled (protocol/native-compiled-scripts-v3.md).
//! That is not valid UTF-8. A reader that shows the text swaps each sequence
//! for U+FFFD, which is three bytes and one UTF-16 unit, as a surrogate was in
//! UTF-16: every byte offset and every UTF-16 offset of the display equals the
//! stored text's. The swap is for display and analysis only; reads still
//! verify, and exports still carry, the stored bytes.

use std::borrow::Cow;

/// U+FFFD in UTF-8.
const REPLACEMENT: [u8; 3] = [0xEF, 0xBF, 0xBD];

/// What a reader says about text it shows with a swap.
pub(crate) const NOTE: &str = "Each lone surrogate in the stored text is shown as U+FFFD. The retained bytes keep the surrogate itself, and every byte and UTF-16 offset is the same.";

/// Whether `bytes` starts with a lone surrogate's three-byte form. Valid UTF-8
/// never has `ED` before a byte over `9F`, and `ED` is never a continuation
/// byte, so a sequence found at any `ED` stands alone.
pub(crate) fn starts_with_surrogate(bytes: &[u8]) -> bool {
    matches!(bytes, [0xED, 0xA0..=0xBF, 0x80..=0xBF, ..])
}

/// Whether `bytes` ends in the start of a lone surrogate's form that more
/// bytes could finish: `ED`, or `ED` and one byte from `A0` to `BF`.
pub(crate) fn ends_in_partial_surrogate(bytes: &[u8]) -> bool {
    match bytes {
        [.., 0xED] => true,
        [.., 0xED, 0xA0..=0xBF] => true,
        _ => false,
    }
}

/// How many lone surrogates `bytes` holds.
pub(crate) fn count(bytes: &[u8]) -> u64 {
    let mut found = 0;
    let mut at = 0;
    while let Some(offset) = bytes[at..].iter().position(|byte| *byte == 0xED) {
        at += offset;
        if starts_with_surrogate(&bytes[at..]) {
            found += 1;
            at += 3;
        } else {
            at += 1;
        }
    }
    found
}

/// `bytes` with each lone surrogate swapped for U+FFFD, and how many were.
/// The same length as `bytes`, and borrowed when there is nothing to swap.
pub(crate) fn display(bytes: &[u8]) -> (Cow<'_, [u8]>, u64) {
    let Some(first) = bytes.iter().position(|byte| *byte == 0xED) else {
        return (Cow::Borrowed(bytes), 0);
    };
    let mut out: Option<Vec<u8>> = None;
    let mut found = 0;
    let mut at = first;
    while let Some(offset) = bytes[at..].iter().position(|byte| *byte == 0xED) {
        at += offset;
        if starts_with_surrogate(&bytes[at..]) {
            out.get_or_insert_with(|| bytes.to_vec())[at..at + 3].copy_from_slice(&REPLACEMENT);
            found += 1;
            at += 3;
        } else {
            at += 1;
        }
    }
    match out {
        Some(out) => (Cow::Owned(out), found),
        None => (Cow::Borrowed(bytes), 0),
    }
}

/// The text of `bytes` as a reader shows it: each lone surrogate swapped for
/// U+FFFD, and how many were. `None` when anything else is not UTF-8, so a
/// reader still refuses the damage it refused before.
pub(crate) fn text(bytes: &[u8]) -> Option<(Cow<'_, str>, u64)> {
    let (shown, lone) = display(bytes);
    let text = match shown {
        Cow::Borrowed(shown) => Cow::Borrowed(std::str::from_utf8(shown).ok()?),
        Cow::Owned(shown) => Cow::Owned(String::from_utf8(shown).ok()?),
    };
    Some((text, lone))
}

/// Adds the count and the note to a result's artifact identity when there is a
/// lone surrogate, so a reader of the result sees what was shown as U+FFFD.
pub(crate) fn annotate(identity: &mut serde_json::Value, lone: u64) {
    if lone > 0 {
        identity["lone_surrogates"] = lone.into();
        identity["lone_surrogates_note"] = NOTE.into();
    }
}

/// What starts a run of stored text.
enum Run<'a> {
    /// The longest valid UTF-8 prefix.
    Text(&'a str),
    /// One lone surrogate's UTF-16 unit, from its three bytes.
    Lone(u16),
}

/// The run at the start of `rest`, or `None` for damage that is neither.
fn next_run(rest: &[u8]) -> Option<Run<'_>> {
    if starts_with_surrogate(rest) {
        // 1110 1101, 10aa aaaa, 10bb bbbb is the unit 1101 aaaa aabb bbbb.
        let unit = 0xD000 | (u16::from(rest[1] & 0x3F) << 6) | u16::from(rest[2] & 0x3F);
        return Some(Run::Lone(unit));
    }
    match std::str::from_utf8(rest) {
        Ok(text) => Some(Run::Text(text)),
        Err(error) if error.valid_up_to() > 0 => std::str::from_utf8(&rest[..error.valid_up_to()])
            .ok()
            .map(Run::Text),
        Err(_) => None,
    }
}

/// The UTF-16 units of `bytes` read as the text V8 compiled: a lone surrogate
/// is its own unit, never joined to what follows. `None` when anything else
/// is invalid. Streams, so a large script is never held twice.
pub(crate) fn utf16_units(bytes: &[u8]) -> Option<impl Iterator<Item = u16> + '_> {
    let mut at = 0;
    while at < bytes.len() {
        at += match next_run(&bytes[at..])? {
            Run::Text(text) => text.len(),
            Run::Lone(_) => 3,
        };
    }
    Some(Units {
        rest: bytes,
        text: "".encode_utf16(),
    })
}

struct Units<'a> {
    rest: &'a [u8],
    text: std::str::EncodeUtf16<'a>,
}

impl Iterator for Units<'_> {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        loop {
            if let Some(unit) = self.text.next() {
                return Some(unit);
            }
            if self.rest.is_empty() {
                return None;
            }
            // The bytes were checked whole by `utf16_units`.
            match next_run(self.rest)? {
                Run::Text(text) => {
                    self.rest = &self.rest[text.len()..];
                    self.text = text.encode_utf16();
                }
                Run::Lone(unit) => {
                    self.rest = &self.rest[3..];
                    return Some(unit);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
