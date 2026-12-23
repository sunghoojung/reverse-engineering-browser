//! The URL of a HAR entry. HAR 1.2 asks for an absolute one, and a strict
//! reader refuses the whole archive over a single entry without it. A session
//! without request content records no path, query or port, and a redirect's
//! record no scheme either. So every entry gets an absolute URL made of what is
//! known, with `unknown` for a scheme that is not, and a comment that says what
//! it lacks.
use std::path::Path;

use serde_json::Value;

use super::bodies::{self, Gap};
use super::{Hop, named};
use crate::request_index::{self, UNKNOWN_SCHEME as UNKNOWN, spelled_scheme};

/// A recorded scheme, but for `other`: that is the class of every scheme without
/// one of its own, which an earlier browser did not name.
fn known(scheme: &str) -> Option<&str> {
    (scheme != "other" && scheme != UNKNOWN).then_some(scheme)
}

#[derive(Clone)]
pub(super) struct Address {
    pub url: String,
    /// Why this is not the whole URL.
    pub gap: Option<Gap>,
    /// The same for a reader that skips `_reb`.
    pub comment: Option<String>,
}

/// The absolute URL of what is known: `place` is the host with its port, or
/// empty, and `rest` the path and query, or None when they are not known.
fn compose(scheme: Option<&str>, place: &str, rest: Option<&str>, gap: Option<Gap>) -> Address {
    let slashes = if place.is_empty() { "" } else { "//" };
    let shown = scheme.unwrap_or(UNKNOWN);
    let url = format!("{shown}:{slashes}{place}{}", rest.unwrap_or(""));
    let gap = gap.or_else(|| scheme.is_none().then(|| Gap::new("url", "scheme_unknown")));
    let comment = gap.is_some().then(|| match rest {
        Some(_) => {
            let cut = "This URL is cut: the rest of its path and query is not available.";
            let scheme_unknown = "The scheme of this URL is not known: `unknown` stands for it.";
            match (
                scheme,
                gap.as_ref()
                    .is_some_and(|gap| gap.reason != "scheme_unknown"),
            ) {
                (None, true) => format!("{scheme_unknown} {cut}"),
                (None, false) => scheme_unknown.to_owned(),
                (Some(_), _) => cut.to_owned(),
            }
        }
        None => {
            let host = if place.contains(':') {
                "host and port"
            } else {
                "host"
            };
            match (scheme, place.is_empty()) {
                (Some(_), false) => format!("Only the scheme and {host} of this URL are known."),
                (None, false) => format!(
                    "Only the {host} of this URL is known: `unknown` stands for its scheme."
                ),
                (Some(_), true) => "Only the scheme of this URL is known.".to_owned(),
                (None, true) => "Nothing of this URL is known.".to_owned(),
            }
        }
    });
    Address { url, gap, comment }
}

/// The hop's URL. A target past 116 bytes is read from its verified artifact;
/// without one the prefix stands.
pub(super) fn of_hop(hop: &Hop, artifacts: &[Value], root: &Path) -> Address {
    let host = hop.host.as_deref().unwrap_or("");
    let class = hop.record["scheme_class"].as_u64().unwrap_or(0);
    let recorded = u8::try_from(class)
        .ok()
        .and_then(request_index::scheme_name);
    let (recorded, host) = spelled_scheme(host)
        .map_or((recorded, host), |(scheme, host)| (Some(scheme), host));
    let recorded = recorded.and_then(known);
    let Some(child) = hop.target else {
        // A metadata-only session names the host alone.
        return compose(recorded, host, None, Some(Gap::new("url", "host_only")));
    };
    let Some(target) = request_index::decode_target(child) else {
        return compose(recorded, host, None, Some(Gap::new("url", "malformed")));
    };
    let mut text = target.text.clone();
    let mut gap = None;
    if target.length > 116 {
        match whole_target(child, &target, artifacts, root) {
            Ok(whole) => text = whole,
            Err(error) => gap = Some(error),
        }
    }
    let place = if target.port != 0 {
        format!("{host}:{}", target.port)
    } else {
        host.to_owned()
    };
    compose(
        target.scheme.as_deref().or(recorded),
        &place,
        Some(&text),
        gap,
    )
}

