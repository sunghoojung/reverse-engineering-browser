//! Armed JavaScript dispatch sites that stayed quiet: an execution context
//! compiled a script that holds one, and has neither a dispatch record nor a
//! `compiled_before_arming` gap for it (protocol/native-js-dispatch-v1.md,
//! Quiet sites). This is what is known, not a loss: the site may simply not
//! have run. The sites and the compile records start with one configuration,
//! so a script compiled before it reached the process has no compile record
//! and names no context here; `without_compiled_script` is what is left of it.
//!
//! The armed sites are the launcher's own copy of the site file, beside the
//! event store. The same three facts feed the session summary, from the event
//! index, and the opcode workspace, from the events it reads.
use crate::{compiled_script, event_window::unsigned, evidence, vm_opcode::native_js};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::Read,
    path::Path,
};

/// The name the launcher gives its copy in the session folder.
pub(crate) const SITES_FILE: &str = "native-js-dispatch-sites.json";
/// The site file's size bound in the contract.
const SITES_BYTES: u64 = 128 * 1024;
const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

pub(crate) type Sha = [u8; 32];

pub(crate) struct Site {
    pub slot: usize,
    /// The key the browser matches: SHA-256 of the text as UTF-16LE.
    pub source_sha256: Sha,
    pub anchor: u32,
    /// The digests a `script_compiled` record of this text can carry: SHA-256
    /// of the UTF-8 bytes V8 saw.
    pub digests: BTreeSet<Sha>,
}

pub(crate) struct Armed {
    pub sites: Vec<Site>,
}

fn digest(value: &Value) -> Option<Sha> {
    hex::decode(value.as_str()?).ok()?.try_into().ok()
}

