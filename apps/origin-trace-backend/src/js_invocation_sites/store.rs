//! The app's saved site set: the site file the next capture arms and the
//! label sidecar beside it.
use super::{LABEL_CHARS, SITE_LIMIT, Site, URL_BYTES, canonical_id, parse_sites_file, sites_file};
use crate::{
    durable,
    error::{Code, Error, Result},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// A saved site and what the researcher needs to recognize it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub site: Site,
    pub label: String,
    pub source_url: Option<String>,
    pub session_id: Option<String>,
}

impl Saved {
    fn label_entry(&self) -> Value {
        json!({
            "anchor_offset": self.site.anchor_offset,
            "label": self.label,
            "session_id": self.session_id,
            "source_sha256": self.site.source_sha256,
            "source_url": self.source_url,
        })
    }
    pub fn value(&self) -> Value {
        json!({
            "site": self.site.value(),
            "label": self.label,
            "source_url": self.source_url,
            "session_id": self.session_id,
        })
    }
}

/// A researcher label: 1 to 128 characters, no control characters.
pub fn label(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > LABEL_CHARS
        || value.chars().any(char::is_control)
    {
        return Err(Error::bad(
            "A site label must be 1 to 128 characters without control characters",
        ));
    }
    Ok(value.to_owned())
}

pub(super) fn derived_label(value: &str) -> String {
    let value = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let value = value.trim();
    if value.chars().count() <= LABEL_CHARS {
        return value.to_owned();
    }
    let mut short = value.chars().take(LABEL_CHARS - 1).collect::<String>();
    short.push('…');
    short
}

/// The app's saved site set: `native-js-invocation-sites-v1` exactly, which
/// the next app-started capture arms, plus a label sidecar the browser never
/// reads. The site file is the authority; a sidecar entry without a site is
/// ignored and a site without one is shown unlabeled.
pub struct Store {
    pub path: PathBuf,
    labels: PathBuf,
    lock: Mutex<()>,
}

pub fn labels_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "js-invocation-sites-v1".into());
    path.with_file_name(format!("{stem}.labels.json"))
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self {
            labels: labels_path(&path),
            path,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<Vec<Saved>> {
        // Neither file has a size limit: the set has none but SITE_LIMIT.
        let Some(bytes) = durable::read_private(&self.path, usize::MAX)? else {
            return Ok(Vec::new());
        };
        let sites = std::str::from_utf8(&bytes)
            .ok()
            .and_then(parse_sites_file)
            .ok_or_else(|| {
                Error::new(
                    500,
                    "The saved invocation site file is not a valid native-js-invocation-sites-v1 file. Clear the saved sites to start again.",
                )
            })?;
        let labels = durable::read_private(&self.labels, usize::MAX)
            .ok()
            .flatten()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|value| value["version"] == 1)
            .and_then(|value| value["sites"].as_array().cloned())
            .unwrap_or_default();
        // The first entry of each key, as a scan would find it.
        let mut by_key = HashMap::new();
        for entry in &labels {
            if let (Some(sha), Some(anchor)) = (
                entry["source_sha256"].as_str(),
                entry["anchor_offset"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok()),
            ) {
                by_key.entry((sha, anchor)).or_insert(entry);
            }
        }
        Ok(sites
            .into_iter()
            .map(|site| {
                let entry = by_key.get(&site.key()).copied();
                let text = |key: &str, limit: usize| {
                    entry
                        .and_then(|entry| entry[key].as_str())
                        .filter(|value| !value.is_empty() && value.len() <= limit)
                        .map(str::to_owned)
                };
                Saved {
                    label: text("label", LABEL_CHARS * 4)
                        .and_then(|value| label(&value).ok())
                        .unwrap_or_else(|| "Unlabeled function".into()),
                    source_url: text("source_url", URL_BYTES),
                    session_id: text("session_id", 20).filter(|id| canonical_id(id)),
                    site,
                }
            })
            .collect())
    }

    /// Labels first, then the site file, each replaced atomically with
    /// user-only permissions, so the site file never names a site whose label
    /// was lost. An empty set has no site file: the format needs at least one
    /// site.
    fn write(&self, saved: &[Saved]) -> Result<()> {
        if saved.is_empty() {
            for path in [&self.path, &self.labels] {
                match std::fs::remove_file(path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
            return Ok(());
        }
        let file = sites_file(&saved.iter().map(|s| s.site.clone()).collect::<Vec<_>>())
            .map_err(|_| Error::new(500, "The saved site set could not be written"))?;
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        let labels = json!({
            "sites": saved.iter().map(Saved::label_entry).collect::<Vec<_>>(),
            "version": 1,
        });
        durable::write_private(&self.labels, &serde_json::to_vec(&labels)?)?;
        durable::write_private(&self.path, file.as_bytes())
    }

    pub fn load(&self) -> Result<Vec<Saved>> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.read()
    }

    pub fn add(&self, saved: Saved) -> Result<Vec<Saved>> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut current = self.read()?;
        if current
            .iter()
            .any(|prior| prior.site.same_function(&saved.site))
        {
            return Err(Error::conflict(
                "This function is already saved: the same source digest and anchor offset name it.",
            ));
        }
        if current.len() >= SITE_LIMIT {
            return Err(Error::conflict(format!(
                "The saved set already tracks {SITE_LIMIT} functions, the most one browser shared memory region carries to a renderer. Remove one first."
            ))
            .with_code(Code::ResourceLimit));
        }
        current.push(saved);
        self.write(&current)?;
        Ok(current)
    }

    pub fn remove(&self, source_sha256: &str, anchor_offset: u32) -> Result<Vec<Saved>> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut current = self.read()?;
        let before = current.len();
        current.retain(|saved| {
            !(saved.site.source_sha256 == source_sha256
                && saved.site.anchor_offset == anchor_offset)
        });
        if current.len() == before {
            return Err(Error::new(
                404,
                "No saved site has that source digest and anchor offset",
            ));
        }
        self.write(&current)?;
        Ok(current)
    }

    pub fn clear(&self) -> Result<usize> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        // An unreadable set can still be cleared; that is how it is repaired.
        let count = self.read().map(|current| current.len()).unwrap_or(0);
        self.write(&[])?;
        Ok(count)
    }
}