/// Where an answer's `location` header sends the client, for a redirect that no
/// record of its own names: the network service refused it. Empty without one.
pub(super) fn of_location(base: &str, headers: &Value) -> String {
    let locations = headers.as_array().into_iter().flatten();
    locations
        .filter(|header| header["_reb_withheld"] != true)
        .find_map(|header| {
            let name = header["name"].as_str()?;
            name.eq_ignore_ascii_case("location")
                .then(|| header["value"].as_str())?
        })
        .map(|location| {
            let whole = url::Url::parse(base).and_then(|base| base.join(location));
            whole.map_or_else(|_| location.to_owned(), String::from)
        })
        .unwrap_or_default()
}

/// The URL a row shows, with a target past 116 bytes read from the artifact its
/// `request_target` record names. `own` are the records of its root request.
pub(super) fn of_row(row: &Value, own: &[&Value], artifacts: &[Value], root: &Path) -> Address {
    let of = |kind: &str| own.iter().find(|event| event["type"] == kind).copied();
    let path = row["path"].as_str().unwrap_or("");
    // The row shows the last hop, and its scheme class is the first one's.
    let scheme = row["scheme"]
        .as_str()
        .filter(|_| of("request_redirected").is_none())
        .and_then(known);
    let Some(prefix) = row["target"].as_str() else {
        let reason = if row["target_malformed"] == true {
            "malformed"
        } else {
            "host_only"
        };
        let gap = Some(Gap::new("url", reason));
        // No record of this row named a URL: the row shows a label.
        if row["target_kind"] == "unknown" {
            return compose(None, "", None, gap);
        }
        // The row names the scheme itself where it is not a web one.
        let (scheme, place) =
            spelled_scheme(path).map_or((scheme, path), |(scheme, place)| (known(scheme), place));
        return compose(scheme, place, None, gap);
    };
    let (text, gap) = if row["url_truncated"] == true {
        let whole = of("request_target")
            .and_then(|child| Some((child, request_index::decode_target(child)?)))
            .map(|(child, target)| whole_target(child, &target, artifacts, root));
        match whole {
            Some(Ok(text)) => (text, None),
            Some(Err(gap)) => (prefix.to_owned(), Some(gap)),
            None => (prefix.to_owned(), Some(Gap::new("url", "target_cut"))),
        }
    } else {
        (prefix.to_owned(), None)
    };
    match path.strip_suffix(prefix).and_then(spelled_scheme) {
        Some((scheme, place)) => compose(known(scheme), place, Some(&text), gap),
        None => compose(scheme, row["host"].as_str().unwrap_or(""), Some(&text), gap),
    }
}

/// A target past 116 bytes, whole from its verified artifact.
fn whole_target(
    child: &Value,
    target: &request_index::Target,
    artifacts: &[Value],
    root: &Path,
) -> Result<String, Gap> {
    let artifact = named(artifacts, child, "request_target");
    if artifact.is_none() && child["artifact_id"] == "0" {
        return Err(Gap::new("url", "target_cut"));
    }
    bodies::retained(root, artifact, Some(u64::from(target.length)), None)
        .map(|bytes| request_index::payload_text(&bytes))
        .map_err(|reason| Gap {
            artifact: child["artifact_id"].as_str().map(str::to_owned),
            ..Gap::new("url", reason)
        })
}

/// The `httpVersion` of an entry, in the form HAR 1.2 shows and Firefox writes,
/// which readers know where they drop or misread `h2`. A response names what TLS
/// or QUIC negotiated. Chromium speaks only HTTP/1.x without a negotiation, so a
/// response that names nothing, and any request to an `http:` URL, is
/// `HTTP/1.1`: the capture has no status line, so an HTTP/1.0 answer reads the
/// same, and `_reb.protocol` is null. It is empty, as browsers write it, when
/// nothing says which version was spoken.
pub(super) fn http_version(protocol: Option<&str>, url: &str, answered: bool) -> String {
    let unnegotiated = match url.split(':').next() {
        Some("http" | "ws") => true,
        Some("https" | "wss" | UNKNOWN) => answered,
        _ => false,
    };
    match protocol {
        Some("http/1.0") => "HTTP/1.0",
        Some("http/1.1") => "HTTP/1.1",
        Some("h2") => "HTTP/2",
        Some("h3") => "HTTP/3",
        Some(name) => name,
        None if unnegotiated => "HTTP/1.1",
        None => "",
    }
    .to_owned()
}
