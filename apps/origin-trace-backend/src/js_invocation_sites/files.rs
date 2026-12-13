//! The `native-js-invocation-sites-v1` file and the version 2 slot table:
//! their exact text, and parsing that accepts only what the browser accepts.
use super::{SITE_LIMIT, Site, SiteError, canonical_id, hex64, repeats};
use serde_json::{Map, Value};

/// The exact `native-js-invocation-sites-v1` file for 1 to `SITE_LIMIT`
/// distinct sites.
pub fn sites_file(sites: &[Site]) -> std::result::Result<String, SiteError> {
    if !(1..=SITE_LIMIT).contains(&sites.len()) {
        return Err(SiteError::Count);
    }
    if repeats(sites) {
        return Err(SiteError::Duplicate);
    }
    let entries = sites.iter().map(Site::canonical).collect::<Vec<_>>();
    Ok(format!(
        r#"{{"sites":[{}],"version":1}}"#,
        entries.join(",")
    ))
}

/// The exact version 2 slot table for 0 to `SITE_LIMIT` distinct sites, each
/// with whether it is armed. A slot keeps its site for the browser's
/// lifetime, so a revision disarms a removed site instead of renumbering the
/// others.
pub fn slot_table_file(slots: &[(Site, bool)]) -> std::result::Result<String, SiteError> {
    if slots.len() > SITE_LIMIT {
        return Err(SiteError::Count);
    }
    if repeats(slots.iter().map(|(site, _)| site)) {
        return Err(SiteError::Duplicate);
    }
    let entries = slots
        .iter()
        .map(|(site, armed)| site.canonical_slot(*armed))
        .collect::<Vec<_>>();
    Ok(format!(
        r#"{{"sites":[{}],"version":2}}"#,
        entries.join(",")
    ))
}

fn keys(object: &Map<String, Value>, expected: &[&str]) -> bool {
    object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
}

/// Accepts exactly what the browser accepts: canonical text, 1 to
/// `SITE_LIMIT` distinct valid `function-entry` sites.
pub fn parse_sites_file(text: &str) -> Option<Vec<Site>> {
    let (version, slots) = parse_entries(text)?;
    (version == 1).then(|| slots.into_iter().map(|(site, _)| site).collect())
}

/// A version 1 file, every site armed, or a version 2 slot table, each in
/// exactly the canonical form the browser accepts.
pub fn parse_slot_table(text: &str) -> Option<Vec<(Site, bool)>> {
    parse_entries(text).map(|(_, slots)| slots)
}

fn parse_entries(text: &str) -> Option<(u64, Vec<(Site, bool)>)> {
    if text.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let version = object.get("version").and_then(Value::as_u64)?;
    if !keys(object, &["sites", "version"]) || !(1..=2).contains(&version) {
        return None;
    }
    let u32_field = |entry: &Map<String, Value>, key: &str| {
        entry[key].as_u64().and_then(|n| u32::try_from(n).ok())
    };
    let mut slots = Vec::new();
    for entry in object["sites"].as_array()? {
        let entry = entry.as_object()?;
        let mut fields = vec![
            "anchor_offset",
            "artifact_id",
            "artifact_sha256",
            "byte_offset",
            "shape",
            "source_length",
            "source_sha256",
        ];
        if version == 2 {
            fields.push("armed");
        }
        if !keys(entry, &fields) || entry["shape"] != "function-entry" {
            return None;
        }
        let armed = if version == 2 {
            entry["armed"].as_bool()?
        } else {
            true
        };
        let site = Site {
            anchor_offset: u32_field(entry, "anchor_offset")?,
            artifact_id: entry["artifact_id"]
                .as_str()
                .filter(|id| canonical_id(id))?
                .to_owned(),
            artifact_sha256: entry["artifact_sha256"]
                .as_str()
                .filter(|v| hex64(v))?
                .to_owned(),
            byte_offset: u32_field(entry, "byte_offset")?,
            source_length: u32_field(entry, "source_length")?,
            source_sha256: entry["source_sha256"]
                .as_str()
                .filter(|v| hex64(v))?
                .to_owned(),
        };
        if site.source_length == 0 || site.anchor_offset >= site.source_length {
            return None;
        }
        slots.push((site, armed));
    }
    let canonical = if version == 1 {
        sites_file(
            &slots
                .iter()
                .map(|(site, _)| site.clone())
                .collect::<Vec<_>>(),
        )
        .ok()?
    } else {
        slot_table_file(&slots).ok()?
    };
    (canonical == text).then_some((version, slots))
}
