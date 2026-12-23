//! `get_cookie_provenance`: everything that touched one cookie name in a
//! session, folded from its `script_cookie` and `cookie_list` records in
//! store order, with each distinct script position's stack resolved once.
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde_json::{Value, json};

use super::script::{decode_script, describe_script, names_match};
use super::{Cookie, List, decode_list, describe_cookie, names_list, read_lists};
use crate::evidence;
use crate::request_headers::{Credentials, Drops};
use crate::request_stack;

/// A renderer's script identities from the request index, and whether an
/// identity absent from them is absent from the store.
pub(super) type IndexedIdentities = (
    HashMap<request_stack::IdentityKey, request_stack::Identity>,
    bool,
);

/// The manifest records of artifact IDs, keyed by ID and absent when the
/// manifest has none; `Err` when it could not be read in time.
pub(super) type ArtifactLookup<'a> = dyn Fn(&[&str]) -> Result<HashMap<String, Value>, ()> + 'a;

/// List records resolved together: the manifest is caught up once per batch
/// and their distinct contents are read in parallel. Every list is read; the
/// batch only bounds the records held between reads.
const LIST_BATCH: usize = 1024;

/// One distinct script position and every call at it, which share one
/// resolved stack.
struct Position {
    event: Value,
    scope: request_stack::Scope,
    frame: [u8; 16],
    stack: Option<[u8; 32]>,
    calls: Vec<usize>,
}

/// The requests of a session whose cookie lists are not all recorded.
#[derive(Clone, Copy, Default)]
pub struct RequestsWithoutLists {
    /// Those that were sent and have no record of a list.
    pub lost: u64,
    /// Those that have not ended, so that a list may still come.
    pub open: u64,
}

/// Everything that touched cookie `name` in `session_id`, folded from the
/// session's `script_cookie` and `cookie_list` records in store order. No
/// window bounds it: the request index locates every one, each distinct list
/// is read once and keeps only this name's cookies, and each distinct script
/// position is resolved once in `finish`.
pub struct Provenance<'a> {
    root: &'a Path,
    session: &'a str,
    name: &'a str,
    credentials: Credentials,
    lookup: &'a ArtifactLookup<'a>,
    set_by: Vec<Value>,
    sent_with: Vec<Value>,
    scripts: Vec<Value>,
    malformed: Vec<Value>,
    /// This name's cookies in each distinct list read, None when it could not be.
    lists: HashMap<String, Option<Vec<Cookie>>>,
    /// Lists whose manifest record could not be read in time.
    unread: BTreeSet<String>,
    /// List records that say their list was not kept, and those that are no
    /// valid record.
    lists_refused: u64,
    lists_malformed: u64,
    /// Lists that came for a request the capture no longer followed: the
    /// newest count of each process, since a record carries the count so far.
    lists_unattributed: HashMap<u64, u64>,
    /// List records folded since the last batch was resolved, in store order.
    pending: Vec<(Value, List)>,
    positions: HashMap<(u64, request_stack::Scope, [u8; 16], [u8; 32]), Position>,
    // document.cookie reads that returned the jar without naming each cookie
    // in it: they may include this name, so `script` is then not complete.
    whole_jar_reads: u64,
    unrecorded_reads: u64,
    unrecorded_names: u64,
    // cookieStore.get or getAll with no name reads every cookie it can.
    unnamed_store_reads: u64,
}

impl<'a> Provenance<'a> {
    pub fn new(
        root: &'a Path,
        session: &'a str,
        name: &'a str,
        credentials: Credentials,
        lookup: &'a ArtifactLookup<'a>,
    ) -> Self {
        Self {
            root,
            session,
            name,
            credentials,
            lookup,
            set_by: Vec::new(),
            sent_with: Vec::new(),
            scripts: Vec::new(),
            malformed: Vec::new(),
            lists: HashMap::new(),
            unread: BTreeSet::new(),
            lists_refused: 0,
            lists_malformed: 0,
            lists_unattributed: HashMap::new(),
            pending: Vec::new(),
            positions: HashMap::new(),
            whole_jar_reads: 0,
            unrecorded_reads: 0,
            unrecorded_names: 0,
            unnamed_store_reads: 0,
        }
    }

    /// Folds one record; anything but this session's cookie records is ignored.
    pub fn record(&mut self, event: &Value) {
        if event["session_id"] != self.session || event["category"] != "network" {
            return;
        }
        match event["type"].as_str() {
            Some("script_cookie") => self.script(event),
            Some("cookie_list") => self.list(event),
            _ => {}
        }
    }

