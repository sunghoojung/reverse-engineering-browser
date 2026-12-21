//! What a name or comment may hold. Names follow the evidence-names rules;
//! comments add line breaks and tabs. Both reach the model provider of every
//! connected agent, so text that is plainly a captured credential or value is
//! refused before it is saved.
use super::MAX_COMMENT_BYTES;
use crate::{
    error::{Error, Result},
    wasm_names::forbidden,
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};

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
/// bearer or basic credential, a credential header with a value, or an
/// unbroken run of encoded data. This is best effort. It reads shapes, so a
/// short or word-like secret, a bare key and a value retold in words pass; the
/// contract and the skill tell agents to cite identifiers instead.
pub(super) fn refuse_captured(text: &str) -> Result<()> {
    if !looks_captured(text) {
        return Ok(());
    }
    // The message never repeats the text it refused.
    Err(Error::bad(
        "This text looks like a captured credential or value. Names and comments are sent to the model provider of every connected agent, so cite the artifact ID and byte range, or the request ID, instead. Nothing was saved",
    ))
}
/// Characters of a JSON web token's three parts and the dots between them.
fn web_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_-.".contains(&b)
}
fn credential_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"+/_-=.~%".contains(&b)
}
/// The leading part of `text` made only of `admitted` bytes, all ASCII.
fn leading(text: &str, admitted: fn(u8) -> bool) -> &str {
    &text[..text.bytes().take_while(|b| admitted(*b)).count()]
}
/// Whether a run reads as a random value and not as words: an identifier such
/// as `reference_counting_table` has separators, one case and no digit, and an
/// English word is shorter than twenty letters.
fn opaque(run: &str, shortest: usize) -> bool {
    let run = run.trim_end_matches('.');
    let any = |class: fn(&u8) -> bool| run.as_bytes().iter().any(class);
    let mixed = any(u8::is_ascii_uppercase) && any(u8::is_ascii_lowercase);
    run.len() >= shortest
        && (any(u8::is_ascii_digit)
            || run.len() >= 20 && (mixed || run.bytes().all(|b| b.is_ascii_alphabetic())))
}
/// The text after each `word` that starts a word itself, whatever its case.
fn after_word<'a>(text: &'a str, lower: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> {
    lower.match_indices(word).filter_map(move |(at, _)| {
        let start = !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
        start.then(|| &text[at + word.len()..])
    })
}
/// What a header or a member called `name` is given on the same line, as
/// `Name: value`, `"name": "value"` or `name = value`.
fn values<'a>(text: &'a str, lower: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    let quoting = |c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '\\';
    after_word(text, lower, name).filter_map(move |rest| {
        let rest = rest.lines().next()?.trim_start_matches(quoting);
        Some(rest.strip_prefix([':', '='])?.trim_start_matches(quoting))
    })
}
/// `eyJ` is how the base64 of a JSON object starts, so this also finds one part
/// of a token. It may follow anything but a letter or a digit, except the
/// digits of a percent escape.
fn web_token(text: &str) -> bool {
    text.match_indices("eyJ").any(|(at, _)| {
        let before = &text.as_bytes()[..at];
        let escaped = before.len() >= 3
            && before[before.len() - 3] == b'%'
            && before[before.len() - 2..].iter().all(u8::is_ascii_hexdigit);
        let starts = escaped || !before.last().is_some_and(u8::is_ascii_alphanumeric);
        starts && leading(&text[at..], web_token_byte).len() >= 20
    })
}
/// `basic` and the base64 of printable text with a colon, which is what the
/// scheme sends and what a word after "basic" does not decode to.
fn basic(rest: &str) -> bool {
    let value = rest.trim_start();
    let value = leading(value, |b| {
        b.is_ascii_alphanumeric() || b"+/=_-".contains(&b)
    });
    let value = value
        .trim_end_matches('=')
        .replace('-', "+")
        .replace('_', "/");
    rest.starts_with(char::is_whitespace)
        && STANDARD_NO_PAD.decode(value).is_ok_and(|decoded| {
            decoded.contains(&b':')
                && std::str::from_utf8(&decoded).is_ok_and(|text| !text.contains(char::is_control))
        })
}
fn bearer(rest: &str) -> bool {
    let value = rest.trim_start_matches(|c: char| c.is_whitespace() || ":=\"'".contains(c));
    let value = value.strip_prefix("%20").unwrap_or(value);
    value.len() < rest.len() && opaque(leading(value, credential_byte), 20)
}
/// Any cookie of the list with a value of eight characters. The attributes of
/// a `Set-Cookie` are not cookies.
fn cookie(value: &str) -> bool {
    value.split(';').any(|pair| {
        pair.split_once('=').is_some_and(|(name, value)| {
            let name = name.trim();
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !b"(){}[]<>,\"".contains(&b))
                && !["path", "domain", "expires", "max-age", "samesite"]
                    .contains(&name.to_ascii_lowercase().as_str())
                && leading(value.trim_start_matches([' ', '"']), credential_byte).len() >= 8
        })
    })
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
    // Lowering ASCII keeps every byte where it was.
    let lower = text.to_ascii_lowercase();
    let authorization = |value: &str| {
        value
            .split(|c: char| !c.is_ascii() || !credential_byte(c as u8))
            .any(|part| opaque(part, 16))
    };
    web_token(text)
        || after_word(text, &lower, "bearer").any(bearer)
        || after_word(text, &lower, "basic").any(basic)
        || values(text, &lower, "cookie").any(cookie)
        || values(text, &lower, "authorization").any(authorization)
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
        let hex = "0123456789abcdef0123456789abcdef";
        let letters = "qwertyuiopasdfghjklzxcvbnmqwerty";
        let token = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln";
        for captured in [
            // JSON web tokens, whatever stands before them.
            format!("token is {token}"),
            format!("token={token}"),
            format!("/login?jwt={token}"),
            "?jwt=eyJhbGciOiJIUzI1NiJ9".into(),
            format!("GET /session/{token}/refresh"),
            format!("a%3D{token}"),
            format!("{{\"t\":\"{token}\"}}"),
            // Bearer credentials.
            "sends Bearer 0123456789abcdef0123456789".into(),
            format!("Bearer {letters}"),
            format!("bearer\t{}", letters.to_uppercase()),
            format!("Authorization=Bearer%20{letters}"),
            "Bearer aB_cdEfgh-ijklMnop_qrst".into(),
            // Basic credentials, short ones too.
            "Authorization: Basic dXNlcjpwYXNzd29yZA==".into(),
            "Authorization: Basic dXNlcjpwYXNz".into(),
            "it sends basic dXNlcjpwYXNz here".into(),
            "{\"authorization\": \"Basic dXNlcjpwYXNz\"}".into(),
            "{\\\"authorization\\\":\\\"Basic dXNlcjpwYXNz\\\"}".into(),
            // Other schemes in the header.
            format!("proxy-authorization: Token {hex}"),
            format!("> authorization: {hex}"),
            // Any cookie of the line, wherever the line starts.
            "seen:\nCookie: sid=0123456789abcdef; theme=dark".into(),
            format!("Cookie: theme=dark; sid={hex}"),
            format!("seen Cookie: sid={hex}"),
            format!("> cookie: sid={hex}"),
            format!("{{\"cookie\": \"theme=dark; sid={hex}\"}}"),
            format!("document.cookie = \"sid={hex}\""),
            "set-cookie: sid=0123456789abcdef".into(),
            format!("Set-Cookie: a=1; Path=/; sid=\"{hex}\""),
            // An unbroken run past a SHA-512 digest.
            "4f".repeat(65),
        ] {
            let error = refuse_captured(&captured).expect_err(&captured);
            assert_eq!(error.status, 400, "{captured}");
            assert!(!error.message.contains(hex) && !error.message.contains("eyJ"));
        }
        for finding in [
            "Cookie: writer, sets the session cookie name = value pair",
            "Reads the cookie, then hashes its value; a missing cookie gives 0",
            "builds the cookie = name + '=' + value pair of the answer",
            "Set-Cookie: a=1; Path=/account/settings; SameSite=Strict",
            "the cookie: see request 42, cookie sid of artifact 14",
            "bearer reference_counting_helper_table",
            "Adds the bearer token to the request, 20 bytes at 0x4000",
            "the bearer of this pointer is responsible for freeing it",
            "Bearer: characteristically long words stay readable",
            "Basic block 17 jumps back to the dispatch loop",
            "basic arithmetic: adds, then rotates by 13",
            "basic initialization of the S-box",
            "authorization: checks the header is present",
            "authorization: calls sign_request_payload_with_key",
            "keyJarIsSharedBetweenModules, see monkeyJumpTableBuilder",
            "looks for the eyJ prefix of a token",
            "SHA-512 of the payload, artifact 14 bytes 0x40..0x80",
            &"4f".repeat(64),
            "decrypts r0..r7; see func 1337 and request 42",
        ] {
            assert!(refuse_captured(finding).is_ok(), "{finding}");
        }
    }
}
