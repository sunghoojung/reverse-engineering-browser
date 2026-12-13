//! Hosts and header names the traffic declares without contacting or
//! sending them: policies, Link and reporting headers, CORS lists, and URLs
//! in bodies, and the signals that match them.
use super::{Declared, Map, On, Place, RULES, Seen};
use regex::Regex;
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::LazyLock;

impl Map {
    /// Records the hosts and header names one entry declares.
    pub(super) fn declare(&mut self, seen: &Seen, place: &dyn Fn(Option<&str>) -> Place) {
        let mut found: Vec<(String, bool, String, Option<&str>)> = Vec::new();
        for (lower, value, original) in &seen.response {
            match lower.as_str() {
                "content-security-policy" | "content-security-policy-report-only" => {
                    let suffix = if lower.ends_with("-only") {
                        "-report-only"
                    } else {
                        ""
                    };
                    for (directive, host, wildcard) in csp_hosts(value) {
                        found.push((
                            host,
                            wildcard,
                            format!("csp{suffix}:{directive}"),
                            Some(*original),
                        ));
                    }
                }
                "report-to" | "reporting-endpoints" | "nel" => {
                    for host in url_hosts(value) {
                        found.push((host, false, lower.clone(), Some(*original)));
                    }
                }
                "link" => {
                    for (rel, host) in link_hosts(value) {
                        found.push((host, false, format!("link:{rel}"), Some(*original)));
                    }
                }
                "access-control-expose-headers" | "access-control-allow-headers" => {
                    let host = self.hosts.entry(seen.host.clone()).or_default();
                    let exposed = lower == "access-control-expose-headers";
                    for name in header_names(value) {
                        let declared = if exposed {
                            host.cors_exposed.insert(name.clone());
                            &mut self.declared_response_headers
                        } else {
                            host.cors_allowed.insert(name.clone());
                            &mut self.declared_request_headers
                        };
                        declared
                            .entry(name)
                            .or_insert_with(|| (seen.host.clone(), place(Some(original))));
                    }
                }
                _ => {}
            }
        }
        if let Some((_, value, original)) = seen
            .request
            .iter()
            .find(|(lower, _, _)| lower == "access-control-request-headers")
        {
            let host = self.hosts.entry(seen.host.clone()).or_default();
            for name in header_names(value) {
                host.cors_requested.insert(name.clone());
                self.declared_request_headers
                    .entry(name)
                    .or_insert_with(|| (seen.host.clone(), place(Some(original))));
            }
        }
        if let Some(body) = seen.body {
            let source = if seen.mime.contains("javascript") || seen.mime.contains("ecmascript") {
                Some("script")
            } else if seen.mime.starts_with("text/html")
                || seen.mime.starts_with("application/xhtml")
            {
                Some("page")
            } else if seen.mime.contains("json") {
                Some("json")
            } else {
                None
            };
            if let Some(source) = source {
                let mut hosts: BTreeSet<String> = URL_LITERAL
                    .captures_iter(body)
                    .filter_map(|found| found.get(1))
                    .map(|host| host.as_str().to_ascii_lowercase())
                    .collect();
                if source == "page" {
                    for policy in META_CSP
                        .captures_iter(body)
                        .filter_map(|found| found.get(1))
                    {
                        for (directive, host, wildcard) in csp_hosts(policy.as_str()) {
                            found.push((host, wildcard, format!("meta-csp:{directive}"), None));
                        }
                    }
                }
                hosts.remove(&seen.host);
                for host in hosts {
                    found.push((host, false, source.to_owned(), None));
                }
            }
        }
        for (host, wildcard, source, header) in found {
            self.coverage.declarations += 1;
            let entry = self.declared.entry(host).or_insert_with(|| Declared {
                sources: BTreeSet::new(),
                wildcard,
                count: 0,
                first: place(header),
            });
            entry.sources.insert(source);
            entry.wildcard |= wildcard;
            entry.count += 1;
        }
    }

