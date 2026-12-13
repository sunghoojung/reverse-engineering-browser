//! Publishes the analysis document chain: the analysis, the opcode workspace
//! naming its digest, and the host links naming the workspace digest.
use super::{Documents, canonical};
use crate::error::{Error, Result};
use std::path::Path;

/// Analysis, then the workspace naming its digest, then host links naming
/// the workspace digest.
pub(super) const CHAIN: [&str; 3] = [
    "analysis/vm-analysis-v1.json",
    "analysis/vm-opcode-workspace-v2.json",
    "analysis/vm-host-links-v1.json",
];

impl Documents {
    /// The chain document at `index` and everything derived from it are
    /// unavailable. The analysis itself stays served from memory.
    fn fail_from(&mut self, index: usize, error: Error) {
        if index == 1 {
            self.opcode_workspace = Err(error.clone());
        }
        self.host_links = Err(error);
    }
}

/// Removes a dependant before its source changes. A directory in its place is
/// no document a reader could join; the later write reports it.
fn remove_dependant(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => Ok(false),
        Ok(_) => std::fs::remove_file(path).map(|()| true),
    }
}

/// One cooperative writer at a time, the backend or the CLI, publishes the
/// chain. Dependants are removed before their source is replaced and written
/// after it, so a crash or failed write leaves a prefix of the chain whose
/// digest links all hold, never a document naming a replaced source. A
/// dependant that cannot be written or removed is reported as unavailable,
/// with everything derived from it; the analysis is still served.
pub(super) fn publish(
    root: &Path,
    documents: &mut Documents,
    write: &mut dyn FnMut(&Path, &mut dyn std::io::Read) -> Result<()>,
) -> Result<()> {
    let paths = CHAIN.map(|name| root.join(name));
    #[cfg(unix)]
    let _lease = chain_lease(&paths[0])?;
    let mut removed = false;
    for index in [2, 1] {
        match remove_dependant(&paths[index]) {
            Ok(gone) => removed |= gone,
            Err(error) => {
                // Replacing its source would leave this stale document naming
                // a replaced one, so the previous chain stays as it was.
                documents.fail_from(
                    index,
                    Error::new(
                        500,
                        format!(
                            "The previous {} could not be removed, so the VM analysis documents were not replaced: {error}",
                            CHAIN[index]
                        ),
                    ),
                );
                return Ok(());
            }
        }
    }
    if removed && let Some(directory) = paths[0].parent() {
        std::fs::File::open(directory)?.sync_all()?;
    }
    write(&paths[0], &mut documents.analysis.reader())?;
    for index in [1, 2] {
        let document = if index == 1 {
            &documents.opcode_workspace
        } else {
            &documents.host_links
        };
        // An unavailable document has no written dependant either.
        let Ok(value) = document else { break };
        if let Err(error) =
            canonical(value).and_then(|bytes| write(&paths[index], &mut bytes.as_slice()))
        {
            documents.fail_from(index, error);
            break;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn chain_lease(path: &Path) -> Result<crate::workspace_lease::Lease> {
    // Publication itself takes milliseconds. Wait briefly for another
    // writer rather than refusing a read that has already recomputed.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match crate::workspace_lease::Lease::acquire(path) {
            Err(error) if error.status == 409 => {
                if std::time::Instant::now() >= deadline {
                    return Err(crate::error::Error::conflict(
                        "VM analysis documents are being published by another process; retry",
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
}
