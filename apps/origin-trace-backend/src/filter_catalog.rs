//! Whether Brave's catalog of filter lists (`list_catalog.json`) enables a
//! list. The live session launcher asks before it gives Brave a prepared
//! folder: Brave reports compiled lists even when the default one is off.

use std::path::Path;

/// True when an entry whose list text is `component` is enabled by default.
pub fn enables(catalog: &Path, component: &str) -> Result<bool, std::io::Error> {
    let entries: serde_json::Value = serde_json::from_slice(&std::fs::read(catalog)?)?;
    Ok(entries.as_array().is_some_and(|entries| {
        entries.iter().any(|entry| {
            entry["default_enabled"] == true
                && entry["list_text_component"]["component_id"] == component
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_enabled_entry_of_the_list_counts() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("list_catalog.json");
        for (catalog, expected) in [
            (
                r#"[{"default_enabled":true,"list_text_component":{"component_id":"a"}}]"#,
                true,
            ),
            (
                r#"[{"default_enabled":false,"list_text_component":{"component_id":"a"}}]"#,
                false,
            ),
            (r#"[{"list_text_component":{"component_id":"a"}}]"#, false),
            (
                r#"[{"default_enabled":true,"list_text_component":{"component_id":"b"}}]"#,
                false,
            ),
            ("[]", false),
            ("{}", false),
        ] {
            std::fs::write(&path, catalog).unwrap();
            assert_eq!(enables(&path, "a").unwrap(), expected, "{catalog}");
        }
        std::fs::write(&path, "not json").unwrap();
        assert!(enables(&path, "a").is_err());
    }
}
