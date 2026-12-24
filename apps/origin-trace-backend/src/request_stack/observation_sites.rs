//! Observation sites on an event page: the frame each observation names,
//! resolved through a bounded number of source reads, and the sites kept
//! while their source has not landed, dropped when the event store or the
//! artifact manifest is replaced.
use super::{
    FRAME, Frame, Scope, ScriptScope, decode_indexed_identities,
    identity::IdentityKey,
    observation_site, payload,
    resolution::{frame_value, identity_key, load_sources},
};
use crate::{
    error::Result,
    evidence,
    request_index::{RequestIndex, SharedIndex},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

/// Distinct scripts one event page reads to resolve its sites. Each is one
/// source read and one walk over it for every site it holds, up to 16 MiB;
/// the number of sites in a script costs nothing more.
pub(super) const PAGE_SOURCES: usize = 4;

/// An observation's own frame before a read resolves it: its raw identity and
/// why this read did not. `eval` comes from the script identity, so it is
/// absent rather than guessed.
fn deferred_site(site: &[u8; FRAME], reason: &str) -> Value {
    let frame = Frame::read(site);
    let mut value = frame_value(
        0,
        &frame,
        false,
        (0, Scope::DOCUMENT),
        &HashMap::new(),
        &HashMap::new(),
    );
    if let Some(object) = value.as_object_mut() {
        object.remove("eval");
    }
    value["resolution"] = json!({"status": "deferred", "reason": reason});
    value
}

/// For one decoded observation record (types 40 to 45): its own frame (the
/// listener, the timer callback or the throw site) as `site`, raw until
/// `ObservationSites` resolves it and null when the record names none, and the
/// exact `get_request_stack` arguments that read its whole stack.
pub(crate) fn observation_reads(event: &Value) -> (Value, Value) {
    let kind = event["type"].as_str().unwrap_or("");
    let site = payload(event)
        .and_then(|payload| observation_site(kind, &payload))
        .map_or(Value::Null, |site| deferred_site(&site, "source_limit"));
    let sequence = event["sequence_number"].as_str().unwrap_or("0");
    let process = event["process_id"].as_u64().unwrap_or(0);
    let session = event["session_id"].as_str().unwrap_or("0");
    let read = (process != 0 && sequence != "0" && session != "0").then(
        || json!({"session_id": session, "process_id": process, "observation_sequence": sequence}),
    );
    (site, read.unwrap_or(Value::Null))
}

/// What one page's site resolution read. A page whose sites are all settled,
/// or pending with nothing they depend on changed, reads none of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SiteWork {
    /// Sources read and walked, one per script.
    pub source_walks: usize,
    /// Manifest lines parsed: only those appended since the last read.
    pub manifest_lines: usize,
    /// Renderers whose script identities were read from the request index.
    pub identity_reads: usize,
}

/// Which file kept answers were read from: its device and inode, a digest of
/// its first bytes and a digest of the bytes before its length then, as the
/// request index anchors its folded offset. A file replaced under the same
/// name, or rewritten in place with the same beginning, is told from one that
/// only grew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileMark {
    device: u64,
    inode: u64,
    length: u64,
    head: usize,
    head_digest: [u8; 32],
    tail: usize,
    tail_digest: [u8; 32],
}

pub(super) const MARK_HEAD: usize = 4096;