    /// Host and header-name signals matched against what the traffic declared
    /// rather than sent: technology, signal, host and where it was declared.
    pub(super) fn declared_matches(&self) -> Vec<(usize, usize, String, Place)> {
        let rules = &*RULES;
        let mut out = Vec::new();
        for (index, signal) in rules.signals.iter().enumerate() {
            match signal.on {
                On::Host => {
                    let Some(pattern) = &signal.pattern else {
                        continue;
                    };
                    for (host, declared) in &self.declared {
                        if pattern.is_match(host) {
                            out.push((
                                signal.technology,
                                index,
                                host.clone(),
                                declared.first.clone(),
                            ));
                        }
                    }
                }
                On::RequestHeader | On::ResponseHeader if signal.pattern.is_none() => {
                    let names = if signal.on == On::RequestHeader {
                        &self.declared_request_headers
                    } else {
                        &self.declared_response_headers
                    };
                    if let Some((host, place)) =
                        signal.name.as_ref().and_then(|name| names.get(name))
                    {
                        out.push((signal.technology, index, host.clone(), place.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// An absolute http(s) or ws(s) URL literal's host, in a body.
static URL_LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:https?|wss?)://([A-Za-z0-9](?:[A-Za-z0-9-]{0,62}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,62}[A-Za-z0-9])?)*\.[A-Za-z]{2,63})\b"#).unwrap()
});
/// A page's `<meta http-equiv="Content-Security-Policy" content="...">`.
static META_CSP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<meta\s+http-equiv=["']?content-security-policy["']?\s+content="([^"]*)""#)
        .unwrap()
});

static HEADER_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9!#$%&'*+.^_`|~-]{1,64}$").unwrap());
static HOST_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?)+$")
        .unwrap()
});

/// The host of a URL or CSP source expression: scheme, port and path dropped,
/// a leading `*.` reported as a wildcard. None for keywords and schemes.
fn source_host(source: &str) -> Option<(String, bool)> {
    let source = source.trim().trim_matches('\'').to_ascii_lowercase();
    let rest = source
        .split_once("://")
        .map_or(source.as_str(), |(_, rest)| rest);
    let rest = rest.split(['/', '?', '#']).next()?;
    let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    let host = match rest.rsplit_once(':') {
        Some((host, port)) if port == "*" || port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => rest,
    };
    let (host, wildcard) = match host.strip_prefix("*.") {
        Some(host) => (host, true),
        None => (host, false),
    };
    HOST_NAME
        .is_match(host)
        .then(|| (host.to_owned(), wildcard))
}

/// (directive, host, wildcard) for every host source of a policy.
pub(super) fn csp_hosts(policy: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for directive in policy.split([';', ',']) {
        let mut tokens = directive.split_ascii_whitespace();
        let Some(name) = tokens.next() else { continue };
        let name = name.to_ascii_lowercase();
        if !HEADER_NAME.is_match(&name) {
            continue;
        }
        for token in tokens {
            if token.starts_with('\'') || token.ends_with(':') {
                continue;
            }
            if let Some((host, wildcard)) = source_host(token) {
                out.push((name.clone(), host, wildcard));
            }
        }
    }
    out
}

/// Hosts of the absolute URLs in a Report-To, Reporting-Endpoints or NEL value.
fn url_hosts(value: &str) -> Vec<String> {
    URL_LITERAL
        .captures_iter(value)
        .filter_map(|found| found.get(1))
        .map(|host| host.as_str().to_ascii_lowercase())
        .collect()
}

/// (rel, host) for each absolute URL a Link header names.
pub(super) fn link_hosts(value: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for link in value.split(',') {
        let Some((target, params)) = link
            .trim()
            .strip_prefix('<')
            .and_then(|rest| rest.split_once('>'))
        else {
            continue;
        };
        let rel = params
            .split(';')
            .filter_map(|param| param.trim().strip_prefix("rel="))
            .map(|rel| rel.trim_matches('"').to_ascii_lowercase())
            .find(|rel| HEADER_NAME.is_match(rel))
            .unwrap_or_else(|| "link".into());
        if target.contains("://")
            && let Some((host, _)) = source_host(target)
        {
            out.push((rel, host));
        }
    }
    out
}

/// A host a network request can name: a dotted name, `localhost` or an IP
/// literal, with an optional port. Brave's own pages arrive as bare words.
pub(super) fn network_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    name == "localhost"
        || name.parse::<IpAddr>().is_ok()
        || name.trim_matches(['[', ']']).parse::<IpAddr>().is_ok()
        || HOST_NAME.is_match(name)
}

/// Lowercase header names of a CORS list.
pub(super) fn header_names(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| name != "*" && HEADER_NAME.is_match(name))
        .collect()
}
