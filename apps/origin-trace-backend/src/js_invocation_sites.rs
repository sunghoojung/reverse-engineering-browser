//! Native JavaScript invocation sites: the site key, the app's saved set, the
//! slot table a live capture follows, and resolving a name or a position in a
//! retained artifact to exactly one site. The wire and file contract is
//! protocol/native-js-invocation-v1.md; why the app saves sites and how a
//! capture follows them is in docs/product/native-js-invocation-v1.md.
//!
//! A site is computed exactly as tools/native-js-invocation-site.py computes
//! it. Both read tools/fixtures/native-js-invocation/site-cases.json, so the
//! two computations cannot drift.
//!
//! The handlers protocol/openapi.json cites as sources stay in this file:
//! `Store::add`, `Store::remove`, `Store::clear`, `set_document` and
//! `resolution`. The execution metadata test looks for each one here.
mod files;
mod resolve;
mod session;
mod store;
#[cfg(test)]
mod tests;

use crate::error::{Code, Error, Result};
pub(crate) use files::{parse_sites_file, parse_slot_table, sites_file, slot_table_file};
pub(crate) use resolve::{Target, answer, indexed_text, saved_from, validate_worker};
use resolve::{candidates, invalid_worker};
use serde_json::{Value, json};
pub(crate) use session::{Session, retained, text_digest};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use store::derived_label;
pub(crate) use store::{Saved, Store, label};

/// The browser's `kNativeJsInvocationSiteListLimit`. Records name a site by
/// a u32 slot, but each renderer receives the whole table in one shared
/// memory region, which Chromium maps only up to `i32::MAX` bytes of 44-byte
/// records. It is the only bound on a site set; the files have no size limit.
pub const SITE_LIMIT: usize = i32::MAX as usize / 44;
const LABEL_CHARS: usize = 128;
const URL_BYTES: usize = 8192;
const CONTEXT_CHARS: usize = 60;
const CANDIDATE_LIMIT: usize = 32;
const NEXT_CAPTURE: &str = "Tracking starts with the next capture Origin Trace starts, not the open page: a function compiled before its site is armed cannot gain tracking.";
const THIS_CAPTURE: &str = "This capture arms a saved function at once and stops tracking a removed one. A page that compiled the function before it was saved records its calls after a reload.";

/// One `native-js-invocation-sites-v1` entry with shape `function-entry`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub anchor_offset: u32,
    pub artifact_id: String,
    pub artifact_sha256: String,
    pub byte_offset: u32,
    pub source_length: u32,
    pub source_sha256: String,
}

impl Site {
    /// Compact canonical JSON with sorted keys, as the browser requires.
    /// Every string is ASCII digits or lowercase hex, so none needs escaping.
    fn canonical(&self) -> String {
        format!(
            r#"{{"anchor_offset":{},"artifact_id":"{}","artifact_sha256":"{}","byte_offset":{},"shape":"function-entry","source_length":{},"source_sha256":"{}"}}"#,
            self.anchor_offset,
            self.artifact_id,
            self.artifact_sha256,
            self.byte_offset,
            self.source_length,
            self.source_sha256
        )
    }
    /// The version 2 slot entry: `armed` sorts after `anchor_offset`.
    fn canonical_slot(&self, armed: bool) -> String {
        let canonical = self.canonical();
        let anchor = format!(r#"{{"anchor_offset":{},"#, self.anchor_offset);
        format!(r#"{anchor}"armed":{armed},{}"#, &canonical[anchor.len()..])
    }
    pub fn value(&self) -> Value {
        serde_json::from_str(&self.canonical()).expect("canonical site JSON")
    }
    fn same_function(&self, other: &Site) -> bool {
        self.key() == other.key()
    }
    /// What names the function: its source digest and anchor offset.
    fn key(&self) -> (&str, u32) {
        (&self.source_sha256, self.anchor_offset)
    }
}

/// Whether two sites name the same function; one pass, so a long set costs
/// no quadratic scan.
fn repeats<'a>(sites: impl IntoIterator<Item = &'a Site>) -> bool {
    let mut seen = HashSet::new();
    sites.into_iter().any(|site| !seen.insert(site.key()))
}

/// Why a byte offset names no site. `kind` matches the shared case fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteError {
    ArtifactId,
    Utf8,
    Outside,
    Boundary,
    NotParen,
    Count,
    Duplicate,
}

