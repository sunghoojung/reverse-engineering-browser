//! Route templates, API styles and static resources, from a request's
//! path and transport.
use super::{Seen, traffic::header};
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn status_class(status: u64) -> String {
    match status {
        0 => "none".into(),
        100..=599 => format!("{}xx", status / 100),
        _ => "other".into(),
    }
}

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .unwrap()
});
static ULID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-7][0-9A-HJKMNP-TV-Z]{25}$").unwrap());
static PREFIXED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]{2,10})_[A-Za-z0-9]{8,}$").unwrap());
static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}(T[\d:.]+Z?)?$").unwrap());

/// One path segment as a template part: identifiers collapse to their shape
/// (`{int}`, `{uuid}`, `{objectid}`, `{ulid}`, `{hex}`, `{cus_id}`,
/// `{date}`, `{token}`), names stay.
fn template_segment(segment: &str) -> String {
    let all = |test: fn(u8) -> bool| !segment.is_empty() && segment.bytes().all(test);
    if all(|b| b.is_ascii_digit()) {
        return "{int}".into();
    }
    if UUID.is_match(segment) {
        return "{uuid}".into();
    }
    if segment.len() == 24 && all(|b| b.is_ascii_hexdigit()) {
        return "{objectid}".into();
    }
    if ULID.is_match(segment) {
        return "{ulid}".into();
    }
    if segment.len() >= 16 && all(|b| b.is_ascii_hexdigit()) {
        return "{hex}".into();
    }
    if let Some(found) = PREFIXED.captures(segment) {
        return format!("{{{}_id}}", &found[1]);
    }
    if DATE.is_match(segment) {
        return "{date}".into();
    }
    // encodeURIComponent sends `@` as `%40`.
    if segment.contains('@') || segment.to_ascii_lowercase().contains("%40") {
        return "{email}".into();
    }
    let digits = segment.bytes().filter(u8::is_ascii_digit).count();
    let letters = segment.bytes().filter(u8::is_ascii_alphabetic).count();
    if segment.len() > 64
        || (segment.len() >= 20 && digits >= 2 && letters >= 2 && !segment.contains('.'))
    {
        return "{token}".into();
    }
    segment.to_owned()
}

pub(super) fn template(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return "/".into();
    }
    path.split('/')
        .map(template_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// The first two path segments of a static resource, which name its bundle
/// directory (`/_next/static`, `/assets`) without each hashed file.
pub(super) fn static_prefix(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match parts.len() {
        0 | 1 => "/".into(),
        2 => format!("/{}", parts[0]),
        _ => format!("/{}/{}", parts[0], template_segment(parts[1])),
    }
}

/// How a request talks to its backend, from its transport alone.
pub(super) fn api_style(seen: &Seen) -> &'static str {
    let request_type = header(&seen.request, "content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    let path = seen.path.to_ascii_lowercase();
    if seen.request_type == "socket"
        || seen.status == 101
        || header(&seen.request, "upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        "websocket"
    } else if seen.mime.starts_with("text/event-stream") {
        "server_sent_events"
    } else if request_type.starts_with("application/grpc-web")
        || seen.mime.starts_with("application/grpc-web")
    {
        "grpc_web"
    } else if request_type.starts_with("application/connect+")
        || header(&seen.request, "connect-protocol-version").is_some()
    {
        "connect"
    } else if path.contains("graphql")
        || request_type.starts_with("application/graphql")
        || seen.mime.starts_with("application/graphql")
    {
        "graphql"
    } else if path.contains("/trpc/") {
        "trpc"
    } else if seen.mime.contains("text/x-component") || header(&seen.request, "rsc").is_some() {
        "react_server_components"
    } else if seen.mime.contains("json") {
        "json"
    } else if seen.mime.starts_with("text/html") {
        "document"
    } else if request_type.starts_with("application/x-www-form-urlencoded")
        || request_type.starts_with("multipart/form-data")
    {
        "form"
    } else {
        "other"
    }
}

pub(super) fn is_static(request_type: &str, mime: &str) -> bool {
    matches!(request_type, "css" | "js" | "img" | "font" | "media")
        || mime.starts_with("image/")
        || mime.starts_with("font/")
        || mime == "text/css"
        || mime.contains("javascript")
        || mime == "application/wasm"
}

/// A route template a server names: a path of plain segments and `[param]`.
pub(super) static ROUTE_TEMPLATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/[A-Za-z0-9_.~@:+()\[\]/-]{0,199}$").unwrap());