impl FileMark {
    /// The file now, and whether it is the same file as `before`, grown or not.
    pub(super) fn read(
        path: &Path,
        before: Option<&FileMark>,
    ) -> std::io::Result<(FileMark, bool)> {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Seek, SeekFrom};
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let digest = |bytes: &[u8]| -> [u8; 32] { Sha256::digest(bytes).into() };
        let mut file = match evidence::regular_file(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let empty = FileMark {
                    device: 0,
                    inode: 0,
                    length: 0,
                    head: 0,
                    head_digest: digest(&[]),
                    tail: 0,
                    tail_digest: digest(&[]),
                };
                let same = before.is_none_or(|before| before.length == 0);
                return Ok((empty, same));
            }
            Err(error) => return Err(error),
        };
        let metadata = file.metadata()?;
        #[cfg(unix)]
        let (device, inode) = (metadata.dev(), metadata.ino());
        #[cfg(not(unix))]
        let (device, inode) = (0, 0);
        let length = metadata.len();
        let mut range = |at: u64, count: usize| -> std::io::Result<Vec<u8>> {
            let mut bytes = vec![0u8; count];
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut bytes)?;
            Ok(bytes)
        };
        let head = range(0, length.min(MARK_HEAD as u64) as usize)?;
        let tail_count = length.min(MARK_HEAD as u64) as usize;
        let tail = range(length - tail_count as u64, tail_count)?;
        let same = match before {
            None => true,
            // Nothing was read from an empty file, so any file now is it grown.
            Some(before) if before.length == 0 => true,
            Some(before) => {
                before.device == device
                    && before.inode == inode
                    && before.length <= length
                    && before.head <= head.len()
                    && digest(&head[..before.head]) == before.head_digest
                    && digest(&range(before.length - before.tail as u64, before.tail)?)
                        == before.tail_digest
            }
        };
        let mark = FileMark {
            device,
            inode,
            length,
            head: head.len(),
            head_digest: digest(&head),
            tail: tail.len(),
            tail_digest: digest(&tail),
        };
        Ok((mark, same))
    }
}

/// The artifact manifest's identity for a page's tag: the file, its length
/// and both anchors, so a manifest replaced by one of the same length is a
/// different tag.
pub fn manifest_tag(artifacts_root: &Path) -> String {
    match FileMark::read(&artifacts_root.join("manifest.jsonl"), None) {
        Ok((mark, _)) => format!(
            "{}-{}-{}-{}-{}",
            mark.device,
            mark.inode,
            mark.length,
            hex::encode(&mark.head_digest[..8]),
            hex::encode(&mark.tail_digest[..8])
        ),
        Err(error) => format!("unreadable-{:?}", error.kind()),
    }
}

/// What a pending site depends on, as it was when the site was read: the
/// manifest bytes parsed and the request index's epoch and folded offset.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    manifest: u64,
    index: Option<(String, u64)>,
}

pub(super) struct Kept {
    pub(super) site: Value,
    /// None once settled; else the state a re-read waits for a change from.
    pending: Option<Stamp>,
}

/// The manifest's JavaScript and Wasm artifacts by session, kind and digest,
/// newest last as `newest` reads them, built from the appended lines alone.
struct ManifestArtifact {
    id: String,
    url: Value,
    size: u64,
    path: String,
}

#[derive(Default)]
pub(super) struct ManifestDigests {
    mark: Option<FileMark>,
    offset: u64,
    ids: std::collections::HashSet<String>,
    newest: HashMap<(String, String, String), ManifestArtifact>,
}

impl ManifestDigests {
    fn apply(&mut self, records: Vec<Value>) -> Result<()> {
        for record in records {
            let id = record["artifact_id"].as_str().unwrap_or("").to_owned();
            if !self.ids.insert(id.clone()) {
                return Err(crate::error::Error::new(
                    500,
                    "The artifact manifest contains a duplicate artifact ID",
                ));
            }
            let kind = record["kind"].as_str().unwrap_or("");
            if !matches!(kind, "javascript" | "wasm") {
                continue;
            }
            self.newest.insert(
                (
                    record["session_id"].as_str().unwrap_or("").to_owned(),
                    kind.to_owned(),
                    record["sha256"].as_str().unwrap_or("").to_owned(),
                ),
                ManifestArtifact {
                    id,
                    url: record["url"].clone(),
                    size: record["byte_size"].as_u64().unwrap_or(0),
                    path: record["content_path"].as_str().unwrap_or("").to_owned(),
                },
            );
        }
        Ok(())
    }

    /// Applies the lines one read parsed from `from` to `offset`, unless
    /// another read already moved past `from`, and returns the offset the
    /// digests now cover.
    pub(super) fn take(
        &mut self,
        from: u64,
        records: Vec<Value>,
        offset: u64,
        mark: FileMark,
    ) -> Result<u64> {
        if from == 0 {
            *self = Self::default();
        }
        if self.offset == from {
            self.apply(records)?;
            self.offset = offset;
            self.mark = Some(mark);
        }
        Ok(self.offset)
    }

