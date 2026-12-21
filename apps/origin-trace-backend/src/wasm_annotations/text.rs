//! What a name or comment may hold. Names follow the evidence-names rules;
//! comments add line breaks and tabs. Both reach the model provider of every
//! connected agent, so text that is plainly a captured credential or value is
//! refused before it is saved.
use super::MAX_COMMENT_BYTES;
use crate::{
    error::{Error, Result},
    wasm_names::forbidden,
};

fn forbidden_in_comment(c: char) -> bool {
    forbidden(c) && c != '\n' && c != '\t'
}
pub(super) fn valid_comment(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.len() <= MAX_COMMENT_BYTES
        && !text.chars().any(forbidden_in_comment)
}
/// Trims, reads CRLF as LF, and refuses what `valid_comment` refuses. An
/// empty result clears.
pub(super) fn normalize_comment(input: &str) -> Result<String> {
    let text = input.replace("\r\n", "\n").trim().to_owned();
    if text.len() > MAX_COMMENT_BYTES {
        return Err(Error::bad(format!(
            "A comment holds at most {MAX_COMMENT_BYTES} bytes of UTF-8; keep longer notes in an Analyst scratchpad"
        )));
    }
    if text.chars().any(forbidden_in_comment) {
        return Err(Error::bad(
            "Comments are plain text with line breaks and tabs, without other control, invisible or direction-override characters",
        ));
    }
    Ok(text)
}

/// Bytes of `text` as a JSON string, quotes included.
pub(crate) fn json_bytes(text: &str) -> usize {
    2 + text
        .bytes()
        .map(|b| 1 + usize::from(matches!(b, b'"' | b'\\' | b'\n' | b'\t')))
        .sum::<usize>()
}

/// Longer than a SHA-512 digest in hex, which a comment may well cite.
const MAX_UNBROKEN: usize = 128;

/// Refuses text that is recognizably a captured value: a JSON web token, a
/// bearer credential, a credential header line, or an unbroken run of encoded
/// data. It catches pasted values, not a value retold in words; the contract
/// and the skill tell agents to cite identifiers instead.
pub(super) fn refuse_captured(text: &str) -> Result<()> {
    if !looks_captured(text) {
        return Ok(());
    }
    // The message never repeats the text it refused.
    Err(Error::bad(
        "This text looks like a captured credential or value. Names and comments are sent to the model provider of every connected agent, so cite the artifact ID and byte range, or the request ID, instead. Nothing was saved",
    ))
}
fn token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"+/_-=.~".contains(&b)
}
fn token_run(text: &str) -> usize {
    text.bytes().take_while(|b| token_byte(*b)).count()
}
fn looks_captured(text: &str) -> bool {
    let encoded = |b: u8| b.is_ascii_alphanumeric() || b"+/_-=".contains(&b);
    let mut run = 0;
    for b in text.bytes() {
        run = if encoded(b) { run + 1 } else { 0 };
        if run > MAX_UNBROKEN {
            return true;
        }
    }
    for token in text.split(|c: char| !c.is_ascii() || !token_byte(c as u8)) {
        if token.starts_with("eyJ") && token.len() >= 20 && token.contains('.') {
            return true;
        }
    }
    let lower = text.to_ascii_lowercase();
    for (at, word) in lower.match_indices("bearer ") {
        let value = lower[at + word.len()..].trim_start();
        let length = token_run(value);
        if length >= 20 && value[..length].bytes().any(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    lower.lines().any(|line| {
        let line = line.trim_start();
        let after = |name: &str| line.strip_prefix(name).map(str::trim_start);
        if let Some(value) = after("cookie:").or_else(|| after("set-cookie:")) {
            return value
                .split_once('=')
                .is_some_and(|(name, value)| !name.contains(' ') && token_run(value) >= 8);
        }
        after("authorization:")
            .or_else(|| after("proxy-authorization:"))
            .is_some_and(|value| value.split_whitespace().any(|part| token_run(part) >= 16))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_keep_lines_and_refuse_what_names_refuse() {
        assert_eq!(
            normalize_comment("  reads r0\r\n\tthen r1 ").unwrap(),
            "reads r0\n\tthen r1"
        );
        for bad in [
            "a\u{0000}b",
            "a\rb",
            "a\u{202e}b",
            "a\u{200b}b",
            "a\u{0085}b",
        ] {
            assert!(normalize_comment(bad).is_err(), "{bad:?}");
            assert!(!valid_comment(bad), "{bad:?}");
        }
        let longest = "é".repeat(MAX_COMMENT_BYTES / 2);
        assert_eq!(normalize_comment(&longest).unwrap(), longest);
        assert!(normalize_comment(&format!("{longest}x")).is_err());
        assert_eq!(
            json_bytes("a\"\n"),
            serde_json::to_string("a\"\n").unwrap().len()
        );
    }

    #[test]
    fn pasted_credentials_are_refused_and_findings_are_not() {
        for captured in [
            "token is eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln",
            "sends Bearer 0123456789abcdef0123456789",
            "seen:\nCookie: sid=0123456789abcdef; theme=dark",
            "set-cookie: sid=0123456789abcdef",
            "Authorization: Basic dXNlcjpwYXNzd29yZA==",
            &"4f".repeat(65),
        ] {
            let error = refuse_captured(captured).unwrap_err();
            assert_eq!(error.status, 400, "{captured}");
            assert!(!error.message.contains("0123456789abcdef"));
        }
        for finding in [
            "Cookie: writer, sets the session cookie name = value pair",
            "bearer reference_counting_helper_table",
            "authorization: checks the header is present",
            "SHA-512 of the payload, artifact 14 bytes 0x40..0x80",
            &"4f".repeat(64),
            "decrypts r0..r7; see func 1337 and request 42",
        ] {
            assert!(refuse_captured(finding).is_ok(), "{finding}");
        }
    }
}