    fn script(&mut self, event: &Value) {
        let Some(script) = decode_script(event) else {
            self.malformed.push(event["sequence_number"].clone());
            return;
        };
        if script.read_record {
            if script.flags & 16 == 0 {
                self.whole_jar_reads += u64::from(script.count);
            } else if script.unrecorded_names != 0 {
                self.unrecorded_reads += u64::from(script.count);
                self.unrecorded_names += u64::from(script.unrecorded_names);
            }
            return;
        }
        if matches!(script.api, 4 | 5) && script.name_length == 0 {
            self.unnamed_store_reads += u64::from(script.count);
        }
        if !names_match(&script, self.name.as_bytes()) {
            return;
        }
        if let (true, Some(scope)) = (script.flags & 2 != 0, script.scope) {
            let process = event["process_id"].as_u64().unwrap_or(0);
            let call = self.scripts.len();
            self.positions
                .entry((process, scope, script.frame, script.stack))
                .or_insert_with(|| Position {
                    event: event.clone(),
                    scope,
                    frame: script.frame,
                    stack: (script.flags & 4 != 0).then_some(script.stack),
                    calls: Vec::new(),
                })
                .calls
                .push(call);
        }
        self.scripts.push(describe_script(event, &script));
    }

    fn list(&mut self, event: &Value) {
        let Some(list) = decode_list(event) else {
            self.malformed.push(event["sequence_number"].clone());
            self.lists_malformed += 1;
            return;
        };
        let unattributed = self
            .lists_unattributed
            .entry(event["process_id"].as_u64().unwrap_or(0))
            .or_default();
        *unattributed = (*unattributed).max(u64::from(list.unattributed));
        self.lists_refused += u64::from(list.state >= 4);
        if !matches!(list.state, 1 | 2) || event["request_id"].as_str().unwrap_or("0") == "0" {
            return;
        }
        self.pending.push((event.clone(), list));
        if self.pending.len() >= LIST_BATCH {
            self.resolve_pending();
        }
    }

    /// Reads the lists the pending records name for the first time, then
    /// adds this name's cookies of every pending record.
    fn resolve_pending(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        // A list's first record decides how it reads, as it would read alone.
        let mut first = HashMap::<&str, usize>::new();
        for (index, (event, _)) in pending.iter().enumerate() {
            let key = event["artifact_id"].as_str().unwrap_or("0");
            if !self.lists.contains_key(key) && !self.unread.contains(key) {
                first.entry(key).or_insert(index);
            }
        }
        if !first.is_empty() {
            let keys = first.keys().copied().collect::<Vec<_>>();
            match (self.lookup)(&keys) {
                Ok(found) => {
                    let jobs = keys
                        .iter()
                        .map(|key| {
                            let (event, list) = &pending[first[key]];
                            let artifact = found
                                .get(*key)
                                .filter(|artifact| names_list(event, list, artifact));
                            (list, artifact)
                        })
                        .collect::<Vec<_>>();
                    let read = read_lists(self.root, &jobs, self.name.as_bytes());
                    for (key, cookies) in keys.into_iter().zip(read) {
                        self.lists.insert(key.to_owned(), cookies);
                    }
                }
                Err(()) => self.unread.extend(keys.into_iter().map(str::to_owned)),
            }
        }
        for (event, list) in &pending {
            let key = event["artifact_id"].as_str().unwrap_or("0");
            let Some(Some(cookies)) = self.lists.get(key) else {
                continue;
            };
            for cookie in cookies {
                let mut item = describe_cookie(cookie, self.credentials);
                item["request_id"] = event["request_id"].clone();
                item["hop"] = json!(list.hop);
                item["sequence_number"] = event["sequence_number"].clone();
                item["monotonic_time_ns"] = event["monotonic_time_ns"].clone();
                if list.sent {
                    self.sent_with.push(item);
                } else {
                    self.set_by.push(item);
                }
            }
        }
    }