/// The stored bytes with this digest, if the artifact store holds them.
fn blob(artifacts: &Path, sha256: &Sha) -> Option<Vec<u8>> {
    let name = hex::encode(sha256);
    let mut file = evidence::regular_file(&artifacts.join(format!("blobs/{name}.bin"))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    (<Sha>::from(Sha256::digest(&bytes)) == *sha256).then_some(bytes)
}

/// The digests of the script a site names. The site file records the digest
/// of the artifact it came from, which is what V8 compiled unless that
/// artifact starts with a byte order mark: Blink strips the mark, so the
/// stored bytes are read for the digest without it.
fn compiled_digests(artifacts: &Path, artifact: Sha, source: Sha) -> BTreeSet<Sha> {
    let Some(bytes) = blob(artifacts, &artifact) else {
        return BTreeSet::from([artifact]);
    };
    // An artifact that is not the site's text says nothing about its compiles.
    if native_js::source_key(&bytes).is_none_or(|key| key.sha256 != source) {
        return BTreeSet::new();
    }
    let mut digests = BTreeSet::from([artifact]);
    if let Some(text) = bytes.strip_prefix(BOM) {
        digests.insert(Sha256::digest(text).into());
    }
    digests
}

impl Armed {
    /// The sites this session's launcher armed; none when there is no file.
    pub(crate) fn load(event_store: &Path, artifacts: &Path) -> Result<Option<Self>, String> {
        let path = event_store.with_file_name(SITES_FILE);
        let file = match evidence::regular_file(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let mut bytes = Vec::new();
        file.take(SITES_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > SITES_BYTES {
            return Err("it is larger than a site file can be".to_owned());
        }
        let document: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let rows = document["sites"]
            .as_array()
            .filter(|rows| rows.len() <= native_js::SITE_LIMIT)
            .ok_or("it has no list of sites")?;
        let mut digests = HashMap::<(Sha, Sha), BTreeSet<Sha>>::new();
        let sites = rows
            .iter()
            .enumerate()
            .map(|(slot, row)| {
                let source = digest(&row["source_sha256"])?;
                let artifact = digest(&row["artifact_sha256"])?;
                Some(Site {
                    slot,
                    source_sha256: source,
                    anchor: u32::try_from(row["anchor_offset"].as_u64()?).ok()?,
                    digests: digests
                        .entry((artifact, source))
                        .or_insert_with(|| compiled_digests(artifacts, artifact, source))
                        .clone(),
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("a site lacks a digest or an anchor")?;
        Ok(Some(Self { sites }))
    }

    /// Whether an armed site is in this script text.
    pub(crate) fn names(&self, text: &[u8]) -> bool {
        native_js::source_key(text).is_some_and(|key| {
            self.sites
                .iter()
                .any(|site| site.source_sha256 == key.sha256)
        })
    }

    pub(crate) fn wants(&self, digest: &Sha) -> bool {
        self.sites.iter().any(|site| site.digests.contains(digest))
    }
}

/// Where a script was compiled.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub session: u64,
    pub context: u64,
    pub process: u64,
    pub thread: u64,
    pub document: bool,
}

/// One stored record that bears on whether a site stayed quiet.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fact {
    /// A context compiled the JavaScript text with this digest.
    Compiled { digest: Sha, place: Place },
    /// A context recorded a dispatch of this text's site.
    Observed {
        session: u64,
        context: u64,
        source_sha256: Sha,
        anchor: u32,
    },
    /// A thread reported the site compiled before it was armed. The gap names
    /// no context: it stands for every context of the thread.
    Unarmed {
        session: u64,
        process: u64,
        thread: u64,
        slot: usize,
    },
}

pub(crate) fn fact(event: &Value) -> Option<Fact> {
    let number = |key: &str| unsigned(&event[key]);
    match event["type"].as_str()? {
        compiled_script::TYPE => {
            let record = compiled_script::decode(event)?;
            // Only a JavaScript compile that made a script can run.
            (record.outcome == 0 && record.kind != compiled_script::WASM_KIND).then_some(())?;
            Some(Fact::Compiled {
                digest: record.sha256,
                place: Place {
                    session: number("session_id")?,
                    context: record.execution_context_id,
                    process: number("process_id")?,
                    thread: number("thread_id")?,
                    document: number("frame_id").unwrap_or(0) != 0,
                },
            })
        }
        "js_dispatch_observation" => {
            let (source_sha256, anchor) = native_js::observed(event)?;
            Some(Fact::Observed {
                session: number("session_id")?,
                context: number("frame_id")?,
                source_sha256,
                anchor,
            })
        }
        "gap" => Some(Fact::Unarmed {
            slot: native_js::compiled_before_arming(event)?,
            session: number("session_id")?,
            process: number("process_id")?,
            thread: number("thread_id")?,
        }),
        _ => None,
    }
}

/// The facts a report reads.
#[derive(Default)]
pub(crate) struct Seen {
    compiled: BTreeMap<Sha, BTreeSet<Place>>,
    observed: HashSet<(u64, u64, Sha, u32)>,
    unarmed: HashSet<(u64, u64, u64, usize)>,
}

impl Seen {
    pub(crate) fn add(&mut self, fact: Fact) {
        match fact {
            Fact::Compiled { digest, place } => {
                self.compiled.entry(digest).or_default().insert(place);
            }
            Fact::Observed {
                session,
                context,
                source_sha256,
                anchor,
            } => {
                self.observed
                    .insert((session, context, source_sha256, anchor));
            }
            Fact::Unarmed {
                session,
                process,
                thread,
                slot,
            } => {
                self.unarmed.insert((session, process, thread, slot));
            }
        }
    }
}

/// One context that compiled armed sites and says nothing about them.
pub(crate) struct Quiet {
    pub place: Place,
    pub slots: BTreeSet<usize>,
}

pub(crate) struct Report {
    /// By session and context.
    pub contexts: Vec<Quiet>,
    /// The slots whose text no compile record names: not compiled, compiled
    /// before capture was configured, or not matched by digest.
    pub without_compiled_script: Vec<usize>,
}

pub(crate) fn report(armed: &Armed, seen: &Seen) -> Report {
    let mut contexts = BTreeMap::<(u64, u64), Quiet>::new();
    let mut covered = HashSet::<(u64, u64, usize)>::new();
    let mut without_compiled_script = Vec::new();
    for site in &armed.sites {
        let mut compiled = false;
        for &place in site
            .digests
            .iter()
            .filter_map(|digest| seen.compiled.get(digest))
            .flatten()
        {
            compiled = true;
            let Place {
                session,
                context,
                process,
                thread,
                ..
            } = place;
            if seen
                .observed
                .contains(&(session, context, site.source_sha256, site.anchor))
                || seen
                    .unarmed
                    .contains(&(session, process, thread, site.slot))
            {
                covered.insert((session, context, site.slot));
                continue;
            }
            contexts
                .entry((session, context))
                .or_insert_with(|| Quiet {
                    place,
                    slots: BTreeSet::new(),
                })
                .slots
                .insert(site.slot);
        }
        if !compiled {
            without_compiled_script.push(site.slot);
        }
    }
    for (&(session, context), quiet) in &mut contexts {
        quiet
            .slots
            .retain(|&slot| !covered.contains(&(session, context, slot)));
    }
    Report {
        contexts: contexts
            .into_values()
            .filter(|quiet| !quiet.slots.is_empty())
            .collect(),
        without_compiled_script,
    }
}

fn site_list(slots: &[usize]) -> String {
    let listed = slots
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{} {listed}",
        if slots.len() == 1 { "site" } else { "sites" }
    )
}

/// The opcode workspace's note for this artifact's armed text: the contexts of
/// its session where one of its sites stayed quiet, named while they fit.
pub(crate) fn omission(
    armed: &Armed,
    report: &Report,
    artifact: &Value,
    bytes: &[u8],
) -> Option<Value> {
    if report.contexts.is_empty() {
        return None;
    }
    let key = native_js::source_key(bytes)?;
    let here = armed
        .sites
        .iter()
        .filter(|site| site.source_sha256 == key.sha256)
        .map(|site| site.slot)
        .collect::<BTreeSet<_>>();
    let session = unsigned(&artifact["session_id"])?;
    let quiet = report
        .contexts
        .iter()
        .filter(|quiet| quiet.place.session == session)
        .filter_map(|quiet| {
            let slots = quiet.slots.intersection(&here).copied().collect::<Vec<_>>();
            (!slots.is_empty()).then_some((quiet, slots))
        })
        .collect::<Vec<_>>();
    if quiet.is_empty() {
        return None;
    }
    let mut detail =
        "Compiled here, no record and no gap (it may not have run; see get_session_summary):"
            .to_owned();
    for (index, (context, slots)) in quiet.iter().enumerate() {
        let next = format!(
            "{} {} {} {}",
            if index == 0 { "" } else { "," },
            context.realm().replace('_', " "),
            context.place.context,
            site_list(slots)
        );
        // 240 is the omission's length limit; the tail below takes the rest.
        if detail.len() + next.len() > 220 {
            detail.push_str(&format!(" and {} more", quiet.len() - index));
            break;
        }
        detail.push_str(&next);
    }
    Some(serde_json::json!({"reason":"native-js-dispatch-quiet","detail":detail}))
}

impl Quiet {
    pub(crate) fn realm(&self) -> &'static str {
        if self.place.document {
            "document"
        } else {
            "worker_or_worklet"
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
