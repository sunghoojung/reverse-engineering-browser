//! The contents the analysis has read: a session loads the same scripts in
//! navigation after navigation, and the next analysis of a grown store finds
//! the same ones again. Each is read, verified and analyzed once, and once
//! more only when its file is no longer the one that was read.
use super::{
    Runtime,
    artifact::{Content, analyze_content, artifact_result, work_limited},
    dispatch_shape::{Meter, Roles},
    failure,
};
use crate::{
    evidence,
    file_stamp::Stamp,
    vm_opcode::{self, Recovered},
};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    path::Path,
    rc::Rc,
};

/// Distinct contents whose analysis is kept for reuse. A session loads far
/// fewer contents than artifacts; past this many, the oldest is analyzed
/// again if it reappears.
const KEPT: usize = 1024;
/// Artifact bytes kept beside the analyses of contents that have a workspace,
/// which joins them with each artifact's own records.
const KEPT_BYTES: usize = 64 << 20;

/// One content as it is kept for the next artifact with the same bytes: its
/// analysis or failure, and its native JavaScript source key.
pub(super) struct Analyzed {
    pub(super) source: Option<([u8; 32], u32)>,
    outcome: std::result::Result<Content, (&'static str, String)>,
    pub(super) workspace: Option<Workspace>,
}

/// What the workspaces of a content's artifacts share.
pub(super) struct Workspace {
    pub(super) bytes: Vec<u8>,
    pub(super) roles: Option<Roles>,
    pub(super) recovered: Option<Recovered>,
}

impl Analyzed {
    pub(super) fn result(&self, artifact: &Value, context: &Runtime) -> Value {
        match &self.outcome {
            Ok(content) => artifact_result(artifact, content, context),
            Err((code, message)) => failure(artifact, code, message),
        }
    }

    fn read(root: &Path, artifact: &Value, keyed: bool) -> Self {
        let failed = |code, message| Self {
            source: None,
            outcome: Err((code, message)),
            workspace: None,
        };
        let bytes = match evidence::content(root, artifact, usize::MAX) {
            Ok(bytes) => bytes,
            Err(error) if error.status == 400 => {
                return failed("artifact-byte-limit", error.message);
            }
            Err(error) => return failed("artifact-integrity", error.message),
        };
        let source = (keyed && artifact["kind"] == "javascript")
            .then(|| vm_opcode::native_js::source_key(&bytes))
            .flatten()
            .map(|key| (key.sha256, key.length));
        let meter = Meter::new();
        let (mut content, roles) = match analyze_content(artifact, &bytes, &meter) {
            Ok(analyzed) => analyzed,
            Err(message) => {
                return Self {
                    source,
                    ..failed("malformed-artifact", message)
                };
            }
        };
        let workspace = content.has_workspace().then(|| Workspace {
            recovered: vm_opcode::recover(
                &bytes,
                &artifact_result(artifact, &content, &Runtime::default()),
                roles.as_ref(),
            ),
            roles,
            bytes,
        });
        // The workspace extraction spends the same artifact budget, and every
        // artifact of the content is told when it ran out.
        if meter.exhausted() {
            work_limited(&mut content.frontend["dispatch_classification"]);
        }
        Self {
            source,
            outcome: Ok(content),
            workspace,
        }
    }
}

struct Held {
    analyzed: Rc<Analyzed>,
    /// The content's file as it was read, none when there was none to read.
    stamp: Option<Stamp>,
    /// Whether a script's source key was asked for.
    keyed: bool,
    /// The analysis that last saw the file unchanged.
    seen: u64,
}

type Key = [String; 4];

#[derive(Default)]
pub(super) struct Contents {
    held: HashMap<Key, Held>,
    /// The oldest first.
    order: VecDeque<Key>,
    bytes: usize,
    analysis: u64,
    /// Contents read and analyzed so far.
    read: u64,
}

impl Contents {
    /// Begins another analysis, which looks at each file again.
    pub(super) fn begin(&mut self) {
        self.analysis += 1;
    }

    /// The analysis of an artifact's content. `keyed` asks for the source key
    /// of a script, which only native JavaScript records need.
    pub(super) fn of(&mut self, root: &Path, artifact: &Value, keyed: bool) -> Rc<Analyzed> {
        let key = ["kind", "sha256", "content_path", "byte_size"]
            .map(|field| artifact[field].to_string());
        let path = artifact["content_path"].as_str().unwrap_or("");
        let stamp = || {
            let metadata = std::fs::metadata(root.join(path)).ok()?;
            Some(Stamp::of(&metadata))
        };
        if let Some(held) = self.held.get_mut(&key)
            && (held.keyed || !keyed)
            && (held.seen == self.analysis || (held.stamp.is_some() && held.stamp == stamp()))
        {
            held.seen = self.analysis;
            return held.analyzed.clone();
        }
        self.forget(&key);
        self.read += 1;
        let held = Held {
            // Taken first, so a file replaced while it is read is read again.
            stamp: stamp(),
            analyzed: Rc::new(Analyzed::read(root, artifact, keyed)),
            keyed,
            seen: self.analysis,
        };
        let analyzed = held.analyzed.clone();
        self.bytes += size(&analyzed);
        if self.held.len() == KEPT {
            self.forget_oldest(|_| true);
        }
        while self.bytes > KEPT_BYTES && self.forget_oldest(|analyzed| size(analyzed) > 0) {}
        self.order.push_back(key.clone());
        self.held.insert(key, held);
        analyzed
    }

    #[cfg(test)]
    pub(super) fn read(&self) -> u64 {
        self.read
    }

    fn forget_oldest(&mut self, of: impl Fn(&Analyzed) -> bool) -> bool {
        let oldest = self
            .order
            .iter()
            .find(|key| self.held.get(*key).is_some_and(|held| of(&held.analyzed)))
            .cloned();
        oldest.inspect(|key| self.forget(key)).is_some()
    }

    fn forget(&mut self, key: &Key) {
        if let Some(held) = self.held.remove(key) {
            self.bytes -= size(&held.analyzed);
            self.order.retain(|other| other != key);
        }
    }
}

fn size(analyzed: &Analyzed) -> usize {
    analyzed
        .workspace
        .as_ref()
        .map_or(0, |workspace| workspace.bytes.len())
}
