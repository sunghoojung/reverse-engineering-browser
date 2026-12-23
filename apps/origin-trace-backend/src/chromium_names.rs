//! Names of the Chromium enum values the browser records by number. The one
//! copy is the file the page loads, which tools/update-chromium-names.py
//! writes from the pinned Chromium's source; `make lint` refuses it once the
//! pin moves, because Chromium renumbers these enums. A session of a browser
//! built on another Chromium is read with these names all the same, and the
//! answers that hold them say so.
use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

use crate::session_completeness::files::Record;

const SOURCE: &str = include_str!("../../research-ui/evidence_models_chromium.js");

type Table = HashMap<i64, String>;

#[derive(Deserialize)]
pub(crate) struct ChromiumNames {
    /// The version whose names these are.
    chromium: String,
    pub cookie_exclusions: Table,
    pub cookie_warnings: Table,
    pub cookie_priorities: Table,
    pub cookie_effective_same_site: Table,
    pub cookie_source_schemes: Table,
    pub referrer_policies: Table,
    pub csp_directives: Table,
    pub resource_type_classes: Table,
    pub memory_cache_type_classes: Table,
}

pub(crate) static NAMES: LazyLock<ChromiumNames> = LazyLock::new(|| {
    let object = SOURCE
        .split_once("Object.freeze(")
        .and_then(|(_, rest)| rest.strip_suffix(");\n"))
        .expect("the names are one frozen object");
    serde_json::from_str(object).expect("the names are a JSON object")
});

/// What `table` calls `value`, if Chromium has that value.
pub(crate) fn name(table: &'static Table, value: i64) -> Option<&'static str> {
    table.get(&value).map(String::as_str)
}

/// What an answer with such names says when the session's `configuration`
/// names a browser of another Chromium. Chromium keeps the numbers while a
/// major version lasts. Nothing for a session from before the launcher wrote
/// the version.
pub(crate) fn of_another_version(configuration: &Record) -> Option<String> {
    let Record::Present(configuration) = configuration else {
        return None;
    };
    let major = |version: &str| {
        let parts = version.split('.').map(|part| part.parse::<u32>().ok());
        parts.collect::<Option<Vec<_>>>()?.first().copied()
    };
    let browser = configuration["browser_version"].as_str()?;
    let names = &NAMES.chromium;
    (major(browser)? != major(names)?).then(|| {
        format!(
            "This session's browser is version {browser}, and the names of Chromium's numbers here are those of Chromium {names}. Another version can number them otherwise, so a name can be wrong."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_are_marked_for_a_browser_of_another_chromium_only() {
        let note =
            |version| of_another_version(&Record::Present(json!({ "browser_version": version })));
        let (major, _) = NAMES.chromium.split_once('.').unwrap();
        assert_eq!(note(json!(format!("{major}.1.99.57"))), None);
        let said = note(json!("156.1.98.3")).unwrap();
        assert!(said.contains("156.1.98.3") && said.contains(&NAMES.chromium));
        // A session that does not say is not known to be of another one.
        for unknown in [json!(null), json!(""), json!("nightly"), json!("156.x")] {
            assert_eq!(note(unknown), None);
        }
        assert_eq!(of_another_version(&Record::Absent), None);
    }

    /// Bits as the pinned net/cookies/cookie_inclusion_status.h counts them.
    #[test]
    fn cookie_reasons_are_the_pinned_ones() {
        let exclusion = |bit| name(&NAMES.cookie_exclusions, bit).unwrap_or("none");
        assert_eq!(exclusion(20), "port_mismatch");
        assert_eq!(exclusion(23), "disallowed_character");
        assert_eq!(exclusion(25), "no_cookie_content");
        assert_eq!(exclusion(28), "ambiguous_serialization");
        assert_eq!(exclusion(29), "none");
        let warning = |bit| name(&NAMES.cookie_warnings, bit).unwrap_or("none");
        assert_eq!(warning(3), "secure_access_granted_non_cryptographic");
        assert_eq!(warning(8), "port_mismatch");
        assert_eq!(warning(10), "tentatively_allowing_secure_source_scheme");
        assert_eq!(warning(12), "third_party_phaseout");
        assert_eq!(warning(13), "none");
    }
}