    /// The answer. Each distinct script position resolves through the index's
    /// script identities and the manifest records `select` returns for the
    /// stack and source digests they name, or None when it could not read them.
    pub fn finish(
        mut self,
        drops: &Drops,
        requests: RequestsWithoutLists,
        identities_of: &dyn Fn(u64) -> IndexedIdentities,
        select: &dyn Fn(&BTreeSet<String>) -> Option<Vec<Value>>,
    ) -> Value {
        self.resolve_pending();
        let mut stacks_unresolved = 0u64;
        if !self.positions.is_empty() {
            let mut identities = HashMap::new();
            for (process, ..) in self.positions.keys() {
                identities
                    .entry(*process)
                    .or_insert_with(|| identities_of(*process));
            }
            let wanted = identities
                .values()
                .flat_map(|(table, _)| table.values())
                .filter_map(|identity| identity.sha256)
                .chain(
                    self.positions
                        .values()
                        .filter_map(|position| position.stack),
                )
                .map(hex::encode)
                .collect::<BTreeSet<_>>();
            match select(&wanted) {
                Some(artifacts) => {
                    // A source several positions share is read once.
                    let sources = std::cell::RefCell::new(HashMap::<String, Vec<u8>>::new());
                    let read = |artifact: &Value, limit: usize| -> crate::error::Result<Vec<u8>> {
                        let key = artifact["sha256"].as_str().unwrap_or("").to_owned();
                        if let Some(bytes) = sources.borrow().get(&key) {
                            return Ok(bytes.clone());
                        }
                        let bytes = evidence::content(self.root, artifact, limit)?;
                        let mut kept = sources.borrow_mut();
                        if kept.values().map(Vec::len).sum::<usize>() + bytes.len()
                            <= 4 * request_stack::MAX_SOURCE
                        {
                            kept.insert(key, bytes.clone());
                        }
                        Ok(bytes)
                    };
                    for ((process, ..), position) in &self.positions {
                        let (table, exhaustive) = &identities[process];
                        let mut stack = request_stack::resolve_call(
                            &position.event,
                            position.scope,
                            &position.frame,
                            position.stack,
                            table,
                            &artifacts,
                            &read,
                        );
                        if !exhaustive {
                            request_stack::mark_identities_outside_scan(&mut stack);
                        }
                        for call in &position.calls {
                            self.scripts[*call]["stack"] = stack.clone();
                        }
                    }
                }
                None => {
                    stacks_unresolved = self
                        .positions
                        .values()
                        .map(|position| position.calls.len() as u64)
                        .sum();
                }
            }
        }
        let time = |item: &Value| {
            item["monotonic_time_ns"]
                .as_str()
                .and_then(|text| text.parse::<u64>().ok())
                .unwrap_or(0)
        };
        for items in [&mut self.set_by, &mut self.sent_with, &mut self.scripts] {
            items.sort_by_key(time);
        }
        // A full queue may have dropped a record that named this cookie: a gap
        // of any category of the session, since a renderer's gap takes the
        // category of the last record drained before it.
        let records_dropped = drops.between(0, None);
        let lists_without_request = self.lists_unattributed.values().sum::<u64>();
        let lists_unreadable = self.lists.values().filter(|list| list.is_none()).count();
        // A sent value equal to a script write's value names that write.
        let mut writes = HashMap::<&str, Vec<Value>>::new();
        for script in &self.scripts {
            if let Some(digest) = script["value_sha256"].as_str() {
                writes.entry(digest).or_default().push(json!({
                    "process_id": script["process_id"],
                    "sequence_number": script["sequence_number"],
                }));
            }
        }
        for item in &mut self.sent_with {
            let written = item["value_sha256"]
                .as_str()
                .and_then(|digest| writes.get(digest))
                .cloned()
                .unwrap_or_default();
            item["written_by_script"] = json!(written);
        }
        json!({
            "session_id": self.session,
            "name": self.name,
            "set_by": self.set_by,
            "script": self.scripts,
            "sent_with": self.sent_with,
            "lists_read": self.lists.len(),
            "lists_unread": self.unread.len(),
            "stacks_unresolved": stacks_unresolved,
            "read_coverage": {
                "complete": self.whole_jar_reads == 0
                    && self.unrecorded_reads == 0
                    && self.unnamed_store_reads == 0
                    && records_dropped == 0,
                "whole_jar_reads": self.whole_jar_reads,
                "reads_with_unrecorded_names": self.unrecorded_reads,
                "unrecorded_names": self.unrecorded_names,
                "unnamed_store_reads": self.unnamed_store_reads,
                "records_dropped": records_dropped,
            },
            // Any of these may have named this cookie.
            "list_coverage": {
                "complete": requests.lost == 0
                    && requests.open == 0
                    && self.lists_malformed == 0
                    && self.lists_refused == 0
                    && lists_without_request == 0
                    && lists_unreadable == 0
                    && self.unread.is_empty()
                    && records_dropped == 0,
                "requests_without_lists": requests.lost,
                "requests_in_progress": requests.open,
                "lists_not_captured": self.lists_refused,
                "lists_without_request": lists_without_request,
                "lists_malformed": self.lists_malformed,
                "lists_unreadable": lists_unreadable,
            },
            "malformed_records": self.malformed,
            "credential_values": self.credentials.name(),
        })
    }
}
