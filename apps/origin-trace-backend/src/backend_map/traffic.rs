//! What a rule may read from one HAR entry (header lists with credential
//! values dropped, cookie names) and how one signal matches it.
use super::{On, Seen, Signal};
use crate::request_headers::credential_name;
use serde_json::Value;
use std::collections::BTreeSet;

/// Lowercase name, value, and the name as captured. Credential-named values
/// are dropped here, so no rule can match or capture them.
pub(super) fn readable<'a>(
    headers: &'a Value,
    withheld: &mut u64,
) -> Vec<(String, String, &'a str)> {
    let mut out = Vec::new();
    for header in headers.as_array().into_iter().flatten() {
        let Some(name) = header["name"].as_str() else {
            continue;
        };
        let value = if header["_reb_withheld"] == true || credential_name(name) {
            *withheld += 1;
            String::new()
        } else {
            header["value"].as_str().unwrap_or("").to_owned()
        };
        out.push((name.to_ascii_lowercase(), value, name));
    }
    out
}

/// Cookie names from `Cookie` and `Set-Cookie`. Only the name before `=` is
/// kept; the value is never stored.
pub(super) fn cookie_names(headers: &Value, out: &mut BTreeSet<String>) {
    for header in headers.as_array().into_iter().flatten() {
        let name = header["name"].as_str().unwrap_or("").to_ascii_lowercase();
        let value = header["value"].as_str().unwrap_or("");
        let pairs: Vec<&str> = match name.as_str() {
            "cookie" => value.split(';').collect(),
            "set-cookie" => value
                .lines()
                .filter_map(|line| line.split(';').next())
                .collect(),
            _ => continue,
        };
        for pair in pairs {
            if let Some((key, _)) = pair.split_once('=') {
                let key = key.trim();
                if !key.is_empty() && key.len() <= 128 {
                    out.insert(key.to_owned());
                }
            }
        }
    }
}

pub(super) fn header<'a>(headers: &'a [(String, String, &str)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(lower, _, _)| lower == name)
        .map(|(_, value, _)| value.as_str())
}

/// Each match of `signal` in one entry: the header name it matched as
/// captured, if any, and its capture.
pub(super) fn matches(signal: &Signal, seen: &Seen) -> Vec<(Option<String>, Option<String>)> {
    let capture = |text: &str| -> Option<Option<String>> {
        match &signal.pattern {
            None => Some(None),
            Some(pattern) => {
                let found = pattern.captures(text)?;
                Some(
                    signal
                        .capture
                        .as_ref()
                        .and_then(|(_, group)| found.get(*group))
                        .map(|m| m.as_str().to_owned()),
                )
            }
        }
    };
    let mut out = Vec::new();
    let mut headers = |list: &[(String, String, &str)], prefix: bool| {
        let name = signal.name.as_deref().unwrap_or("");
        for (lower, value, original) in list {
            let named = if prefix {
                lower.starts_with(name)
            } else {
                lower == name
            };
            if named && let Some(token) = capture(value) {
                out.push((Some((*original).to_owned()), token));
                if !prefix {
                    break;
                }
            }
        }
    };
    match signal.on {
        On::ResponseHeader => headers(&seen.response, false),
        On::ResponseHeaderPrefix => headers(&seen.response, true),
        On::RequestHeader => headers(&seen.request, false),
        On::RequestHeaderPrefix => headers(&seen.request, true),
        On::Cookie => {
            if seen.cookies.iter().any(|name| capture(name).is_some()) {
                out.push((None, None));
            }
        }
        On::Host => out.extend(capture(&seen.host).map(|token| (None, token))),
        On::Path => {
            if !seen.path.is_empty() {
                out.extend(capture(&seen.path).map(|token| (None, token)));
            }
        }
        On::QueryKey => {
            if seen
                .query_keys
                .iter()
                .any(|key| Some(key.as_str()) == signal.name.as_deref())
            {
                out.push((None, None));
            }
        }
        On::Body | On::RequestBody => {
            let text = if signal.on == On::Body {
                seen.body
            } else {
                seen.request_body
            };
            let mime_ok = signal
                .mime
                .as_ref()
                .is_none_or(|mime| mime.is_match(&seen.mime));
            if let Some(text) = text
                && mime_ok
            {
                out.extend(capture(text).map(|token| (None, token)));
            }
        }
        On::RemoteAddress => {
            if signal
                .ranges
                .is_some_and(|provider| seen.providers.contains(&provider))
            {
                out.push((None, None));
            }
        }
        On::Protocol => {
            if !seen.protocol.is_empty() {
                out.extend(capture(&seen.protocol).map(|token| (None, token)));
            }
        }
    }
    out
}