    fn artifact(&self, session: &str, kind: &str, sha: &str) -> Option<Value> {
        let found = self
            .newest
            .get(&(session.to_owned(), kind.to_owned(), sha.to_owned()))?;
        Some(
            json!({"artifact_id": found.id, "session_id": session, "kind": kind,
            "url": found.url, "sha256": sha, "byte_size": found.size, "content_path": found.path}),
        )
    }
}

fn files_moved() -> crate::error::Error {
    crate::error::Error::new(
        409,
        "The event store or artifact manifest was replaced while its sites were read",
    )
}

#[cfg(test)]
thread_local! {
    /// Runs once between a read's manifest read and its publish, as a second
    /// read interleaving there would.
    pub(super) static AFTER_MANIFEST_READ: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Observation sites resolved once and kept, as `InitiatorFrames` keeps
/// initiator frames. A settled site is a fact of retained bytes. A pending one
/// (its identity or source not seen yet) is kept with the manifest bytes its
/// lookups covered and the index position it was read at, and read again only
/// once either moved. The
/// manifest is read incrementally from where the last read stopped. All of it
/// belongs to one event store and one manifest: either not being the same
/// file grown drops everything, before any kept answer is used.
#[derive(Default)]
pub struct ObservationSites {
    store: Option<FileMark>,
    pub(super) kept: HashMap<String, Kept>,
    pub(super) manifest: ManifestDigests,
    generation: u64,
    /// Counts the times everything was dropped. A read that began before a
    /// drop publishes nothing and shows nothing it read.
    clears: u64,
}

struct Wanted {
    key: String,
    session: String,
    process: u32,
    frame: Frame,
    events: Vec<usize>,
}

impl ObservationSites {
    const KEPT: usize = 4096;

    /// Changes whenever a kept answer does, so a tag that covers it tells a
    /// page whose sites resolved since from one that did not.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Drops every kept answer, as clearing the capture drops the stores.
    pub fn clear(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            clears: self.clears + 1,
            ..Self::default()
        };
    }

    /// Decodes every observation of one page and resolves its sites, newest
    /// first when `newest_first` (a backward page). The lock is taken only to
    /// read and publish kept answers: identities, the manifest and sources
    /// are read without it. A failed identity or manifest read, or a store
    /// or manifest another read found replaced meanwhile, leaves each
    /// unsettled site raw with reason `site_read_failed`; it never costs the
    /// records themselves.
    pub fn annotate(
        sites: &std::sync::Mutex<ObservationSites>,
        store: &Path,
        artifacts_root: &Path,
        requests: &SharedIndex,
        events: &mut [Value],
        newest_first: bool,
    ) -> SiteWork {
        crate::debugger_observation::annotate(events);
        let mut work = SiteWork::default();
        if Self::resolve(
            sites,
            store,
            artifacts_root,
            requests,
            events,
            newest_first,
            &mut work,
        )
        .is_err()
        {
            for event in events.iter_mut() {
                // Indexing would add an empty observation to every other event.
                let resolution = event.pointer_mut("/debugger_observation/site/resolution");
                if let Some(resolution) = resolution
                    && resolution["status"] == "deferred"
                {
                    resolution["reason"] = json!("site_read_failed");
                }
            }
        }
        work
    }

    fn lock(sites: &std::sync::Mutex<ObservationSites>) -> std::sync::MutexGuard<'_, Self> {
        sites
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn resolve(
        sites: &std::sync::Mutex<ObservationSites>,
        store: &Path,
        artifacts_root: &Path,
        requests: &SharedIndex,
        events: &mut [Value],
        newest_first: bool,
        work: &mut SiteWork,
    ) -> Result<()> {
        let manifest_path = artifacts_root.join("manifest.jsonl");
        // The index's position without waiting for it: while it is busy a
        // pending site is served as it was and read again next time.
        let index_now = requests.now(RequestIndex::position).flatten();
        let order: Vec<usize> = if newest_first {
            (0..events.len()).rev().collect()
        } else {
            (0..events.len()).collect()
        };
        let mut wanted: Vec<Wanted> = Vec::new();
        let (manifest_mark, manifest_offset, clears) = {
            // Both files are checked before any kept answer is used: a site
            // is a fact of this event store and of these artifacts.
            let (store_before, manifest_before) = {
                let this = Self::lock(sites);
                (this.store.clone(), this.manifest.mark.clone())
            };
            let (mark, same) = FileMark::read(store, store_before.as_ref())?;
            let (manifest_mark, manifest_same) =
                FileMark::read(&manifest_path, manifest_before.as_ref())?;
            let manifest_length = manifest_mark.length;
            let mut this = Self::lock(sites);
            if !same || !manifest_same {
                // Not the store or the manifest these answers came from.
                this.clear();
            }
            this.store = Some(mark.clone());
            for at in order {
                let event = &mut events[at];
                if event["debugger_observation"]["site"].is_null() {
                    continue;
                }
                let kind = event["type"].as_str().unwrap_or("");
                let Some(site) =
                    payload(event).and_then(|payload| observation_site(kind, &payload))
                else {
                    continue;
                };
                let (session, process) = (
                    event["session_id"].as_str().unwrap_or("").to_owned(),
                    event["process_id"].as_u64().unwrap_or(0) as u32,
                );
                let key = format!("{session}:{process}:{}", hex::encode(site));
                let reusable = this.kept.get(&key).filter(|kept| match &kept.pending {
                    None => true,
                    Some(stamp) => {
                        stamp.manifest == manifest_length
                            && (index_now.is_none() || stamp.index == index_now)
                    }
                });
                if let Some(kept) = reusable {
                    event["debugger_observation"]["site"] = kept.site.clone();
                } else if let Some(same) = wanted.iter_mut().find(|w| w.key == key) {
                    same.events.push(at);
                } else {
                    wanted.push(Wanted {
                        key,
                        session,
                        process,
                        frame: Frame::read(&site),
                        events: vec![at],
                    });
                }
            }
            (manifest_mark, this.manifest.offset, this.clears)
        };
        if wanted.is_empty() {
            return Ok(());
        }
        // Identities once per renderer, from the request index alone: a
        // 64 MiB store scan per read is not paid for an identity the index
        // does not hold. Reading them refreshes the index.
        let mut identities = HashMap::new();
        let mut complete: HashMap<(String, u32), bool> = HashMap::new();
        for want in &wanted {
            let renderer = (want.session.clone(), want.process);
            if complete.contains_key(&renderer) {
                continue;
            }
            work.identity_reads += 1;
            let (indexed, exhaustive) =
                requests.with(|index| index.identities(&want.session, want.process))?;
            identities.extend(decode_indexed_identities(want.process, &indexed));
            complete.insert(renderer, exhaustive);
        }
        let index_read = requests.with(|index| index.position());
        // The manifest lines appended since the last read, read without the lock.
        let start = manifest_offset;
        // A manifest rewritten past its first bytes no longer has a line
        // boundary where the last read stopped: read it again from the start.
        let (from, records, offset) = match evidence::manifest_from(artifacts_root, start) {
            Ok((records, offset)) => (start, records, offset),
            Err(_) if start > 0 => {
                let (records, offset) = evidence::manifest_from(artifacts_root, 0)?;
                (0, records, offset)
            }
            Err(error) => return Err(error),
        };
        work.manifest_lines = records.len();
        // The lines parsed belong to the manifest whose kept answers were
        // used, and the mark kept for the next read anchors what was parsed.
        let (manifest_mark, still) = FileMark::read(&manifest_path, Some(&manifest_mark))?;
        if !still {
            return Err(files_moved());
        }
        // The scripts whose sources are read, in the page's order, at most
        // PAGE_SOURCES; a site of a later script stays raw with source_limit.
        let scope = |want: &Wanted| (want.process, Scope::DOCUMENT);
        let mut scripts: Vec<IdentityKey> = Vec::new();
        let mut limited = BTreeSet::new();
        for (at, want) in wanted.iter().enumerate() {
            let key = identity_key(scope(want), want.frame.script_id);
            let reads = identities.get(&key).is_some_and(|i| i.sha256.is_some());
            if !reads || scripts.contains(&key) {
                continue;
            }
            if scripts.len() == PAGE_SOURCES {
                limited.insert(at);
            } else {
                scripts.push(key);
            }
        }
        #[cfg(test)]
        if let Some(hook) = AFTER_MANIFEST_READ.with(|hook| hook.borrow_mut().take()) {
            hook();
        }
        let (artifacts, parsed_to): (Vec<Value>, u64) = {
            let mut this = Self::lock(sites);
            if this.clears != clears {
                return Err(files_moved());
            }
            let parsed_to = this.manifest.take(from, records, offset, manifest_mark)?;
            let sessions: BTreeSet<&str> =
                wanted.iter().map(|want| want.session.as_str()).collect();
            let mut found = Vec::new();
            for key in &scripts {
                let Some(identity) = identities.get(key) else {
                    continue;
                };
                let (kind, sha) = (
                    if identity.wasm { "wasm" } else { "javascript" },
                    identity.sha256.map(hex::encode).unwrap_or_default(),
                );
                for session in &sessions {
                    found.extend(this.manifest.artifact(session, kind, &sha));
                }
            }
            (found, parsed_to)
        };
        let walks = std::cell::Cell::new(0usize);
        let read = |artifact: &Value, limit: usize| -> Result<Vec<u8>> {
            walks.set(walks.get() + 1);
            evidence::content(artifacts_root, artifact, limit)
        };
        // One pass per session over every site's script: each source is read
        // and walked once, for all of its sites' offsets, as resolve() does for
        // the frames of one stack.
        // A pending outcome waits on what the shared digests parsed, which
        // another read may have left short of this read's own offset.
        let stamp = Stamp {
            manifest: parsed_to,
            index: index_read,
        };
        let mut results: Vec<(usize, Value, bool)> = Vec::new();
        let sessions: BTreeSet<String> = wanted.iter().map(|want| want.session.clone()).collect();
        for session in &sessions {
            let frames: Vec<(ScriptScope, &Frame)> = wanted
                .iter()
                .enumerate()
                .filter(|(at, want)| want.session == *session && !limited.contains(at))
                .map(|(_, want)| (scope(want), &want.frame))
                .collect();
            let sources = load_sources(frames.into_iter(), &identities, &artifacts, session, &read);
            for (at, want) in wanted.iter().enumerate() {
                if want.session != *session || limited.contains(&at) {
                    continue;
                }
                let mut site =
                    frame_value(0, &want.frame, false, scope(want), &sources, &identities);
                if site["resolution"]["reason"] == "script_identity_missing"
                    && !complete[&(want.session.clone(), want.process)]
                {
                    site["resolution"]["reason"] = json!("script_identity_outside_scan");
                }
                let pending = matches!(
                    site["resolution"]["reason"].as_str(),
                    Some(
                        "script_identity_missing"
                            | "script_identity_outside_scan"
                            | "source_artifact_missing"
                    )
                );
                results.push((at, site, pending));
            }
        }
        work.source_walks = walks.get();
        let mut this = Self::lock(sites);
        // Read from a store or manifest another read has since found
        // replaced: nothing of it is shown or kept.
        if this.clears != clears {
            return Err(files_moved());
        }
        for (at, site, pending) in results {
            let want = &wanted[at];
            for &event in &want.events {
                events[event]["debugger_observation"]["site"] = site.clone();
            }
            let changed = this
                .kept
                .get(&want.key)
                .is_none_or(|kept| kept.site != site);
            if this.kept.len() >= Self::KEPT && !this.kept.contains_key(&want.key) {
                this.kept.clear();
                this.generation += 1;
            }
            this.kept.insert(
                want.key.clone(),
                Kept {
                    site,
                    pending: pending.then(|| stamp.clone()),
                },
            );
            if changed {
                this.generation += 1;
            }
        }
        Ok(())
    }
}
