//! Frame kinds in a document listing. The browser's target record names a
//! main frame and nothing else, so a child frame's relation to the top
//! document is derived from origins alone, or left undetermined.
use serde_json::{Value, json};

/// Derived from the listing alone. The browser's target record carries no
/// parent frame and no renderer process, so a child frame is compared with
/// every listed top-level document; when they disagree the relation is
/// undetermined rather than guessed. Under Chromium's full site isolation a
/// cross-site child runs in its own renderer process, an out-of-process frame.
pub(super) fn annotate_frames(targets: &mut [Value]) {
    let tops = targets
        .iter()
        .filter(|target| target["main_frame"] == true)
        .filter_map(|target| target["origin"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    for target in targets.iter_mut() {
        if target["main_frame"] == true {
            target["frame"] = json!("top");
            continue;
        }
        target["frame"] = json!("child");
        let origin = target["origin"].as_str().unwrap_or_default().to_owned();
        let mut relations = tops.iter().map(|top| frame_relation(&origin, top));
        let relation = match relations.next() {
            Some(first) if relations.all(|other| other == first) => first,
            _ => "undetermined",
        };
        target["top_relation"] = json!(relation);
        target["out_of_process"] = match relation {
            "cross_site" => json!(true),
            "same_origin" => json!(false),
            // Same-site frames normally share a process, but an
            // Origin-Agent-Cluster header can still isolate one.
            _ => Value::Null,
        };
    }
}

/// Schemeful same-site without the public suffix list: equal hosts, or equal
/// IP addresses, are same-site; a different scheme, an IP against a name, or
/// names whose last two labels differ are cross-site, because a registrable
/// domain always spans at least two labels. Two names that share their last
/// two labels need the list (`a.example.com` and `b.example.com` are
/// same-site, `a.github.io` and `b.github.io` are not), so they stay
/// undetermined. An opaque or non-HTTP origin is undetermined.
pub(super) fn frame_relation(child: &str, top: &str) -> &'static str {
    let parse = |origin: &str| {
        url::Url::parse(origin)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
    };
    let (Some(child_url), Some(top_url)) = (parse(child), parse(top)) else {
        return "undetermined";
    };
    if child == top {
        return "same_origin";
    }
    if child_url.scheme() != top_url.scheme() {
        return "cross_site";
    }
    match (child_url.host().unwrap(), top_url.host().unwrap()) {
        (url::Host::Domain(a), url::Host::Domain(b)) => {
            fn suffix(host: &str) -> Vec<&str> {
                host.rsplitn(3, '.').take(2).collect()
            }
            if a == b {
                "same_site"
            } else if suffix(a) != suffix(b) {
                "cross_site"
            } else {
                "undetermined"
            }
        }
        (url::Host::Domain(_), _) | (_, url::Host::Domain(_)) => "cross_site",
        (a, b) if a == b => "same_site",
        _ => "cross_site",
    }
}
