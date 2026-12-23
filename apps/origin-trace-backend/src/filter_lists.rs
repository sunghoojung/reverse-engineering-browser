//! Whether Brave's Shields would block by a prepared folder of filter lists in
//! one browser profile, and which filters of its own the profile adds.
//!
//! The live session launcher asks before it starts Brave. Brave reports only
//! that it compiled lists, never which it left out: with its default list
//! disabled, or its blocking turned off in the profile, a session read as
//! blocking and blocked nothing. The rules here are those of Brave's
//! `AdBlockComponentServiceManager::IsFilterListEnabled` at the pinned revision
//! (browser/config/).

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::ErrorKind, path::Path};

/// Brave's component of the catalog that names its lists.
const CATALOG: &str = "gkboaolpopklhgplhaaiboijnklogmbc";
/// Brave's name for its default ad and tracker list.
const DEFAULT_LIST: &str = "default";
/// `kCurrentPlatform` of a Brave for macOS, the only one a session starts.
const PLATFORM: &str = "MAC";
/// Lists a switch of brave://settings/socialBlocking turns on, and whether the
/// switch is on in a new profile.
const SWITCHED: [(&str, &str, bool); 3] = [
    (
        "A5E6EC21-F01F-4547-9F0A-1EE1C3F2AE8D",
        "fb_embed_default",
        true,
    ),
    (
        "84960ADD-1CC1-419F-81FC-9F116F5205CC",
        "twitter_embed_default",
        true,
    ),
    (
        "FB626316-6CC8-4447-884B-F5A37C29B0AE",
        "linkedin_embed_default",
        false,
    ),
];
/// `CONTENT_SETTING_ALLOW`: what Shields stores for a site it does not block on.
const ALLOW: i64 = 1;

/// The filters of the profile's own that Brave compiles beside the lists. Only
/// their number: the text can name the sites a person visits.
#[derive(Debug, PartialEq, Eq)]
pub struct OwnFilters {
    /// Rules written in brave://settings/shields/filters.
    pub custom_filters: usize,
    /// Lists the profile subscribes to by address and has downloaded.
    pub subscribed_lists: usize,
}

/// One entry of the catalog, as far as it decides what Brave compiles.
struct Entry<'a> {
    uuid: &'a str,
    title: &'a str,
    /// The folder of the list's text. Brave derives it from the key and skips
    /// an entry without one, whatever `component_id` says.
    component: String,
    default_enabled: bool,
    hidden: bool,
    platforms: Vec<&'a str>,
}

/// The profile's own filters when Shields would block by the lists in `folder`,
/// or a sentence that says why it would not.
pub fn check(folder: &Path, profile: &Path) -> Result<OwnFilters, String> {
    let named = folder.display();
    let catalog = catalog(folder)
        .map_err(|cause| format!("{named} holds a catalog of filter lists {cause}, so Brave would load none of them. Prepare the folder again, or start without filter lists."))?;
    let entries = entries(&catalog);
    let state = settings(&profile.join("Local State"))?;
    let preferences = settings(&profile.join("Default/Preferences"))?;

    let nothing = |cause: String, remedy: &str| {
        Err(format!(
            "{cause}, so Shields would block nothing by the lists in {named}. {remedy}, or start without filter lists."
        ))
    };
    let Some(default) = entries.iter().find(|entry| entry.uuid == DEFAULT_LIST) else {
        return nothing(
            "The catalog of filter lists does not name Brave's default list".into(),
            "Prepare the folder again",
        );
    };
    if !default.on_this_system() {
        return nothing(
            format!(
                "The catalog of filter lists has Brave's default list for {} only",
                default.platforms.join(", ")
            ),
            "Prepare the folder again on a Mac",
        );
    }
    if !default.default_enabled {
        return nothing(
            "The catalog of filter lists names Brave's default list and does not enable it".into(),
            "Prepare the folder again",
        );
    }
    if !default.enabled(&state) {
        return nothing(
            "The browser profile turned Brave's default filter list off".into(),
            "Turn it on in brave://settings/shields/filters, start with a fresh profile",
        );
    }
    let sites = &preferences["profile"]["content_settings"]["exceptions"]["shieldsAds"];
    if sites["*,*"]["setting"] == ALLOW {
        return nothing(
            "The browser profile has Shields' blocking of trackers and ads disabled for every site"
                .into(),
            "Turn it on in brave://settings/shields, start with a fresh profile",
        );
    }

    // Brave compiles its lists in two groups, each only once it has every list
    // of the group, and it can download none here.
    let missing = entries
        .iter()
        .filter(|entry| entry.enabled(&state) && !holds(folder, &entry.component))
        .map(|entry| format!("{} ({})", entry.title, entry.component))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(format!(
            "{named} lacks {} of the filter lists that this browser profile turns on, and Brave waits for every one before it compiles any beside it. Prepare the folder again, start with a fresh profile, or start without filter lists. Missing: {}.",
            missing.len(),
            missing.join(", ")
        ));
    }

    let own = &state["brave"]["ad_block"];
    Ok(OwnFilters {
        custom_filters: own["custom_filters"].as_str().map_or(0, rules),
        subscribed_lists: own["list_subscriptions"].as_object().map_or(0, |lists| {
            lists
                .iter()
                .filter(|(address, list)| list["enabled"] == true && downloaded(profile, address))
                .count()
        }),
    })
}

