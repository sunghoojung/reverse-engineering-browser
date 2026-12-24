//! Backend map (docs/product/backend-map-v1.md, protocol/http-api.md
//! "Backend map"): an offline reading of every Traffic row of a session that
//! guesses the site's backend from what its front end already received. It
//! sends no request and looks nothing up; every finding names the rows,
//! hops and header, cookie, host, path or body signal it rests on.
//!
//! Rows are read through the HAR export's exact joins (`request_har`), one
//! row's records at a time. Credential header values never reach a rule:
//! cookie names are taken from `Cookie` and `Set-Cookie` and every value of a
//! credential-named header is dropped before matching. A rule may return a
//! short token it captured, such as an edge region, and nothing else of a
//! value, since whole values of headers such as `x-vercel-id` carry request
//! identifiers.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::request_har::worker_answer;

mod declared;
mod document;
mod parts;
mod routes;
mod rules;
mod traffic;

use declared::network_host;
pub(crate) use parts::{Parts, ROWS as PART_ROWS, key as part_key};
use routes::{ROUTE_TEMPLATE, api_style, is_static, static_prefix, status_class, template};
use rules::{compile, providers_of};
use traffic::{cookie_names, header, matches, readable};

pub const FORMAT: &str = "reb-backend-map-v1";
const RULES_FORMAT: &str = "reb-backend-signatures-v1";
const RANGES_FORMAT: &str = "reb-backend-ip-ranges-v1";
/// A captured token is returned only in this shape: short and plain, so a
/// rule that matched more than it meant to cannot echo a request ID or a
/// secret-length value.
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._:+/-]{0,47}$").unwrap());

/// Where a signal looks. Header, cookie and query names are compared in
/// ASCII lowercase; patterns see values as captured.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum On {
    ResponseHeader,
    ResponseHeaderPrefix,
    RequestHeader,
    RequestHeaderPrefix,
    Cookie,
    Host,
    Path,
    QueryKey,
    Body,
    RequestBody,
    RemoteAddress,
    Protocol,
}

impl On {
    fn name(self) -> &'static str {
        match self {
            On::ResponseHeader => "response_header",
            On::ResponseHeaderPrefix => "response_header_prefix",
            On::RequestHeader => "request_header",
            On::RequestHeaderPrefix => "request_header_prefix",
            On::Cookie => "cookie",
            On::Host => "host",
            On::Path => "path",
            On::QueryKey => "query_key",
            On::Body => "body",
            On::RequestBody => "request_body",
            On::RemoteAddress => "remote_address",
            On::Protocol => "protocol",
        }
    }
    /// Signals that read captured content rather than metadata.
    fn content(self) -> bool {
        matches!(self, On::Body | On::RequestBody)
    }
}

/// `vendor`: a marker one product emits by design. `convention`: a name or
/// shape that products share or that anyone can set, so it supports a guess.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Tier {
    Vendor,
    Convention,
}

impl Tier {
    fn name(self) -> &'static str {
        match self {
            Tier::Vendor => "vendor",
            Tier::Convention => "convention",
        }
    }
}

struct Signal {
    id: String,
    technology: usize,
    on: On,
    name: Option<String>,
    pattern: Option<Regex>,
    mime: Option<Regex>,
    ranges: Option<usize>,
    capture: Option<(String, usize)>,
    weight: u8,
    tier: Tier,
    description: String,
}

struct Technology {
    id: String,
    name: String,
    category: String,
    references: Vec<String>,
    implies: Vec<usize>,
}

struct Prefix {
    network: IpAddr,
    bits: u8,
}

struct Provider {
    id: String,
    name: String,
    prefixes: Vec<Prefix>,
}

pub(crate) struct Rules {
    reviewed: String,
    digest: String,
    categories: Vec<(String, String)>,
    technologies: Vec<Technology>,
    signals: Vec<Signal>,
    providers: Vec<Provider>,
    ranges_retrieved: String,
    ranges_digest: String,
}

const SIGNATURES: &str = include_str!("../assets/backend-signatures.json");
const RANGES: &str = include_str!("../assets/backend-ip-ranges.json");

pub(crate) static RULES: LazyLock<Rules> =
    LazyLock::new(|| compile(SIGNATURES, RANGES).expect("Reviewed backend signatures"));

