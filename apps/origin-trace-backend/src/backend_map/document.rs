//! The finished backend map document: confidence, scope and party of each
//! technology, the hosts and their routes, and coverage.
use super::{FORMAT, Host, Map, Place, RANGES_FORMAT, RULES, RULES_FORMAT};
use crate::request_index;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

impl Map {
    /// The finished document.
    pub(crate) fn document(&self, index: Value) -> Value {
        let rules = &*RULES;
        // Sites of the top-level documents name the first party.
        let mut sites: BTreeSet<String> = self
            .hosts
            .iter()
            .filter(|(_, host)| host.document)
            .filter_map(|(name, _)| request_index::site(name))
            .collect();
        if sites.is_empty() {
            // Without a top-level document, the busiest host stands in, labeled.
            if let Some((name, _)) = self.hosts.iter().max_by_key(|(_, host)| host.entries) {
                sites.extend(request_index::site(name));
            }
        }
        let party = |host: &str| {
            if request_index::site(host).is_some_and(|site| sites.contains(&site)) {
                "first_party"
            } else {
                "third_party"
            }
        };

        // Direct confidence: each distinct signal counts once, capped at 100.
        let mut direct: BTreeMap<usize, u32> = BTreeMap::new();
        for (&technology, finding) in &self.findings {
            let total: u32 = finding
                .signals
                .keys()
                .map(|&signal| u32::from(rules.signals[signal].weight))
                .sum();
            direct.insert(technology, total.min(100));
        }
        // An implied technology takes the confidence of what implies it.
        let mut implied: BTreeMap<usize, (u32, BTreeSet<usize>)> = BTreeMap::new();
        let mut stack: Vec<(usize, u32, usize)> = direct
            .iter()
            .flat_map(|(&from, &confidence)| {
                rules.technologies[from]
                    .implies
                    .iter()
                    .map(move |&to| (to, confidence, from))
            })
            .collect();
        while let Some((to, confidence, from)) = stack.pop() {
            let entry = implied.entry(to).or_insert((0, BTreeSet::new()));
            let grew = confidence > entry.0;
            let named = entry.1.insert(from);
            entry.0 = entry.0.max(confidence);
            if grew || named {
                for &next in &rules.technologies[to].implies {
                    stack.push((next, confidence, to));
                }
            }
        }
        // Declared evidence: a host or header name the traffic named without
        // the page contacting or sending it. It is listed beside direct
        // evidence and, alone, supports at most DECLARED_CONFIDENCE.
        let mut declared: BTreeMap<usize, BTreeMap<usize, BTreeMap<String, Place>>> =
            BTreeMap::new();
        for (technology, signal, host, place) in self.declared_matches() {
            declared
                .entry(technology)
                .or_default()
                .entry(signal)
                .or_default()
                .entry(host)
                .or_insert(place);
        }
        let mut technologies = Vec::new();
        let ids: BTreeSet<usize> = direct
            .keys()
            .chain(implied.keys())
            .chain(declared.keys())
            .copied()
            .collect();
        for id in ids {
            let technology = &rules.technologies[id];
            let finding = self.findings.get(&id);
            let own = direct.get(&id).copied();
            let by = implied.get(&id);
            let declarations = declared.get(&id);
            let declared_confidence = declarations.map(|signals| {
                let total: u32 = signals
                    .keys()
                    .map(|&signal| u32::from(rules.signals[signal].weight))
                    .sum();
                total.min(DECLARED_CONFIDENCE)
            });
            let confidence = own
                .unwrap_or(0)
                .max(by.map_or(0, |by| by.0))
                .max(declared_confidence.unwrap_or(0));
            let mut hosts: BTreeSet<String> = BTreeSet::new();
            let mut tiers = BTreeSet::new();
            let indices: BTreeSet<usize> = finding
                .map(|finding| finding.signals.keys().copied().collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .chain(
                    declarations
                        .into_iter()
                        .flat_map(|signals| signals.keys().copied()),
                )
                .collect();
            let signals: Vec<Value> = indices
                .iter()
                .map(|&index| {
                    let signal = &rules.signals[index];
                    tiers.insert(signal.tier.name());
                    let mut list: Vec<Value> = Vec::new();
                    if let Some(places) = finding.and_then(|finding| finding.signals.get(&index)) {
                        hosts.extend(places.keys().cloned());
                        list.extend(places.iter().map(|(host, hits)| {
                            let mut out = hits.json();
                            out["host"] = json!(host);
                            out["party"] = json!(party(host));
                            out["declared"] = json!(false);
                            out
                        }));
                    }
                    if let Some(places) = declarations.and_then(|signals| signals.get(&index)) {
                        list.extend(places.iter().map(|(host, place)| {
                            json!({"host": host, "party": party(host), "declared": true, "count": 1, "first": place.json()})
                        }));
                    }
                    json!({
                        "signal_id": signal.id, "on": signal.on.name(),
                        "tier": signal.tier.name(), "weight": signal.weight,
                        "content": signal.on.content(),
                        "description": signal.description,
                        "hosts": list,
                    })
                })
                .collect();
            // A declared-only technology's party comes from its declared hosts.
            if own.is_none()
                && let Some(signals) = declarations
            {
                hosts.extend(signals.values().flat_map(|places| places.keys().cloned()));
            }
            let parties: BTreeSet<&str> = hosts.iter().map(|host| party(host)).collect();
            let details: serde_json::Map<String, Value> = finding
                .map(|finding| {
                    finding
                        .captures
                        .iter()
                        .map(|(name, values)| {
                            let mut values: Vec<(&String, &u64)> = values.iter().collect();
                            values.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
                            (
                                name.clone(),
                                json!(
                                    values
                                        .iter()
                                        .map(
                                            |(value, count)| json!({"value": value, "count": count})
                                        )
                                        .collect::<Vec<_>>()
                                ),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            technologies.push(json!({
                "id": technology.id, "name": technology.name, "category": technology.category,
                "category_label": rules.categories.iter().find(|(category, _)| *category == technology.category).map(|(_, label)| label),
                "confidence": confidence,
                "basis": if own.is_some() { "direct" } else if by.is_some() { "implied" } else { "declared" },
                "strongest_tier": if tiers.contains("vendor") { Some("vendor") } else if tiers.is_empty() { None } else { Some("convention") },
                "implied_by": by.map(|by| by.1.iter().map(|&from| rules.technologies[from].id.clone()).collect::<Vec<_>>()).unwrap_or_default(),
                "party": match (parties.contains("first_party"), parties.contains("third_party")) {
                    (true, true) => "mixed",
                    (true, false) => "first_party",
                    (false, true) => "third_party",
                    (false, false) => "implied",
                },
                "hosts": hosts,
                "details": details,
                "signals": signals,
                "references": technology.references,
            }));
        }
        // Scope: whose stack a technology belongs to. Evidence on a first-party
        // host makes it the site's; a service seen only on its vendor's hosts
        // is a service the site uses; infrastructure seen only there is the
        // vendor's own. An implied technology takes the widest scope of what
        // implies it, settled over the implication chains.
        for technology in &mut technologies {
            let scope = match technology["party"].as_str() {
                Some("first_party" | "mixed") => "site",
                Some("third_party")
                    if !infrastructure(technology["category"].as_str().unwrap_or("")) =>
                {
                    "service"
                }
                Some("third_party") => "vendor",
                _ => "",
            };
            technology["scope"] = json!(scope);
        }
        loop {
            let scopes: HashMap<String, String> = technologies
                .iter()
                .map(|t| {
                    (
                        t["id"].as_str().unwrap_or("").to_owned(),
                        t["scope"].as_str().unwrap_or("").to_owned(),
                    )
                })
                .collect();
            let mut changed = false;
            for technology in &mut technologies {
                if technology["basis"] != "implied" {
                    continue;
                }
                let best = technology["implied_by"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|id| scopes.get(id.as_str().unwrap_or("")))
                    .map(String::as_str)
                    .min_by_key(|scope| scope_rank(scope))
                    .unwrap_or("");
                if !best.is_empty()
                    && scope_rank(best) < scope_rank(technology["scope"].as_str().unwrap_or(""))
                {
                    technology["scope"] = json!(best);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for technology in &mut technologies {
            if technology["scope"] == "" {
                technology["scope"] = json!("vendor");
            }
        }
        technologies.sort_by(|a, b| {
            let rank = |value: &Value| {
                rules
                    .categories
                    .iter()
                    .position(|(id, _)| value["category"] == id.as_str())
                    .unwrap_or(usize::MAX)
            };
            scope_rank(a["scope"].as_str().unwrap_or(""))
                .cmp(&scope_rank(b["scope"].as_str().unwrap_or("")))
                .then(rank(a).cmp(&rank(b)))
                .then(b["confidence"].as_u64().cmp(&a["confidence"].as_u64()))
                .then(a["id"].as_str().cmp(&b["id"].as_str()))
        });

        let by_host: BTreeMap<&str, Vec<&str>> =
            technologies
                .iter()
                .fold(BTreeMap::new(), |mut out, technology| {
                    for host in technology["hosts"].as_array().into_iter().flatten() {
                        if let (Some(host), Some(id)) = (host.as_str(), technology["id"].as_str()) {
                            out.entry(host).or_insert_with(Vec::new).push(id);
                        }
                    }
                    out
                });
        let mut hosts: Vec<Value> = self
            .hosts
            .iter()
            .map(|(name, host)| {
                let addresses: Vec<Value> = host
                    .addresses
                    .iter()
                    .map(|(address, count)| {
                        let providers: Vec<&str> = address
                            .parse::<IpAddr>()
                            .ok()
                            .and_then(|address| self.providers.get(&address))
                            .into_iter()
                            .flatten()
                            .map(|&provider| rules.providers[provider].id.as_str())
                            .collect();
                        json!({"address": address, "count": count, "ranges": providers})
                    })
                    .collect();
                let mut routes: Vec<Value> = host
                    .routes
                    .iter()
                    .map(|((method, template), route)| {
                        let style = route
                            .styles
                            .iter()
                            .max_by_key(|(_, count)| **count)
                            .map_or("other", |(style, _)| *style);
                        json!({
                            "method": method, "template": template, "count": route.count,
                            "api_style": style, "statuses": route.statuses,
                            "mime_types": route.mime_types, "query_keys": route.query_keys,
                            "matched_paths": route.matched,
                            "first": route.first.as_ref().map(Place::json),
                        })
                    })
                    .collect();
                routes.sort_by(|a, b| b["count"].as_u64().cmp(&a["count"].as_u64()).then(a["template"].as_str().cmp(&b["template"].as_str())));
                let mut prefixes: Vec<(&String, &u64)> = host.static_prefixes.iter().collect();
                prefixes.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
                let styles: BTreeMap<&str, u64> = routes.iter().fold(BTreeMap::new(), |mut out, route| {
                    *out.entry(route["api_style"].as_str().unwrap_or("other")).or_default() += route["count"].as_u64().unwrap_or(0);
                    out
                });
                json!({
                    "host": name, "site": request_index::site(name), "party": party(name),
                    "document": host.document,
                    "rows": host.rows.len(), "entries": host.entries,
                    "role": role(host, &styles, party(name)),
                    "methods": host.methods, "statuses": host.statuses, "types": host.types,
                    "mime_types": host.mime_types, "protocols": host.protocols,
                    "addresses": addresses,
                    "entries_with_response_headers": host.with_response_headers,
                    "technologies": by_host.get(name.as_str()).cloned().unwrap_or_default(),
                    "api_styles": styles,
                    "cors": {"exposed": host.cors_exposed, "allowed": host.cors_allowed, "requested": host.cors_requested},
                    "routes": routes,
                    "static": {"count": host.static_count, "prefixes": prefixes.iter().map(|(prefix, count)| json!({"prefix": prefix, "count": count})).collect::<Vec<_>>()},
                })
            })
            .collect();
        hosts.sort_by(|a, b| {
            let first = |value: &Value| value["party"] != "first_party";
            first(a)
                .cmp(&first(b))
                .then(b["entries"].as_u64().cmp(&a["entries"].as_u64()))
                .then(a["host"].as_str().cmp(&b["host"].as_str()))
        });
        // Hosts named in a header are all listed; a URL in a body only when a
        // signal matched it or it is on the first party's site, since bundles
        // name many hosts no backend uses.
        let matched: BTreeSet<&str> = technologies
            .iter()
            .flat_map(|technology| technology["signals"].as_array().into_iter().flatten())
            .flat_map(|signal| signal["hosts"].as_array().into_iter().flatten())
            .filter(|host| host["declared"] == true)
            .filter_map(|host| host["host"].as_str())
            .collect();
        let declared_hosts: Vec<Value> = self
            .declared
            .iter()
            .filter(|(host, declared)| {
                matched.contains(host.as_str())
                    || party(host) == "first_party"
                    || declared.sources.iter().any(|source| !matches!(source.as_str(), "script" | "page" | "json"))
            })
            .map(|(host, declared)| {
                json!({
                    "host": host, "party": party(host), "wildcard": declared.wildcard,
                    "contacted": self.hosts.contains_key(host),
                    "sources": declared.sources, "count": declared.count,
                    "technologies": technologies.iter()
                        .filter(|technology| technology["signals"].as_array().into_iter().flatten()
                            .flat_map(|signal| signal["hosts"].as_array().into_iter().flatten())
                            .any(|entry| entry["declared"] == true && entry["host"] == host.as_str()))
                        .filter_map(|technology| technology["id"].as_str())
                        .collect::<Vec<_>>(),
                    "first": declared.first.json(),
                })
            })
            .collect();
        let coverage = &self.coverage;
        let complete = index["complete"] == true;
        json!({
            "format": FORMAT,
            "mode": "offline-passive",
            "network_requests": 0,
            "rule_set": {
                "format": RULES_FORMAT, "reviewed": rules.reviewed, "sha256": rules.digest,
                "technologies": rules.technologies.len(), "signals": rules.signals.len(),
                "ranges": {"format": RANGES_FORMAT, "retrieved": rules.ranges_retrieved, "sha256": rules.ranges_digest,
                    "providers": rules.providers.iter().map(|provider| json!({"id": provider.id, "name": provider.name, "prefixes": provider.prefixes.len()})).collect::<Vec<_>>()},
            },
            "first_party": {
                "sites": sites,
                "from_documents": self.hosts.values().any(|host| host.document),
            },
            "technologies": technologies,
            "hosts": hosts,
            "declared_hosts": declared_hosts,
            "coverage": {
                "complete": complete,
                "index": index,
                "rows": coverage.rows, "entries": coverage.entries, "unlinked_entries": coverage.unlinked,
                "entries_with_response_headers": coverage.response_headers,
                "entries_without_response_headers": coverage.no_response_headers,
                "entries_with_urls": coverage.paths_known,
                "credential_values_dropped": coverage.withheld_values,
                "response_bodies_read": coverage.bodies_read,
                "response_bodies_binary": coverage.bodies_binary,
                "response_bodies_not_captured": coverage.bodies_absent,
                "request_bodies_read": coverage.request_bodies_read,
                "captures_refused": coverage.captures_refused,
                "declarations": coverage.declarations,
                "internal_entries": coverage.internal,
                "scripts_read": coverage.scripts_read,
                "scripts_unreadable": coverage.scripts_unreadable,
                "shields_blocked_entries": coverage.shields_blocked,
                "shields_replaced_entries": coverage.shields_replaced,
                "shields_scripts_left_out": coverage.shields_scripts,
                "service_worker_entries": coverage.worker_answers,
                "page_refused_entries": coverage.page_refused,
                "preflight_entries": coverage.preflights,
            },
            "limitations": [
                "Every finding is a guess from what the front end received: a header, cookie name, host, path or body shape can be set by any server, removed by a proxy, or come from a CDN in front of a different origin. Confidence adds the reviewed weights of distinct signals and is not a probability.",
                "Only captured traffic is read. A Metadata-only session has hosts but no paths, headers, remote addresses or bodies, and a response the HTTP cache answered may carry no network headers.",
                "What a service worker answered is not read as the server's response: the worker may have made it or kept it from another time. What the worker fetched itself, and what the server said to a request that asked both, is read.",
                "Credential header values and cookie values are never read; cookies are matched by name only. A captured token is returned only when it is a short plain token; whole header values are not returned.",
                "Remote address attribution uses the provider ranges retrieved on the date given; ranges change, and an address outside them is not evidence of another provider.",
                "Scripts Brave Shields ran in the page are not read. A request Shields refused stays, since the page made it; a stand-in Shields answered with is not read as the server's response.",
                "First party means the approximate site (no public suffix list) of the session's top-level documents.",
            ],
        })
    }
}

/// The most confidence declared evidence alone supports: a policy or a URL in
/// a bundle says what the site may use, not what it used.
pub(super) const DECLARED_CONFIDENCE: u32 = 40;

/// Categories that describe how something is served rather than a service a
/// site chooses to call.
fn infrastructure(category: &str) -> bool {
    matches!(
        category,
        "hosting" | "cdn" | "proxy" | "web_server" | "language" | "framework" | "frontend"
    )
}

fn scope_rank(scope: &str) -> u8 {
    match scope {
        "site" => 0,
        "service" => 1,
        "vendor" => 2,
        _ => 3,
    }
}

/// What a host does for the page, from its traffic.
fn role(host: &Host, styles: &BTreeMap<&str, u64>, party: &str) -> &'static str {
    let api: u64 = styles
        .iter()
        .filter(|(style, _)| !matches!(**style, "document" | "other"))
        .map(|(_, count)| count)
        .sum();
    if host.document {
        "document"
    } else if api > 0 && api * 2 >= host.entries {
        if party == "first_party" {
            "api"
        } else {
            "third_party_api"
        }
    } else if host.static_count > 0 && host.static_count * 2 >= host.entries {
        "static"
    } else if party == "first_party" {
        "first_party"
    } else {
        "third_party"
    }
}
