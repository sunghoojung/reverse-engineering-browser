//! The reviewed signature and IP range files: their on-disk shape and the
//! checks that compile them into `Rules`, and range lookups of an address.
use super::{On, Prefix, Provider, RANGES_FORMAT, RULES_FORMAT, Rules, Signal, Technology, Tier};
use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleFile {
    format: String,
    reviewed: String,
    categories: Vec<CategoryDef>,
    technologies: Vec<TechnologyDef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryDef {
    id: String,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TechnologyDef {
    id: String,
    name: String,
    category: String,
    #[serde(default)]
    references: Vec<String>,
    #[serde(default)]
    implies: Vec<String>,
    signals: Vec<SignalDef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignalDef {
    id: String,
    on: On,
    /// The header, cookie or query name, or a header-name prefix.
    #[serde(default)]
    name: Option<String>,
    /// A pattern over the value (headers), the name (cookies), the host,
    /// path, body or protocol.
    #[serde(default)]
    pattern: Option<String>,
    /// For body signals, a pattern the response MIME type must match.
    #[serde(default)]
    mime: Option<String>,
    /// For remote address signals, a provider of the ranges file.
    #[serde(default)]
    ranges: Option<String>,
    #[serde(default)]
    capture: Option<CaptureDef>,
    weight: u8,
    tier: Tier,
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureDef {
    /// What the token is, such as `edge_region` or `version`.
    name: String,
    group: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RangeFile {
    format: String,
    retrieved: String,
    providers: Vec<ProviderDef>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderDef {
    id: String,
    name: String,
    sources: Vec<String>,
    prefixes: Vec<String>,
}

pub(super) fn parse_prefix(text: &str) -> std::result::Result<Prefix, String> {
    let (address, bits) = text
        .split_once('/')
        .ok_or_else(|| format!("prefix {text} has no length"))?;
    let network: IpAddr = address
        .parse()
        .map_err(|_| format!("prefix {text} has no address"))?;
    let bits: u8 = bits
        .parse()
        .map_err(|_| format!("prefix {text} has no length"))?;
    let max = if network.is_ipv4() { 32 } else { 128 };
    if bits > max || masked(network, bits) != network {
        return Err(format!("prefix {text} is not a network"));
    }
    Ok(Prefix { network, bits })
}

fn masked(address: IpAddr, bits: u8) -> IpAddr {
    match address {
        IpAddr::V4(v4) => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            IpAddr::V4((u32::from(v4) & mask).into())
        }
        IpAddr::V6(v6) => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            IpAddr::V6((u128::from(v6) & mask).into())
        }
    }
}

/// The providers whose published ranges hold `address`.
pub(super) fn providers_of(rules: &Rules, address: IpAddr) -> Vec<usize> {
    rules
        .providers
        .iter()
        .enumerate()
        .filter(|(_, provider)| {
            provider
                .prefixes
                .iter()
                .any(|prefix| contains(prefix, address))
        })
        .map(|(index, _)| index)
        .collect()
}

fn contains(prefix: &Prefix, address: IpAddr) -> bool {
    prefix.network.is_ipv4() == address.is_ipv4() && masked(address, prefix.bits) == prefix.network
}

/// Checks and compiles the two embedded files. Every reference must resolve
/// and every pattern compile, so a review mistake fails the build's tests
/// rather than a reader's request.
pub(super) fn compile(signatures: &str, ranges: &str) -> std::result::Result<Rules, String> {
    let file: RuleFile = serde_json::from_str(signatures).map_err(|error| error.to_string())?;
    if file.format != RULES_FORMAT {
        return Err(format!("signature format {}", file.format));
    }
    let range_file: RangeFile = serde_json::from_str(ranges).map_err(|error| error.to_string())?;
    if range_file.format != RANGES_FORMAT {
        return Err(format!("range format {}", range_file.format));
    }
    let mut providers = Vec::new();
    for provider in &range_file.providers {
        if providers
            .iter()
            .any(|known: &Provider| known.id == provider.id)
            || provider.sources.is_empty()
        {
            return Err(format!("provider {}", provider.id));
        }
        providers.push(Provider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            prefixes: provider
                .prefixes
                .iter()
                .map(|prefix| parse_prefix(prefix))
                .collect::<std::result::Result<_, _>>()?,
        });
    }
    let mut categories = Vec::new();
    for category in &file.categories {
        if categories.iter().any(|(id, _)| *id == category.id) {
            return Err(format!("category {} repeats", category.id));
        }
        categories.push((category.id.clone(), category.label.clone()));
    }
    let index: HashMap<&str, usize> = file
        .technologies
        .iter()
        .enumerate()
        .map(|(position, technology)| (technology.id.as_str(), position))
        .collect();
    if index.len() != file.technologies.len() {
        return Err("a technology id repeats".into());
    }
    let mut technologies = Vec::new();
    let mut signals: Vec<Signal> = Vec::new();
    for (position, technology) in file.technologies.iter().enumerate() {
        if !categories.iter().any(|(id, _)| *id == technology.category) {
            return Err(format!("{} has no category", technology.id));
        }
        let implies = technology
            .implies
            .iter()
            .map(|id| {
                index
                    .get(id.as_str())
                    .copied()
                    .filter(|implied| *implied != position)
                    .ok_or_else(|| format!("{} implies unknown {id}", technology.id))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if technology.signals.is_empty() && technology.implies.is_empty() {
            // A technology only ever implied still names no signal of its own.
        }
        technologies.push(Technology {
            id: technology.id.clone(),
            name: technology.name.clone(),
            category: technology.category.clone(),
            references: technology.references.clone(),
            implies,
        });
        for signal in &technology.signals {
            let id = format!("{}.{}", technology.id, signal.id);
            if signals.iter().any(|known| known.id == id) {
                return Err(format!("signal {id} repeats"));
            }
            if signal.weight == 0 || signal.weight > 100 || signal.description.is_empty() {
                return Err(format!("signal {id} weight or description"));
            }
            let named = matches!(
                signal.on,
                On::ResponseHeader
                    | On::ResponseHeaderPrefix
                    | On::RequestHeader
                    | On::RequestHeaderPrefix
                    | On::QueryKey
            );
            if named != signal.name.is_some() {
                return Err(format!("signal {id} name"));
            }
            if let Some(name) = &signal.name
                && (name.is_empty() || *name != name.to_ascii_lowercase())
            {
                return Err(format!("signal {id} name is not lowercase"));
            }
            let needs_pattern = matches!(
                signal.on,
                On::Cookie | On::Host | On::Path | On::Body | On::RequestBody | On::Protocol
            );
            if needs_pattern && signal.pattern.is_none() {
                return Err(format!("signal {id} needs a pattern"));
            }
            if signal.mime.is_some() && !signal.on.content() {
                return Err(format!("signal {id} mime"));
            }
            let ranges = match (signal.on, &signal.ranges) {
                (On::RemoteAddress, Some(provider)) => Some(
                    providers
                        .iter()
                        .position(|known| known.id == *provider)
                        .ok_or_else(|| format!("signal {id} ranges {provider}"))?,
                ),
                (On::RemoteAddress, None) => return Err(format!("signal {id} needs ranges")),
                (_, Some(_)) => return Err(format!("signal {id} ranges")),
                (_, None) => None,
            };
            if signal.on == On::RemoteAddress && signal.pattern.is_some() {
                return Err(format!("signal {id} pattern"));
            }
            let compiled = |pattern: &Option<String>| {
                pattern
                    .as_deref()
                    .map(Regex::new)
                    .transpose()
                    .map_err(|error| format!("signal {id}: {error}"))
            };
            let pattern = compiled(&signal.pattern)?;
            let mime = compiled(&signal.mime)?;
            let capture = match &signal.capture {
                Some(capture) => {
                    let groups = pattern.as_ref().map_or(0, |pattern| pattern.captures_len());
                    if capture.group == 0 || capture.group >= groups || capture.name.is_empty() {
                        return Err(format!("signal {id} capture group"));
                    }
                    if signal.on == On::Cookie {
                        // A cookie name is matched, never returned.
                        return Err(format!("signal {id} captures a cookie name"));
                    }
                    Some((capture.name.clone(), capture.group))
                }
                None => None,
            };
            signals.push(Signal {
                id,
                technology: position,
                on: signal.on,
                name: signal.name.clone(),
                pattern,
                mime,
                ranges,
                capture,
                weight: signal.weight,
                tier: signal.tier,
                description: signal.description.clone(),
            });
        }
    }
    // An implication cycle would never settle.
    for start in 0..technologies.len() {
        let mut seen = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(at) = stack.pop() {
            for &next in &technologies[at].implies {
                if next == start {
                    return Err(format!("{} implies itself", technologies[start].id));
                }
                if seen.insert(next) {
                    stack.push(next);
                }
            }
        }
    }
    Ok(Rules {
        reviewed: file.reviewed,
        digest: hex::encode(Sha256::digest(signatures.as_bytes())),
        categories,
        technologies,
        signals,
        providers,
        ranges_retrieved: range_file.retrieved,
        ranges_digest: hex::encode(Sha256::digest(ranges.as_bytes())),
    })
}