/// Where one finding's evidence came from: a Traffic row and hop, and for a
/// header signal the header's own name as captured.
#[derive(Clone)]
struct Place {
    row: String,
    request: Value,
    hop: u64,
    /// The hop's start on the capture's monotonic clock.
    time: String,
    header: Option<String>,
    /// A script artifact (ID, SHA-256) instead of a Traffic row: scripts are
    /// kept as source artifacts, not as response bodies.
    artifact: Option<(String, String)>,
}

impl Place {
    fn json(&self) -> Value {
        if let Some((id, sha256)) = &self.artifact {
            return json!({"artifact_id": id, "sha256": sha256});
        }
        let mut out = json!({"row_id": self.row, "hop": self.hop, "time_ns": self.time});
        // A row with no request start (a memory-cache reuse) has no request ID.
        if self.request.is_string() {
            out["request_id"] = self.request.clone();
        }
        if let Some(header) = &self.header {
            out["header"] = json!(header);
        }
        out
    }
}

#[derive(Default)]
struct Hits {
    count: u64,
    first: Option<Place>,
    last: Option<Place>,
}

impl Hits {
    fn add(&mut self, place: Place) {
        self.count += 1;
        if self.first.is_none() {
            self.first = Some(place);
        } else {
            self.last = Some(place);
        }
    }
    fn json(&self) -> Value {
        let mut out = json!({"count": self.count, "first": self.first.as_ref().map(Place::json)});
        if let Some(last) = &self.last {
            out["last"] = last.json();
        }
        out
    }
}

#[derive(Default)]
struct Route {
    count: u64,
    statuses: BTreeMap<String, u64>,
    mime_types: BTreeMap<String, u64>,
    styles: BTreeMap<&'static str, u64>,
    query_keys: BTreeSet<String>,
    /// Route templates the server named itself (`x-matched-path`,
    /// `x-sveltekit-routeid`).
    matched: BTreeSet<String>,
    first: Option<Place>,
}

#[derive(Default)]
struct Host {
    rows: BTreeSet<String>,
    entries: u64,
    document: bool,
    methods: BTreeMap<String, u64>,
    statuses: BTreeMap<String, u64>,
    types: BTreeMap<String, u64>,
    mime_types: BTreeMap<String, u64>,
    protocols: BTreeMap<String, u64>,
    addresses: BTreeMap<String, u64>,
    with_response_headers: u64,
    static_prefixes: BTreeMap<String, u64>,
    static_count: u64,
    routes: BTreeMap<(String, String), Route>,
    /// Header names this host's CORS headers expose to the page, accept from
    /// it, and the page asked to send.
    cors_exposed: BTreeSet<String>,
    cors_allowed: BTreeSet<String>,
    cors_requested: BTreeSet<String>,
}

/// A host the session's traffic names without necessarily contacting it:
/// in a policy or Link header, or as a URL in a script, page or JSON body.
#[derive(Clone)]
struct Declared {
    sources: BTreeSet<String>,
    wildcard: bool,
    count: u64,
    first: Place,
}

#[derive(Default)]
struct Coverage {
    rows: u64,
    entries: u64,
    unlinked: u64,
    response_headers: u64,
    no_response_headers: u64,
    withheld_values: u64,
    bodies_read: u64,
    bodies_binary: u64,
    bodies_absent: u64,
    request_bodies_read: u64,
    paths_known: u64,
    captures_refused: u64,
    declarations: u64,
    internal: u64,
    scripts_read: u64,
    scripts_unreadable: u64,
    shields_blocked: u64,
    shields_replaced: u64,
    shields_scripts: u64,
    worker_answers: u64,
    page_refused: u64,
    preflights: u64,
}

