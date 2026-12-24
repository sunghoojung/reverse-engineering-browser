//! A map made of the maps of its parts. A part is a few neighbouring Traffic
//! rows, or one script, and most of a session stays as it is while the session
//! grows: a later map takes the parts that are the same and reads the rest.
use super::{Coverage, Declared, Finding, Hits, Host, Map, Route};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

/// Rows of one part: how many are read again when one of them changes.
pub(crate) const ROWS: i64 = 32;
/// A part is given up after this many maps without it, so that callers with
/// different selections do not take each other's.
const UNUSED: u64 = 8;

/// What a part was made of. Two parts with one key are the same.
pub(crate) type Key = [u8; 32];

pub(crate) fn key<'a>(kind: &str, of: impl IntoIterator<Item = &'a [u8]>) -> Key {
    let mut digest = Sha256::new_with_prefix(kind);
    for bytes in of {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    digest.finalize().into()
}

/// The parts of recent maps. They hold what a map says, never a row, a body or
/// a script, so a long session's take little.
#[derive(Default)]
pub(crate) struct Parts(Mutex<State>);

#[derive(Default)]
struct State {
    maps: u64,
    kept: HashMap<Key, (u64, Arc<Map>)>,
}

impl Parts {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.state().kept.is_empty()
    }

    /// Begins a map and forgets the parts no recent one had.
    pub(crate) fn begin(&self) {
        let mut state = self.state();
        state.maps += 1;
        let oldest = state.maps.saturating_sub(UNUSED);
        state.kept.retain(|_, (used, _)| *used >= oldest);
    }

    /// The part with this key, if a recent map had it.
    pub(crate) fn kept(&self, key: &Key) -> Option<Arc<Map>> {
        let mut state = self.state();
        let now = state.maps;
        let (used, part) = state.kept.get_mut(key)?;
        *used = now;
        Some(part.clone())
    }

    /// Keeps a part if it is `done`: one with an artifact that has not arrived
    /// is made again by the next map.
    pub(crate) fn keep(&self, key: Key, map: Map, done: bool) -> Arc<Map> {
        let map = Arc::new(map);
        if done {
            let mut state = self.state();
            let now = state.maps;
            state.kept.insert(key, (now, map.clone()));
        }
        map
    }
}

fn add(counts: &mut BTreeMap<String, u64>, later: &BTreeMap<String, u64>) {
    for (name, count) in later {
        *counts.entry(name.clone()).or_default() += count;
    }
}

/// `append` on each of these: what one walk would have gathered that read
/// `later` after what is here. Every field is named, so that a new one cannot
/// be forgotten.
impl Map {
    pub(crate) fn append(&mut self, later: &Self) {
        let Self {
            coverage,
            hosts,
            findings,
            providers,
            declared,
            declared_request_headers,
            declared_response_headers,
        } = later;
        self.coverage.append(coverage);
        for (name, host) in hosts {
            self.hosts.entry(name.clone()).or_default().append(host);
        }
        for (technology, finding) in findings {
            self.findings
                .entry(*technology)
                .or_default()
                .append(finding);
        }
        for (address, ranges) in providers {
            // What an address belongs to is the same in every part.
            if !self.providers.contains_key(address) {
                self.providers.insert(*address, ranges.clone());
            }
        }
        for (host, found) in declared {
            match self.declared.get_mut(host) {
                Some(here) => here.append(found),
                None => {
                    self.declared.insert(host.clone(), found.clone());
                }
            }
        }
        for (here, later) in [
            (&mut self.declared_request_headers, declared_request_headers),
            (
                &mut self.declared_response_headers,
                declared_response_headers,
            ),
        ] {
            for (name, first) in later {
                here.entry(name.clone()).or_insert_with(|| first.clone());
            }
        }
    }
}

impl Finding {
    fn append(&mut self, later: &Self) {
        let Self { signals, captures } = later;
        for (signal, hosts) in signals {
            let here = self.signals.entry(*signal).or_default();
            for (host, hits) in hosts {
                here.entry(host.clone()).or_default().append(hits);
            }
        }
        for (name, tokens) in captures {
            add(self.captures.entry(name.clone()).or_default(), tokens);
        }
    }
}

