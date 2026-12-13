//! Native JavaScript invocation sites: the site key, the app's saved set, the
//! slot table a live capture follows, and resolving a name or a position in a
//! retained artifact to exactly one site. The wire and file contract is
//! protocol/native-js-invocation-v1.md; why the app saves sites and how a
//! capture follows them is in docs/product/native-js-invocation-v1.md.
//!
//! A site is computed exactly as tools/native-js-invocation-site.py computes
//! it. Both read tools/fixtures/native-js-invocation/site-cases.json, so the
//! two computations cannot drift.
mod files;
mod resolve;
mod session;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use files::{parse_sites_file, parse_slot_table, sites_file, slot_table_file};
pub(crate) use resolve::{Target, answer, indexed_text, resolution, saved_from, validate_worker};
use serde_json::Value;
pub(crate) use session::{Session, retained, set_document, text_digest};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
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
