//! Names of the Chromium enum values the browser records by number. The one
//! copy is the file the page loads, which tools/update-chromium-names.py
//! writes from the pinned Chromium's source; `make lint` refuses it once the
//! pin moves, because Chromium renumbers these enums.
use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

const SOURCE: &str = include_str!("../../research-ui/evidence_models_chromium.js");

type Table = HashMap<i64, String>;

#[derive(Deserialize)]
pub(crate) struct ChromiumNames {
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

#[cfg(test)]
mod tests {
    use super::*;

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