/// One HAR entry seen through what rules may read.
struct Seen<'a> {
    host: String,
    path: String,
    query_keys: Vec<String>,
    method: String,
    status: u64,
    protocol: String,
    mime: String,
    address: Option<IpAddr>,
    providers: Vec<usize>,
    response: Vec<(String, String, &'a str)>,
    request: Vec<(String, String, &'a str)>,
    cookies: BTreeSet<String>,
    body: Option<&'a str>,
    request_body: Option<&'a str>,
    request_type: String,
}

#[derive(Default)]
struct Finding {
    signals: BTreeMap<usize, BTreeMap<String, Hits>>,
    captures: BTreeMap<String, BTreeMap<String, u64>>,
}

/// The digests of the scripts Shields ran in pages.
pub(crate) fn shields_texts(manifest: &[Value]) -> BTreeSet<String> {
    manifest
        .iter()
        .filter(|artifact| artifact["capture_origin"] == "shields_injected")
        .filter_map(|artifact| artifact["sha256"].as_str().map(str::to_owned))
        .collect()
}

/// Whether a script artifact holds code Shields added: the injected script
/// itself, or the copy a stack or an allocation kept of it. A response or a
/// compile of the page's own with the same text stays the page's.
pub(crate) fn from_shields(artifact: &Value, shields_texts: &BTreeSet<String>) -> bool {
    match artifact["capture_origin"].as_str() {
        Some("shields_injected") => true,
        Some("stack_script" | "runtime_allocating_script") => artifact["sha256"]
            .as_str()
            .is_some_and(|sha256| shields_texts.contains(sha256)),
        _ => false,
    }
}

/// Everything one walk of a session's rows has gathered.
#[derive(Default)]
pub(crate) struct Map {
    coverage: Coverage,
    hosts: BTreeMap<String, Host>,
    findings: BTreeMap<usize, Finding>,
    /// Providers whose ranges hold each address seen, so each distinct
    /// address is tested against the ranges once.
    providers: HashMap<IpAddr, Vec<usize>>,
    declared: BTreeMap<String, Declared>,
    /// Header names a CORS header declared, with where it first did.
    declared_request_headers: BTreeMap<String, (String, Place)>,
    declared_response_headers: BTreeMap<String, (String, Place)>,
}

impl Map {
    /// Folds one Traffic row and its HAR entries.
    pub(crate) fn add_row(&mut self, row: &Value, entries: &[Value]) {
        let rules = &*RULES;
        self.coverage.rows += 1;
        let row_id = row["id"].as_str().unwrap_or("").to_owned();
        let request_type = row["type"].as_str().unwrap_or("other").to_owned();
        let last = entries.len().saturating_sub(1);
        let shields = row["shields"].as_str();
        for (position, entry) in entries.iter().enumerate() {
            self.coverage.entries += 1;
            let reb = &entry["_reb"];
            if reb["outcome"] == "unlinked" {
                self.coverage.unlinked += 1;
            }
            let url_text = entry["request"]["url"].as_str().unwrap_or("");
            let parsed = url::Url::parse(url_text).ok();
            let host = parsed
                .as_ref()
                .and_then(|url| {
                    url.host_str().map(|host| match url.port() {
                        Some(port) => format!("{host}:{port}"),
                        None => host.to_owned(),
                    })
                })
                .or_else(|| row["host"].as_str().map(str::to_owned))
                .or_else(|| row["domain"].as_str().map(str::to_owned))
                .unwrap_or_default()
                .to_ascii_lowercase();
            // Browser-internal pages (new tab, theme, resources) are not the
            // site's traffic: a URL must be the web's, and one whose scheme was
            // not recorded must name a network host.
            let web = match parsed.as_ref().map(url::Url::scheme) {
                Some("http" | "https" | "ws" | "wss") => true,
                Some("unknown") | None => network_host(&host),
                Some(_) => false,
            };
            if row["browser_internal"] == true || !web {
                self.coverage.internal += 1;
                continue;
            }
            // An entry whose path was not recorded has the URL of its host alone.
            let parsed = parsed.filter(|_| {
                let missing = reb["missing"].as_array();
                !missing.into_iter().flatten().any(|gap| {
                    gap["part"] == "url"
                        && matches!(gap["reason"].as_str(), Some("host_only" | "malformed"))
                })
            });
            let path = parsed
                .as_ref()
                .map(|url| url.path().to_owned())
                .unwrap_or_default();
            if parsed.is_some() {
                self.coverage.paths_known += 1;
            }
            let query_keys: Vec<String> = parsed
                .as_ref()
                .map(|url| {
                    url.query_pairs()
                        .map(|(key, _)| key.to_ascii_lowercase())
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect()
                })
                .unwrap_or_default();
            let final_hop = position == last;
            // A stand-in Shields answered with and what a service worker gave
            // say nothing about the server, so only what the page sent is read
            // from that entry, and what the server said to a request that asked
            // both.
            let worker = final_hop && worker_answer::answered(row);
            let stand_in = worker || final_hop && shields == Some("replaced");
            if worker {
                self.coverage.worker_answers += 1;
            } else if stand_in {
                self.coverage.shields_replaced += 1;
            } else if final_hop && shields == Some("blocked") {
                self.coverage.shields_blocked += 1;
            }
            if !row["blocked_reason"].is_null() {
                self.coverage.page_refused += 1;
            }
            if row["initiator"] == "preflight" {
                self.coverage.preflights += 1;
            }
            let network = &reb["network_answer"];
            let stand_in = stand_in && network.is_null();
            let (response, mime) = if stand_in {
                (&Value::Null, "")
            } else if worker {
                (network, network["mime_type"].as_str().unwrap_or(""))
            } else if final_hop {
                (&entry["response"], row["mime_type"].as_str().unwrap_or(""))
            } else {
                (&entry["response"], "")
            };
            let mime = mime.to_ascii_lowercase();
            let mut cookies = BTreeSet::new();
            cookie_names(&entry["request"]["headers"], &mut cookies);
            cookie_names(&response["headers"], &mut cookies);
            let response_headers =
                readable(&response["headers"], &mut self.coverage.withheld_values);
            let request_headers = readable(
                &entry["request"]["headers"],
                &mut self.coverage.withheld_values,
            );
            if response_headers.is_empty() && !stand_in {
                self.coverage.no_response_headers += 1;
            } else if !stand_in {
                self.coverage.response_headers += 1;
            }
            let content = &response["content"];
            let body = match (content["text"].as_str(), content["encoding"].as_str()) {
                (Some(text), None) => {
                    self.coverage.bodies_read += 1;
                    Some(text)
                }
                (Some(_), Some(_)) => {
                    self.coverage.bodies_binary += 1;
                    None
                }
                _ => {
                    if final_hop && !stand_in {
                        self.coverage.bodies_absent += 1;
                    }
                    None
                }
            };
            // Only a retained body was read; other states carry an empty text.
            let request_body = entry["request"]["postData"]["text"].as_str().filter(|_| {
                matches!(
                    entry["request"]["postData"]["_reb_state"].as_str(),
                    Some("captured" | "captured_truncated")
                )
            });
            if request_body.is_some() {
                self.coverage.request_bodies_read += 1;
            }
            let address = if worker {
                &network["remote_address"]
            } else {
                &entry["serverIPAddress"]
            };
            let address: Option<IpAddr> = address.as_str().filter(|_| !stand_in).and_then(|text| {
                text.trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse()
                    .ok()
            });
            let providers = address
                .map(|address| {
                    self.providers
                        .entry(address)
                        .or_insert_with(|| providers_of(rules, address))
                        .clone()
                })
                .unwrap_or_default();
            let seen = Seen {
                host: host.clone(),
                path: path.clone(),
                query_keys,
                method: entry["request"]["method"]
                    .as_str()
                    .unwrap_or("GET")
                    .to_owned(),
                status: response["status"].as_u64().unwrap_or(0),
                // Not `httpVersion`, which also names one the capture did not.
                protocol: if worker { network } else { reb }["protocol"]
                    .as_str()
                    .unwrap_or("")
                    .to_ascii_lowercase(),
                mime,
                address,
                providers,
                response: response_headers,
                request: request_headers,
                cookies,
                body,
                request_body,
                request_type: request_type.clone(),
            };
            let place = |header: Option<&str>| Place {
                row: row_id.clone(),
                request: reb["request_id"].clone(),
                hop: reb["hop"].as_u64().unwrap_or(0),
                time: reb["monotonic_time_ns"]
                    .as_str()
                    .or_else(|| row["first_time_ns"].as_str())
                    .unwrap_or("0")
                    .to_owned(),
                header: header.map(str::to_owned),
                artifact: None,
            };
            self.fold_host(row, &seen, &place(None), final_hop);
            self.declare(&seen, &place);
            for (index, signal) in rules.signals.iter().enumerate() {
                for (header_name, token) in matches(signal, &seen) {
                    let finding = self.findings.entry(signal.technology).or_default();
                    finding
                        .signals
                        .entry(index)
                        .or_default()
                        .entry(seen.host.clone())
                        .or_default()
                        .add(place(header_name.as_deref()));
                    if let (Some((name, _)), Some(token)) = (&signal.capture, token) {
                        if TOKEN.is_match(&token) {
                            *finding
                                .captures
                                .entry(name.clone())
                                .or_default()
                                .entry(token)
                                .or_default() += 1;
                        } else {
                            self.coverage.captures_refused += 1;
                        }
                    }
                }
            }
        }
    }

    fn fold_host(&mut self, row: &Value, seen: &Seen, place: &Place, final_hop: bool) {
        let host = self.hosts.entry(seen.host.clone()).or_default();
        host.rows.insert(place.row.clone());
        host.entries += 1;
        if row["main_frame"] == true && seen.request_type == "doc" {
            host.document = true;
        }
        *host.methods.entry(seen.method.clone()).or_default() += 1;
        let status = status_class(seen.status);
        *host.statuses.entry(status.clone()).or_default() += 1;
        if final_hop {
            *host.types.entry(seen.request_type.clone()).or_default() += 1;
        }
        if !seen.mime.is_empty() {
            *host.mime_types.entry(seen.mime.clone()).or_default() += 1;
        }
        if !seen.protocol.is_empty() {
            *host.protocols.entry(seen.protocol.clone()).or_default() += 1;
        }
        if let Some(address) = seen.address {
            *host.addresses.entry(address.to_string()).or_default() += 1;
        }
        if !seen.response.is_empty() {
            host.with_response_headers += 1;
        }
        if seen.path.is_empty() {
            return;
        }
        if final_hop && is_static(&seen.request_type, &seen.mime) {
            host.static_count += 1;
            *host
                .static_prefixes
                .entry(static_prefix(&seen.path))
                .or_default() += 1;
            return;
        }
        let route = host
            .routes
            .entry((seen.method.clone(), template(&seen.path)))
            .or_default();
        route.count += 1;
        *route.statuses.entry(status).or_default() += 1;
        if !seen.mime.is_empty() {
            *route.mime_types.entry(seen.mime.clone()).or_default() += 1;
        }
        *route.styles.entry(api_style(seen)).or_default() += 1;
        route.query_keys.extend(seen.query_keys.iter().cloned());
        for name in [
            "x-matched-path",
            "x-nextjs-matched-path",
            "x-sveltekit-routeid",
        ] {
            if let Some(value) = header(&seen.response, name)
                && ROUTE_TEMPLATE.is_match(value)
            {
                route.matched.insert(value.to_owned());
            }
        }
        if route.first.is_none() {
            route.first = Some(place.clone());
        }
    }

    /// The hosts the walk of rows saw, so scripts can be kept to them.
    pub(crate) fn hosts(&self) -> BTreeSet<String> {
        self.hosts.keys().cloned().collect()
    }

    /// A script Shields ran in the page, which is left out of the map.
    pub(crate) fn script_from_shields(&mut self) {
        self.coverage.shields_scripts += 1;
    }

    /// A script artifact that could not be read whole and verified.
    pub(crate) fn script_unreadable(&mut self) {
        self.coverage.scripts_unreadable += 1;
    }

    /// Folds one distinct script artifact: body signals that read scripts and
    /// the URLs it names. Its host is the artifact URL's host; nothing about
    /// the host itself is counted again, since its rows were.
    pub(crate) fn add_script(&mut self, artifact: &Value, text: &str) {
        let rules = &*RULES;
        self.coverage.scripts_read += 1;
        let url = artifact["url"].as_str().unwrap_or("");
        let host = url::Url::parse(url)
            .ok()
            .and_then(|url| {
                url.host_str().map(|host| match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            })
            .unwrap_or_default()
            .to_ascii_lowercase();
        let seen = Seen {
            host: host.clone(),
            path: String::new(),
            query_keys: Vec::new(),
            method: String::new(),
            status: 0,
            protocol: String::new(),
            mime: "application/javascript".into(),
            address: None,
            providers: Vec::new(),
            response: Vec::new(),
            request: Vec::new(),
            cookies: BTreeSet::new(),
            body: Some(text),
            request_body: None,
            request_type: "js".into(),
        };
        let identity = (
            artifact["artifact_id"].as_str().unwrap_or("").to_owned(),
            artifact["sha256"].as_str().unwrap_or("").to_owned(),
        );
        let place = |_: Option<&str>| Place {
            row: String::new(),
            request: Value::Null,
            hop: 0,
            time: String::new(),
            header: None,
            artifact: Some(identity.clone()),
        };
        for (index, signal) in rules.signals.iter().enumerate() {
            if signal.on != On::Body {
                continue;
            }
            for (_, token) in matches(signal, &seen) {
                let finding = self.findings.entry(signal.technology).or_default();
                finding
                    .signals
                    .entry(index)
                    .or_default()
                    .entry(host.clone())
                    .or_default()
                    .add(place(None));
                if let (Some((name, _)), Some(token)) = (&signal.capture, token) {
                    if TOKEN.is_match(&token) {
                        *finding
                            .captures
                            .entry(name.clone())
                            .or_default()
                            .entry(token)
                            .or_default() += 1;
                    } else {
                        self.coverage.captures_refused += 1;
                    }
                }
            }
        }
        self.declare(&seen, &place);
    }
}

#[cfg(test)]
mod tests;
