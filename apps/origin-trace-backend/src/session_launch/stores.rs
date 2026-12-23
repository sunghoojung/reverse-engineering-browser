//! Where a session keeps what outlives it (`protocol/http-api.md`, "Which
//! stores a session uses"). The launcher decides which names, comments and
//! saved API collection belong to a session root and prints them; this module
//! reads them from its log, and decides the agent sessions' own folder.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The launcher's lines before its ready line, and the names the start answer
/// gives them.
const LINES: [(&str, &str); 4] = [
    ("Names and comments: ", "names_and_comments"),
    ("Saved API collection: ", "api_collection"),
    ("Saved invocation sites: ", "invocation_sites"),
    ("Browser profile folder: ", "browser_profile"),
];
const NOT_USED_LINE: &str = "Not used: ";

/// The folder agent sessions share: their saved invocation sites, their
/// browser profile and each start's private files. It is never the app's: a
/// researcher's saved sites arm the app's captures, and an agent can use the
/// sign-ins of this profile. A session root the caller named has it inside, so
/// that a session with a root of its own writes nowhere else.
pub(super) fn agent_folder(home: &Path, named_root: Option<&Path>) -> PathBuf {
    match named_root {
        Some(root) => root.join("agent-sessions"),
        None => home.join(".config/origin-trace/agent-sessions"),
    }
}

/// Whether two paths name one folder, however they are written.
pub(super) fn same_folder(left: &Path, right: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    left == right || real(left) == real(right)
}

pub(super) fn saved_sites(agent_folder: &Path) -> PathBuf {
    agent_folder.join("js-invocation-sites-v1.json")
}

pub(super) fn browser_profiles(agent_folder: &Path) -> PathBuf {
    agent_folder.join("research-profiles")
}

/// The stores this session uses, as the launcher printed them. Null when it
/// printed none, such as a launcher of an older build: then they are unknown.
pub(super) fn reported(log: &str) -> Value {
    let mut stores = json!({});
    for (line, name) in LINES {
        if let Some(path) = log.lines().find_map(|text| text.strip_prefix(line)) {
            stores[name] = json!(path);
        }
    }
    let not_used = log
        .lines()
        .filter_map(|text| text.strip_prefix(NOT_USED_LINE))
        .collect::<Vec<_>>();
    if !not_used.is_empty() {
        stores["not_used"] = json!(not_used);
    }
    if stores == json!({}) {
        return Value::Null;
    }
    stores
}
