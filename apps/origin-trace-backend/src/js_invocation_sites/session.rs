//! What this session's launcher armed, the slot table a live capture follows,
//! and the saved set document with each site's retained script version.
use super::{
    NEXT_CAPTURE, SITE_LIMIT, Saved, Site, Store, THIS_CAPTURE, parse_slot_table, script_text,
    slot_table_file, utf16_digest,
};
use crate::{durable, error::Error};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// One slot of the session's table: the site it keeps for the browser's
/// lifetime, its saved label, and whether it is armed now.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Slot {
    saved: Saved,
    armed: bool,
}

/// Where a live session publishes slot tables: the site file Brave was given
/// and the generation file Brave polls for a newer table.
struct Live {
    sites: PathBuf,
    generation: PathBuf,
}

#[derive(Default)]
struct Slots {
    table: Vec<Slot>,
    generation: u64,
    error: Option<String>,
}

/// What this session's launcher armed. A live session also follows the saved
/// set: each change it sees rewrites the site file as a slot table and
/// advances the generation, and Brave applies it to the running capture.
pub struct Session {
    pub state: &'static str,
    pub digests: bool,
    live: Option<Live>,
    slots: Mutex<Slots>,
}

impl Session {
    pub fn read(
        path: Option<&Path>,
        state: Option<&str>,
        digests: bool,
        generation: Option<&Path>,
        store: &Store,
    ) -> Self {
        let empty = |state| Self {
            state,
            digests: false,
            live: None,
            slots: Mutex::new(Slots::default()),
        };
        let Some(path) = path else {
            return empty("not_armed");
        };
        let slots = durable::read_private(path, usize::MAX)
            .ok()
            .flatten()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| parse_slot_table(&text));
        let Some(slots) = slots else {
            return empty("unreadable");
        };
        let saved = store.load().unwrap_or_default();
        let by_key = saved
            .iter()
            .rev()
            .map(|prior| (prior.site.key(), prior))
            .collect::<HashMap<_, _>>();
        let browser_unsupported = state == Some("browser_unsupported");
        let session = Self {
            state: if browser_unsupported {
                "browser_unsupported"
            } else {
                "armed"
            },
            digests: digests && !browser_unsupported,
            live: generation
                .filter(|_| !browser_unsupported)
                .map(|generation| Live {
                    sites: path.to_owned(),
                    generation: generation.to_owned(),
                }),
            slots: Mutex::new(Slots {
                table: slots
                    .into_iter()
                    .map(|(site, armed)| Slot {
                        saved: by_key
                            .get(&site.key())
                            .map(|prior| (*prior).clone())
                            .unwrap_or(Saved {
                                site,
                                label: "Unlabeled function".into(),
                                source_url: None,
                                session_id: None,
                            }),
                        armed,
                    })
                    .collect(),
                ..Slots::default()
            }),
        };
        session.follow(&saved);
        session
    }

    /// Whether a saved change applies to this capture or the next one.
    pub fn applies(&self) -> &'static str {
        if self.live.is_some() {
            THIS_CAPTURE
        } else {
            NEXT_CAPTURE
        }
    }

    /// Makes a live session's slot table follow the saved set: a removed site
    /// disarms its slot, a saved site arms its slot again, and a new one takes
    /// the next free slot. Once `SITE_LIMIT` slots are used, a new site waits
    /// for the next capture. The site file is replaced before the generation
    /// advances, so Brave never applies a generation without its table. A
    /// failed write keeps the table Brave has and is reported in `value`.
    pub fn follow(&self, saved: &[Saved]) {
        let Some(live) = &self.live else {
            return;
        };
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let mut table = slots.table.clone();
        let by_key = saved
            .iter()
            .rev()
            .map(|prior| (prior.site.key(), prior))
            .collect::<HashMap<_, _>>();
        for slot in &mut table {
            let current = by_key.get(&slot.saved.site.key()).copied();
            slot.armed = current.is_some();
            if let Some(current) = current {
                // The slot keeps the site Brave has; only its labels follow.
                slot.saved = Saved {
                    site: slot.saved.site.clone(),
                    ..current.clone()
                };
            }
        }
        let mut slotted = table
            .iter()
            .map(|slot| slot.saved.site.key())
            .collect::<HashSet<_>>();
        let mut appended = Vec::new();
        for current in saved {
            if table.len() + appended.len() < SITE_LIMIT && slotted.insert(current.site.key()) {
                appended.push(Slot {
                    saved: current.clone(),
                    armed: true,
                });
            }
        }
        drop(slotted);
        table.extend(appended);
        let browser = |table: &[Slot]| {
            table
                .iter()
                .map(|slot| (slot.saved.site.clone(), slot.armed))
                .collect::<Vec<_>>()
        };
        let revised = browser(&table);
        if revised == browser(&slots.table) {
            slots.table = table;
            return;
        }
        let next = slots.generation + 1;
        let written = slot_table_file(&revised)
            .map_err(|_| Error::new(500, "The slot table could not be written"))
            .and_then(|text| durable::write_private(&live.sites, text.as_bytes()))
            .and_then(|()| {
                durable::write_private(&live.generation, format!("{next}\n").as_bytes())
            });
        match written {
            Ok(()) => {
                slots.table = table;
                slots.generation = next;
                slots.error = None;
            }
            Err(error) => {
                slots.error = Some(format!(
                    "This capture could not follow the saved functions: {}",
                    error.message
                ));
            }
        }
    }

    /// Whether this capture's table arms the site now.
    fn arms(&self, site: &Site) -> bool {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .table
            .iter()
            .any(|slot| slot.armed && slot.saved.site.same_function(site))
    }

    pub fn value(&self) -> Value {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "state": self.state,
            "live": self.live.is_some(),
            "count": slots.table.iter().filter(|slot| slot.armed).count(),
            "digests": self.digests,
            "revision": slots.generation,
            "revision_error": slots.error,
            "sites": slots.table.iter().map(|slot| json!({
                "source_sha256": slot.saved.site.source_sha256,
                "anchor_offset": slot.saved.site.anchor_offset,
                "armed": slot.armed,
                "label": slot.saved.label,
                "source_url": slot.saved.source_url,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Whether this session retained the saved script version. Artifacts are
/// compared by their own SHA-256 first; a same-URL artifact with other bytes
/// is compared by its script-text digest, which `text_digest` computes.
pub fn retained(
    saved: &Saved,
    artifacts: &[Value],
    mut text_digest: impl FnMut(&Value) -> Option<String>,
) -> Value {
    let javascript = artifacts.iter().filter(|a| a["kind"] == "javascript");
    let mut matching = None;
    let mut other = None;
    for artifact in javascript.rev() {
        let same_bytes = artifact["sha256"] == saved.site.artifact_sha256.as_str();
        let same_url = saved
            .source_url
            .as_deref()
            .is_some_and(|url| artifact["url"] == url);
        if !same_bytes && !same_url {
            continue;
        }
        let id = artifact["artifact_id"].clone();
        if same_bytes || text_digest(artifact).as_deref() == Some(&saved.site.source_sha256) {
            matching.get_or_insert(id);
        } else {
            other.get_or_insert(id);
        }
        if matching.is_some() && other.is_some() {
            break;
        }
    }
    let state = match (&matching, &other) {
        (Some(_), _) => "matches",
        (None, Some(_)) => "other_version",
        (None, None) => "not_retained",
    };
    json!({"state": state, "matching_artifact_id": matching, "other_version_artifact_id": other})
}

/// The script-text digest of a retained artifact, for `retained`.
pub fn text_digest(raw: &[u8]) -> Option<String> {
    script_text(raw).map(|(text, _)| utf16_digest(text).0)
}

pub fn set_document(saved: &[Saved], retained: Vec<Value>, session: &Session) -> Value {
    json!({
        "format": "reb-js-invocation-site-set-v1",
        "limit": SITE_LIMIT,
        "count": saved.len(),
        "sites": saved.iter().zip(retained).map(|(saved, retained)| {
            let mut value = saved.value();
            value["retained"] = retained;
            value["armed_in_capture"] = json!(session.arms(&saved.site));
            value
        }).collect::<Vec<_>>(),
        "next_capture": session.applies(),
        "session": session.value(),
    })
}
