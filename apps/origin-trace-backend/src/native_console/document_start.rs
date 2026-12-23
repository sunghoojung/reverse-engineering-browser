//! Document-start pieces the action and the reads share: the browser's rule
//! grammar for origins and path prefixes, the limits and out-of-scope
//! contexts every read states, and the messages that name a missing gate.
use super::wire::RECORD_LIMIT;
use serde_json::{Value, json};

// A reply that drains a queue stops adding records past this many bytes and
// says that more remain (kNativeConsolePageBytes). It is a page, not a limit.
const PAGE_BYTES: usize = 8 * 1024 * 1024;
// What the browser keeps of document-start output for a reader that stops
// reading (kNativeConsoleDocumentStartRetainedBytes).
const DOCUMENT_START_RETAINED_BYTES: usize = 64 * 1024 * 1024;

pub(super) const DOCUMENT_START_UNCONFIRMED: &str = "The capture browser did not confirm that it cleared the armed document-start scripts. \
     The Console binding was ended, so the browser drops them once it notices; until then new matching \
     documents can still run them. Restart the capture before relying on documents running nothing.";

pub(super) const DOCUMENT_START_LIVE_RETIRE: &str = "This Console connection failed while document-start scripts may be armed. \
     They stay in the capture browser until the connection ends; Stop ends it.";

pub(super) const DOCUMENT_START_UNAVAILABLE: &str = "Document-start Console scripts are not available in this session, which started without \
     the permission. Start a disposable Console session with document_start enabled, or a new live session with \
     Allow document-start Console scripts in Advanced options of New Live Session… (an agent session: \
     start_live_session, unless document_start is false). Nothing is relaunched automatically.";

pub(super) const DOCUMENT_START_BROWSER_UNSUPPORTED: &str = "This capture was started with the document-start permission, but its browser \
     does not offer document-start scripts: Brave Browser Development has them from v0.5.1 on. Use the browser of \
     the same release as this Origin Trace. The rest of the Console works. Nothing is relaunched automatically.";

// Stated rather than silently skipped. These contexts are never reached by an
// armed snippet, whatever a rule declares, so a researcher or agent can tell
// "my rule did not match" from "this context is out of scope entirely".
pub(super) fn document_start_unsupported() -> Value {
    json!([
        {"context":"dedicated_worker","reason":"The injector observes documents only; no worker scope is reached."},
        {"context":"shared_worker","reason":"The injector observes documents only; no worker scope is reached."},
        {"context":"service_worker","reason":"The injector observes documents only; no worker scope is reached."},
        {"context":"worklet","reason":"The injector observes documents only; no worklet scope is reached."},
        {"context":"isolated_world","reason":"Injection is page main world only; no isolated or extension world is used."},
        {"context":"non_http_document","reason":"A rule names an exact http or https origin, so about:blank, the initial empty document, data URLs and internal browser pages never match."},
        {"context":"other_profile","reason":"Only documents in the Console's own bound profile are eligible."},
        {"context":"already_open_document","reason":"Injection happens at document creation. A document open when the set was armed is never retroactively injected; reload it."},
    ])
}

// The record format's own bound, the page size reads use, and what the
// browser keeps for a reader that stops reading. Nothing counts scripts,
// snippet, rule or report bytes, records per document or execution time: a
// snippet runs until it returns, and removing it, clearing or replacing the
// set, or ending the session stops it.
pub(super) fn document_start_limits() -> Value {
    json!({
        "record_bytes": RECORD_LIMIT,
        "page_bytes": PAGE_BYTES,
        "retained_bytes": DOCUMENT_START_RETAINED_BYTES,
    })
}

pub(super) fn document_start_unavailable(session: &str, message: &str) -> Value {
    json!({"contract_version":4,"state":"ready","session_id":session,
        "document_start":{"status":"unavailable","permitted":false,"scripts":[],
            "message":message}})
}