impl SiteError {
    #[cfg(test)]
    pub fn kind(self) -> &'static str {
        match self {
            Self::ArtifactId => "artifact_id",
            Self::Utf8 => "utf8",
            Self::Outside => "outside",
            Self::Boundary => "boundary",
            Self::NotParen => "not_paren",
            Self::Count => "count",
            Self::Duplicate => "duplicate",
        }
    }
}

/// The browser reads `artifact_id` as an ASCII unsigned 64-bit decimal.
pub fn canonical_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 20
        && id.bytes().all(|byte| byte.is_ascii_digit())
        && (id == "0" || !id.starts_with('0'))
        && id.parse::<u64>().is_ok()
}

fn hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256 of the text as UTF-16LE code units and the number of units.
fn utf16_digest(text: &str) -> (String, usize) {
    let mut hasher = Sha256::new();
    let mut buffer = Vec::with_capacity(64 * 1024);
    let mut units = 0;
    for unit in text.encode_utf16() {
        buffer.extend_from_slice(&unit.to_le_bytes());
        units += 1;
        if buffer.len() >= 64 * 1024 {
            hasher.update(&buffer);
            buffer.clear();
        }
    }
    hasher.update(&buffer);
    (hex::encode(hasher.finalize()), units)
}

const BOM: &[u8] = b"\xef\xbb\xbf";

/// The script text V8 compiles: strict UTF-8 with one leading BOM removed.
pub fn script_text(raw: &[u8]) -> Option<(&str, usize)> {
    let text = std::str::from_utf8(raw).ok()?;
    let bom = if raw.starts_with(BOM) { BOM.len() } else { 0 };
    Some((&text[bom..], bom))
}

/// The site whose anchor is the `(` at `byte_offset` of the artifact bytes.
pub fn site(
    raw: &[u8],
    artifact_id: &str,
    byte_offset: usize,
) -> std::result::Result<Site, SiteError> {
    if !canonical_id(artifact_id) {
        return Err(SiteError::ArtifactId);
    }
    let (text, bom) = script_text(raw).ok_or(SiteError::Utf8)?;
    if !(bom <= byte_offset && byte_offset < raw.len()) {
        return Err(SiteError::Outside);
    }
    let prefix = std::str::from_utf8(&raw[bom..byte_offset]).map_err(|_| SiteError::Boundary)?;
    if !text[prefix.len()..].starts_with('(') {
        return Err(SiteError::NotParen);
    }
    let anchor = prefix.encode_utf16().count();
    let (source_sha256, source_length) = utf16_digest(text);
    let fits = |value: usize| u32::try_from(value).map_err(|_| SiteError::Outside);
    Ok(Site {
        anchor_offset: fits(anchor)?,
        artifact_id: artifact_id.to_owned(),
        artifact_sha256: hex::encode(Sha256::digest(raw)),
        byte_offset: fits(byte_offset)?,
        source_length: fits(source_length)?,
        source_sha256,
    })
}