impl Entry<'_> {
    fn on_this_system(&self) -> bool {
        self.platforms.is_empty() || self.platforms.contains(&PLATFORM)
    }

    fn enabled(&self, state: &Value) -> bool {
        let switched = SWITCHED
            .iter()
            .find(|(uuid, _, _)| *uuid == self.uuid)
            .is_some_and(|(_, switch, on)| {
                state["brave"]["shields"][switch].as_bool().unwrap_or(*on)
            });
        let chosen = &state["brave"]["ad_block"]["regional_filters"][self.uuid];
        // A hidden list has no switch in the settings, so Brave ignores a
        // stored choice against it.
        switched
            || self.on_this_system()
                && (chosen["enabled"] == true
                    || self.default_enabled && (self.hidden || !chosen.is_object()))
    }
}

/// The text of a catalog the launcher found in exactly one version, or what is
/// wrong with it.
fn catalog(folder: &Path) -> Result<Value, String> {
    let unreadable = |error: std::io::Error| format!("that cannot be read ({error})");
    for version in std::fs::read_dir(folder.join(CATALOG)).map_err(unreadable)? {
        let path = version
            .map_err(unreadable)?
            .path()
            .join("list_catalog.json");
        match std::fs::read(&path) {
            Ok(text) => {
                return serde_json::from_slice(&text).map_err(|_| "that is not JSON".into());
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(error) => return Err(unreadable(error)),
        }
    }
    Err("without its list_catalog.json".into())
}

/// Whether the folder has a version of a list that the launcher copies and Brave
/// reads.
fn holds(folder: &Path, component: &str) -> bool {
    std::fs::read_dir(folder.join(component))
        .into_iter()
        .flatten()
        .flatten()
        .any(|version| {
            ["manifest.json", "list.txt"]
                .iter()
                .all(|name| version.path().join(name).is_file())
        })
}

fn entries(catalog: &Value) -> Vec<Entry<'_>> {
    catalog
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let uuid = entry["uuid"].as_str()?;
            Some(Entry {
                uuid,
                title: entry["title"].as_str().unwrap_or(uuid),
                component: component_id(
                    entry["list_text_component"]["base64_public_key"].as_str()?,
                )?,
                default_enabled: entry["default_enabled"] == true,
                hidden: entry["hidden"] == true,
                platforms: entry["platforms"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect(),
            })
        })
        .collect()
}

/// Chromium's ID of a component: the first 16 bytes of its key's SHA-256, each
/// half byte written as a letter from a to p.
fn component_id(key: &str) -> Option<String> {
    let key = base64::engine::general_purpose::STANDARD.decode(key).ok()?;
    Some(
        Sha256::digest(key)[..16]
            .iter()
            .flat_map(|byte| [byte >> 4, byte & 15])
            .map(|half| char::from(b'a' + half))
            .collect(),
    )
}

/// A settings file of the profile. Brave starts with its defaults when the file
/// is absent or is not JSON, so both read as empty.
fn settings(path: &Path) -> Result<Value, String> {
    match std::fs::read(path) {
        Ok(text) => Ok(serde_json::from_slice(&text).unwrap_or(Value::Null)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(Value::Null)
        }
        Err(error) => Err(format!(
            "{} could not be read ({error}), so whether Shields would block in this browser profile is not known. Check its permissions, start with a fresh profile, or start without filter lists.",
            path.display()
        )),
    }
}

/// Whether the profile holds the text of a list it subscribes to. Brave names its
/// folder by the address, and applies nothing of a list it has not downloaded.
fn downloaded(profile: &Path, address: &str) -> bool {
    let name = base64::engine::general_purpose::URL_SAFE.encode(Sha256::digest(address));
    profile
        .join("Default/FilterListSubscriptionCache")
        .join(name)
        .join("list_text.txt")
        .metadata()
        .is_ok_and(|text| text.len() > 0)
}