impl Hits {
    fn append(&mut self, later: &Self) {
        let Self { count, first, last } = later;
        self.count += count;
        if self.first.is_none() {
            self.first.clone_from(first);
            self.last.clone_from(last);
        } else if let Some(last) = last.as_ref().or(first.as_ref()) {
            self.last = Some(last.clone());
        }
    }
}

impl Route {
    fn append(&mut self, later: &Self) {
        let Self {
            count,
            statuses,
            mime_types,
            styles,
            query_keys,
            matched,
            first,
        } = later;
        self.count += count;
        add(&mut self.statuses, statuses);
        add(&mut self.mime_types, mime_types);
        for (style, count) in styles {
            *self.styles.entry(style).or_default() += count;
        }
        self.query_keys.extend(query_keys.iter().cloned());
        self.matched.extend(matched.iter().cloned());
        if self.first.is_none() {
            self.first.clone_from(first);
        }
    }
}

impl Host {
    fn append(&mut self, later: &Self) {
        let Self {
            rows,
            entries,
            document,
            methods,
            statuses,
            types,
            mime_types,
            protocols,
            addresses,
            with_response_headers,
            static_prefixes,
            static_count,
            routes,
            cors_exposed,
            cors_allowed,
            cors_requested,
        } = later;
        self.rows.extend(rows.iter().cloned());
        self.entries += entries;
        self.document |= document;
        add(&mut self.methods, methods);
        add(&mut self.statuses, statuses);
        add(&mut self.types, types);
        add(&mut self.mime_types, mime_types);
        add(&mut self.protocols, protocols);
        add(&mut self.addresses, addresses);
        self.with_response_headers += with_response_headers;
        add(&mut self.static_prefixes, static_prefixes);
        self.static_count += static_count;
        for (name, route) in routes {
            self.routes.entry(name.clone()).or_default().append(route);
        }
        self.cors_exposed.extend(cors_exposed.iter().cloned());
        self.cors_allowed.extend(cors_allowed.iter().cloned());
        self.cors_requested.extend(cors_requested.iter().cloned());
    }
}

impl Declared {
    fn append(&mut self, later: &Self) {
        let Self {
            sources,
            wildcard,
            count,
            first: _,
        } = later;
        self.sources.extend(sources.iter().cloned());
        self.wildcard |= wildcard;
        self.count += count;
    }
}

impl Coverage {
    fn append(&mut self, later: &Self) {
        let Self {
            rows,
            entries,
            unlinked,
            response_headers,
            no_response_headers,
            withheld_values,
            bodies_read,
            bodies_binary,
            bodies_absent,
            request_bodies_read,
            paths_known,
            captures_refused,
            declarations,
            internal,
            scripts_read,
            scripts_unreadable,
            shields_blocked,
            shields_replaced,
            shields_scripts,
            worker_answers,
            page_refused,
            preflights,
        } = later;
        for (here, later) in [
            (&mut self.rows, rows),
            (&mut self.entries, entries),
            (&mut self.unlinked, unlinked),
            (&mut self.response_headers, response_headers),
            (&mut self.no_response_headers, no_response_headers),
            (&mut self.withheld_values, withheld_values),
            (&mut self.bodies_read, bodies_read),
            (&mut self.bodies_binary, bodies_binary),
            (&mut self.bodies_absent, bodies_absent),
            (&mut self.request_bodies_read, request_bodies_read),
            (&mut self.paths_known, paths_known),
            (&mut self.captures_refused, captures_refused),
            (&mut self.declarations, declarations),
            (&mut self.internal, internal),
            (&mut self.scripts_read, scripts_read),
            (&mut self.scripts_unreadable, scripts_unreadable),
            (&mut self.shields_blocked, shields_blocked),
            (&mut self.shields_replaced, shields_replaced),
            (&mut self.shields_scripts, shields_scripts),
            (&mut self.worker_answers, worker_answers),
            (&mut self.page_refused, page_refused),
            (&mut self.preflights, preflights),
        ] {
            *here += later;
        }
    }
}