// The browser's rule, IsValidNativeConsoleDocumentStartOrigin in
// common/native_console_document_start.h, ported line for line. Both test
// suites run tools/fixtures/console-document-start/rule-origins.txt, so an
// origin the backend admits is one the browser admits and one a document's
// url::Origin serialization can equal.
pub(super) fn document_start_origin(origin: &str) -> bool {
    let (host, default_port) = if let Some(host) = origin.strip_prefix("http://") {
        (host, 80)
    } else if let Some(host) = origin.strip_prefix("https://") {
        (host, 443)
    } else {
        return false;
    };
    if host.is_empty() {
        return false;
    }
    let port = if let Some(literal) = host.strip_prefix('[') {
        let Some(close) = literal.find(']') else {
            return false;
        };
        if !canonical_ipv6(&literal[..close]) {
            return false;
        }
        match &literal[close + 1..] {
            "" => None,
            rest => match rest.strip_prefix(':') {
                Some(port) => Some(port),
                None => return false,
            },
        }
    } else {
        let (name, port) = match host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        };
        if name.is_empty()
            || name.starts_with(['.', '-'])
            || name.ends_with(['.', '-'])
            || name.contains("..")
            || !name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'-'
            })
            || !canonical_host_name(name)
        {
            return false;
        }
        port
    };
    let Some(port) = port else {
        return true;
    };
    if port.is_empty()
        || port.len() > 5
        || port.starts_with('0')
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    // Serialize omits the scheme's default port, so spelling it never matches.
    port.parse::<u32>()
        .is_ok_and(|value| value <= 65535 && value != default_port)
}

// url::CanonicalizeIPv6Address output: lowercase hex groups without leading
// zeros, "::" for the first longest run of two or more zero groups, and no
// embedded IPv4. Any other spelling of the same address is refused.
fn canonical_ipv6(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut pieces = [0u16; 8];
    let mut count = 0;
    let mut compress = None;
    let mut index = 0;
    if text.starts_with("::") {
        compress = Some(0);
        index = 2;
    }
    while index < bytes.len() {
        if count == pieces.len() {
            return false;
        }
        let (mut value, mut digits) = (0u32, 0);
        while index < bytes.len() && digits < 5 {
            let digit = match bytes[index] {
                byte @ b'0'..=b'9' => byte - b'0',
                byte @ b'a'..=b'f' => byte - b'a' + 10,
                _ => break,
            };
            value = value * 16 + u32::from(digit);
            index += 1;
            digits += 1;
        }
        if digits == 0 || digits > 4 {
            return false;
        }
        pieces[count] = value as u16;
        count += 1;
        if index == bytes.len() {
            break;
        }
        if bytes[index] != b':' {
            return false;
        }
        index += 1;
        if index == bytes.len() {
            return false;
        }
        if bytes[index] == b':' {
            if compress.is_some() {
                return false;
            }
            compress = Some(count);
            index += 1;
        }
    }
    match compress {
        None if count != pieces.len() => return false,
        Some(_) if count >= pieces.len() => return false,
        Some(at) => {
            let gap = 8 - (count - at);
            pieces.copy_within(at..count, gap);
            pieces[at..gap].fill(0);
        }
        None => {}
    }
    let (mut best, mut best_length) = (pieces.len(), 1);
    let mut start = 0;
    while start < pieces.len() {
        if pieces[start] != 0 {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < pieces.len() && pieces[end] == 0 {
            end += 1;
        }
        if end - start > best_length {
            (best, best_length) = (start, end - start);
        }
        start = end;
    }
    let mut canonical = String::with_capacity(39);
    let mut piece = 0;
    while piece < pieces.len() {
        if piece == best {
            canonical.push_str(if piece == 0 { "::" } else { ":" });
            piece += best_length;
            continue;
        }
        canonical.push_str(&format!("{:x}", pieces[piece]));
        piece += 1;
        if piece < pieces.len() {
            canonical.push(':');
        }
    }
    canonical == text
}

// A host whose last label is a number serializes as four decimal octets.
fn canonical_host_name(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let numeric = !last.is_empty()
        && match last.strip_prefix("0x") {
            Some(hex) => hex
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            None => last.bytes().all(|byte| byte.is_ascii_digit()),
        };
    if !numeric {
        return true;
    }
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets.iter().all(|octet| {
            !octet.is_empty()
                && octet.len() <= 3
                && !(octet.len() > 1 && octet.starts_with('0'))
                && octet.bytes().all(|byte| byte.is_ascii_digit())
                && octet.parse::<u16>().is_ok_and(|value| value <= 255)
        })
}

// IsValidNativeConsoleDocumentStartPath for a declared prefix. An explicit
// empty prefix is refused before this, so a rule never shows a prefix it lacks.
pub(super) fn document_start_path(path: &str) -> bool {
    path.starts_with('/')
        && path
            .bytes()
            .all(|byte| (0x21..0x7f).contains(&byte) && byte != b'?' && byte != b'#')
}