/// How many lines hold a rule, by the comment test of Brave's parser
/// (`detect_filter_type` in adblock-rust). Brave leaves out a rule it cannot
/// read without saying so, so this is what was written, not what was accepted.
fn rules(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            line.len() > 1
                && !line.starts_with('!')
                && !line.starts_with("[Adblock")
                && !line
                    .strip_prefix('#')
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEYS: [&str; 5] = ["Zmlyc3Q=", "c2Vjb25k", "dGhpcmQ=", "Zm91cnRo", "ZmlmdGg="];

    /// Brave's default list, a hidden one that is on, a visible one that is on,
    /// a regional one that is off, and one a switch of the settings turns on.
    fn brave_catalog() -> Value {
        let entry = |uuid: &str, title: &str, key: usize| {
            json!({"uuid": uuid, "title": title,
                   "list_text_component": {"base64_public_key": KEYS[key]}})
        };
        let mut lists = vec![
            entry("default", "Default Filters", 0),
            entry("PRIVACY", "Privacy Filters", 1),
            entry("COOKIES", "Cookie Notices", 2),
            entry("REGION", "A Region", 3),
            entry(SWITCHED[0].0, "Facebook Embeds", 4),
            // Turned on for another system only, and never by a profile here.
            entry("IOS", "iOS Filters", 3),
            // Brave leaves out an entry whose key it cannot read.
            json!({"uuid": "KEYLESS", "title": "No Key", "default_enabled": true}),
        ];
        for list in &mut lists[..3] {
            list["default_enabled"] = json!(true);
        }
        lists[0]["hidden"] = json!(true);
        lists[1]["hidden"] = json!(true);
        lists[5]["default_enabled"] = json!(true);
        lists[5]["platforms"] = json!(["IOS"]);
        json!(lists)
    }

    struct Prepared {
        root: tempfile::TempDir,
    }

    impl Prepared {
        fn new() -> Self {
            let prepared = Self {
                root: tempfile::tempdir().unwrap(),
            };
            prepared.catalog(&brave_catalog().to_string());
            for key in [0, 1, 2, 4] {
                prepared.list(key);
            }
            prepared
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn catalog(&self, text: &str) {
            self.write(&format!("lists/{CATALOG}/1.0.3/list_catalog.json"), text);
        }

        fn list(&self, key: usize) {
            let component = component_id(KEYS[key]).unwrap();
            self.write(&format!("lists/{component}/1.0.1/manifest.json"), "{}");
            self.write(&format!("lists/{component}/1.0.1/list.txt"), "||a.test^");
        }

        fn state(&self, state: Value) {
            self.write("profile/Local State", &state.to_string());
        }

        fn check(&self) -> Result<OwnFilters, String> {
            check(
                &self.root.path().join("lists"),
                &self.root.path().join("profile"),
            )
        }

        fn refused(&self, cause: &str) {
            let answer = self.check().unwrap_err();
            assert!(answer.contains(cause), "{answer}");
            assert!(answer.contains("start without filter lists"), "{answer}");
        }
    }

    const NONE: OwnFilters = OwnFilters {
        custom_filters: 0,
        subscribed_lists: 0,
    };

    #[test]
    fn a_component_id_is_chromiums() {
        // Both as Brave's public catalog has them for its default list.
        let key = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAsD/B/MGdz0gh7WkcFARnZTBX9KAw2fuGeogijoI+fET38IK0L+P/trCT2NshqhRNmrDpLzV2+Dmes6PvkA+OdQkUV6VbChJG+baTfr3Oo5PdE0WxmP9Xh8XD7p85DQrk0jJilKuElxpK7Yq0JhcTSc3XNHeTwBVqCnHwWZZ+XysYQfjuDQ0MgQpS/s7U04OZ63NIPe/iCQm32stvS/pEya7KdBZXgRBQ59U6M1n1Ikkp3vfECShbBld6VrrmNrl59yKWlEPepJ9oqUc2Wf2Mq+SDNXROG554RnU4BnDJaNETTkDTZ0Pn+rmLmp1qY5Si0yGsfHkrv3FS3vdxVozOPQIDAQAB";
        assert_eq!(
            component_id(key).as_deref(),
            Some("iodkpdagapdfkphljnddpjlldadblomo")
        );
        assert_eq!(component_id("not base64!"), None);
    }

    #[test]
    fn a_complete_folder_blocks_in_a_new_profile() {
        let prepared = Prepared::new();
        assert_eq!(prepared.check(), Ok(NONE));
        // Brave starts with its defaults on a settings file it cannot read as JSON.
        prepared.write("profile/Local State", "half a fi");
        prepared.write("profile/Default/Preferences", "");
        assert_eq!(prepared.check(), Ok(NONE));
    }

    #[test]
    fn a_catalog_that_does_not_turn_the_default_list_on_is_refused() {
        let prepared = Prepared::new();
        prepared.catalog("not a catalog");
        prepared.refused("a catalog of filter lists that is not JSON");
        for nameless in ["[]", "{}", r#"[{"uuid":"default"}]"#] {
            prepared.catalog(nameless);
            prepared.refused("does not name Brave's default list");
        }
        let mut catalog = brave_catalog();
        catalog[0]["default_enabled"] = json!(false);
        prepared.catalog(&catalog.to_string());
        prepared.refused("names Brave's default list and does not enable it");
        catalog[0]["default_enabled"] = json!(true);
        catalog[0]["platforms"] = json!(["IOS", "ANDROID"]);
        prepared.catalog(&catalog.to_string());
        prepared.refused("has Brave's default list for IOS, ANDROID only");
        catalog[0]["platforms"] = json!(["IOS", PLATFORM]);
        prepared.catalog(&catalog.to_string());
        assert_eq!(prepared.check(), Ok(NONE));
    }

    #[test]
    fn a_profile_that_does_not_block_is_refused() {
        let prepared = Prepared::new();
        let off = json!({"brave":{"ad_block":{"regional_filters":{"default":{"enabled":false}}}}});
        prepared.state(off);
        assert_eq!(
            prepared.check(),
            Ok(NONE),
            "Brave ignores it for a hidden list"
        );
        let mut catalog = brave_catalog();
        catalog[0]["hidden"] = json!(false);
        prepared.catalog(&catalog.to_string());
        prepared.refused("The browser profile turned Brave's default filter list off");

        let prepared = Prepared::new();
        let sites = |pattern: &str, setting: i64| {
            json!({"profile":{"content_settings":{"exceptions":{
                "shieldsAds":{pattern:{"setting":setting}}}}}})
            .to_string()
        };
        prepared.write("profile/Default/Preferences", &sites("*,*", 1));
        prepared.refused("disabled for every site");
        for blocks in [sites("*,*", 2), sites("[*.]a.test,*", 1)] {
            prepared.write("profile/Default/Preferences", &blocks);
            assert_eq!(prepared.check(), Ok(NONE), "{blocks}");
        }
    }

    #[test]
    fn a_folder_without_a_list_the_profile_turns_on_is_refused_by_name() {
        let prepared = Prepared::new();
        let region = component_id(KEYS[3]).unwrap();
        let choices = |choices: Value| json!({"brave":{"ad_block":{"regional_filters":choices}}});
        prepared.state(choices(json!({"REGION":{"enabled":true}})));
        prepared.refused("lacks 1 of the filter lists");
        prepared.refused(&format!("Missing: A Region ({region})."));
        prepared.list(3);
        assert_eq!(prepared.check(), Ok(NONE));

        let folder = |key: usize| {
            let component = component_id(KEYS[key]).unwrap();
            prepared.root.path().join("lists").join(component)
        };
        std::fs::remove_file(folder(1).join("1.0.1/list.txt")).unwrap();
        std::fs::remove_dir_all(folder(2)).unwrap();
        std::fs::remove_dir_all(folder(4)).unwrap();
        prepared.refused("lacks 3 of the filter lists");
        prepared.list(1);
        // Lists the profile turned off are not waited for.
        let mut state = choices(json!({"COOKIES":{"enabled":false}}));
        prepared.state(state.clone());
        prepared.refused("Missing: Facebook Embeds (");
        state["brave"]["shields"] = json!({"fb_embed_default": false});
        prepared.state(state);
        assert_eq!(prepared.check(), Ok(NONE));
    }

    #[test]
    fn the_filters_of_the_profile_are_counted() {
        let prepared = Prepared::new();
        let text = "||a.test^\n\n  ! a comment\r\n# a comment\n[Adblock Plus 2.0]\n##.ad\na.test##.ad\n!\n/x/\n";
        prepared.state(json!({"brave":{"ad_block":{
            "custom_filters": text,
            "list_subscriptions": {
                "https://a.test/list": {"enabled": true},
                "https://b.test/list": {"enabled": false},
                "https://c.test/list": {"enabled": true},
                "https://not-downloaded.test/list": {"enabled": true}}}}}));
        for folder in [
            // printf %s https://a.test/list | openssl dgst -sha256 -binary | base64 | tr +/ -_
            "e7n_3gOlGgHFR_xn-Cli6fk7JcK0ZDLEV0sRG-7oei4=",
            "g3Tzy9XiLQVbcQ-WBhsqJzRd1kYZ_CynOABjAYt3jx0=",
            "u5aNMZRRm5SxQFNfnKCX075x8HIH9LtikLR00Gyvv80=",
        ] {
            let text =
                format!("profile/Default/FilterListSubscriptionCache/{folder}/list_text.txt");
            prepared.write(&text, "||a.test^");
        }
        assert_eq!(
            prepared.check(),
            Ok(OwnFilters {
                custom_filters: 4,
                subscribed_lists: 2
            })
        );
    }

    #[test]
    fn settings_that_cannot_be_read_are_not_taken_for_defaults() {
        let prepared = Prepared::new();
        std::fs::create_dir_all(prepared.root.path().join("profile/Local State")).unwrap();
        prepared.refused("so whether Shields would block in this browser profile is not known");
    }
}