impl Store {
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

/// The resolution document for a validated worker reply: exactly one site,
/// or a refusal with its reason and the bounded candidate list. Never a guess.
pub fn resolution(
    raw: &[u8],
    artifact: &Value,
    target: &Target,
    response: &Value,
    requested_label: Option<&str>,
    saved: &[Saved],
    applies: &str,
) -> Result<Value> {
    let mut document = json!({
        "format": "reb-js-invocation-site-resolution-v1",
        "status": "refused",
        "reason": Value::Null,
        "message": "",
        "query": target.query(),
        "artifact": crate::evidence::public_artifact(artifact),
        "function": Value::Null,
        "candidates": [],
        "candidate_relation": Value::Null,
        "candidate_count": 0,
        "candidates_truncated": false,
        "site": Value::Null,
        "label": Value::Null,
        "saved": false,
        "next_capture": applies,
    });
    let refuse = |document: &mut Value, reason: &str, message: String| {
        document["reason"] = json!(reason);
        document["message"] = json!(message);
    };
    if response["ok"] == false {
        refuse(
            &mut document,
            "source_unavailable",
            format!(
                "This JavaScript could not be analyzed: {}. Nothing was guessed.",
                response["error"].as_str().unwrap_or("unknown failure")
            ),
        );
        return Ok(document);
    }
    let chosen = match target {
        Target::Name(name) => {
            let matches = response["matches"].as_array().unwrap();
            let count = response["match_count"].as_u64().unwrap();
            if count == 1 {
                Some((matches[0].clone(), name.clone()))
            } else {
                let (items, total, relation, message) = if count == 0 {
                    let related = response["related"].as_array().unwrap();
                    let total = response["related_count"].as_u64().unwrap();
                    (
                        related,
                        total,
                        "same_final_name",
                        format!(
                            "No function definition in this artifact binds {name}; text in strings and comments never matches.{}",
                            if total > 0 {
                                " Definitions bound to a name with the same final segment are listed; choose one by its position."
                            } else {
                                ""
                            }
                        ),
                    )
                } else {
                    (
                        matches,
                        count,
                        "matches",
                        format!(
                            "{count} function definitions bind {name}. Choose one by its position; nothing was guessed."
                        ),
                    )
                };
                let listed = items.iter().collect::<Vec<_>>();
                document["candidates"] = json!(candidates(raw, &listed));
                document["candidate_relation"] = json!(relation);
                document["candidate_count"] = json!(total);
                document["candidates_truncated"] = json!(total as usize > listed.len());
                refuse(
                    &mut document,
                    if count == 0 { "no_match" } else { "ambiguous" },
                    message,
                );
                None
            }
        }
        Target::Offset(_) => match response["reason"].as_str() {
            Some("class_initializer") => {
                refuse(
                    &mut document,
                    "class_initializer",
                    "This position is in a class field initializer or static block, which V8 compiles as a synthesized function that is never armed.".into(),
                );
                None
            }
            Some(_) => {
                refuse(
                    &mut document,
                    "no_function",
                    "No function encloses this position; top-level script code is never armed."
                        .into(),
                );
                None
            }
            None => {
                let selected = response["selected"].clone();
                let label = selected["binding"].as_str().map(str::to_owned);
                Some((selected, label.unwrap_or_default()))
            }
        },
    };
    let Some((chosen, name)) = chosen else {
        return Ok(document);
    };
    let function = candidates(raw, &[&chosen]).remove(0);
    document["function"] = function.clone();
    if let Some(reason) = function["refusal"].as_str() {
        refuse(&mut document, "unsupported_function", reason.to_owned());
        return Ok(document);
    }
    let anchor = function["byte_offset"].as_u64().unwrap() as usize;
    let artifact_id = artifact["artifact_id"].as_str().unwrap_or_default();
    let site = site(raw, artifact_id, anchor).map_err(|_| invalid_worker())?;
    let label = match requested_label {
        Some(value) => label(value)?,
        None if !name.is_empty() => derived_label(&name),
        None => format!(
            "Function at line {}, column {}",
            function["line"], function["column"]
        ),
    };
    document["status"] = json!("resolved");
    document["message"] = json!(format!(
        "Resolved to the function at line {}, column {}. {applies}",
        function["line"], function["column"]
    ));
    document["saved"] = json!(saved.iter().any(|prior| prior.site.same_function(&site)));
    document["site"] = site.value();
    document["label"] = json!(label);
    Ok(document)
}
