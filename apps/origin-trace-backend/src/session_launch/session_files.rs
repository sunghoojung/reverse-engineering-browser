//! The private files a session starts from: its directory, the Wasm module
//! allowlist Brave reads, and the invocation site file it arms.

use super::StartOptions;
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

/// The sites of the file a start names.
pub(super) fn named_sites(path: &Path) -> Result<Vec<js_invocation_sites::Site>, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("js_invocation_sites cannot be read: {error}"))?;
    let sites = std::str::from_utf8(&bytes)
        .ok()
        .and_then(js_invocation_sites::parse_sites_file);
    sites.ok_or_else(|| "js_invocation_sites is not a native-js-invocation-sites-v1 file: canonical JSON naming at least one distinct function-entry site. resolve_js_invocation_site returns exact site entries.".into())
}

/// The site file this session arms, as a private copy. A named file is armed
/// as it is for the whole session. The agent sessions' saved set, even an
/// empty one, starts as that copy and the session's backend then follows the
/// saved set, rewriting the copy as a slot table the browser applies while
/// it runs. The saved set is `saved_sites`. Returns the copy, how many sites it names, and whether the
/// session follows the saved set.
pub(super) fn invocation_sites(
    options: &StartOptions,
    saved_sites: &Path,
    agent: &Path,
) -> Result<Option<(PathBuf, usize, bool)>, String> {
    let sites = if options.js_invocation_saved_sites {
        let saved = js_invocation_sites::Store::new(saved_sites.to_path_buf())
            .load()
            .map_err(|error| {
                format!(
                    "The agent's saved invocation sites cannot be read: {}",
                    error.message
                )
            })?;
        saved.into_iter().map(|saved| saved.site).collect()
    } else if let Some(path) = &options.js_invocation_sites {
        named_sites(path)?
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
