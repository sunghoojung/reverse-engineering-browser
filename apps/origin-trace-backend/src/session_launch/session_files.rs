//! The private files a session starts from: its directory, the Wasm module
//! allowlist Brave reads, and the invocation site file it arms.

use super::{StartOptions, agent_site_store};
use crate::js_invocation_sites;
use std::path::{Path, PathBuf};

pub(super) fn private_directory(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))
}

/// One lowercase digest per line. Brave reads this file; an empty list is not
/// written, which leaves every module admissible.
pub(super) fn wasm_module_allowlist_file(
    options: &StartOptions,
    agent: &Path,
) -> Result<Option<PathBuf>, String> {
    if options.wasm_module_allowlist.is_empty() {
        return Ok(None);
    }
    let path = agent.join("wasm-module-allowlist");
    let text = options
        .wasm_module_allowlist
        .iter()
        .map(|digest| format!("{}\n", digest.to_ascii_lowercase()))
        .collect::<String>();
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(text.as_bytes())
        })
        .map_err(|error| format!("Cannot write the Wasm module allowlist: {error}"))?;
    Ok(Some(path))
}

/// The site file this session arms, as a private copy. A named file is armed
/// as it is for the whole session. The agent sessions' saved set, even an
/// empty one, starts as that copy and the session's backend then follows the
/// saved set, rewriting the copy as a slot table the browser applies while
/// it runs. Returns the copy, how many sites it names, and whether the
/// session follows the saved set.
pub(super) fn invocation_sites(
    options: &StartOptions,
    home: &Path,
    agent: &Path,
) -> Result<Option<(PathBuf, usize, bool)>, String> {
    let sites = if options.js_invocation_saved_sites {
        let store = agent_site_store(home);
        let saved = js_invocation_sites::Store::new(store)
            .load()
            .map_err(|error| {
                format!(
                    "The agent's saved invocation sites cannot be read: {}",
                    error.message
                )
            })?;
        saved.into_iter().map(|saved| saved.site).collect()
    } else if let Some(path) = &options.js_invocation_sites {
        let bytes = std::fs::read(path)
            .map_err(|error| format!("js_invocation_sites cannot be read: {error}"))?;
        std::str::from_utf8(&bytes)
            .ok()
            .and_then(js_invocation_sites::parse_sites_file)
            .ok_or("js_invocation_sites is not a native-js-invocation-sites-v1 file: canonical JSON naming at least one distinct function-entry site. resolve_js_invocation_site returns exact site entries.")?
    } else {
        return Ok(None);
    };
    let text = if sites.is_empty() {
        js_invocation_sites::slot_table_file(&[])
    } else {
        js_invocation_sites::sites_file(&sites)
    }
    .map_err(|_| "The invocation site set cannot be written as a site file")?;
    let copy = agent.join("js-invocation-sites.json");
    crate::durable::write_private(&copy, text.as_bytes()).map_err(|error| {
        format!(
            "Cannot write the session's invocation site file: {}",
            error.message
        )
    })?;
    Ok(Some((copy, sites.len(), options.js_invocation_saved_sites)))
}
