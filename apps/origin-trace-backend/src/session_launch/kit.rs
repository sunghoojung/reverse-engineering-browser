//! Finds the launcher and helper set that belong with this `reb-api` build:
//! an operator override, the packaged app, or a checkout build.

use std::path::{Path, PathBuf};

/// The launcher and helper set that belong with this `reb-api` build.
pub(super) struct Kit {
    pub(super) script: PathBuf,
    pub(super) env: Vec<(&'static str, PathBuf)>,
    pub(super) sessions_root: PathBuf,
    pub(super) brave: Option<PathBuf>,
}

impl Kit {
    /// The path the launcher would be given under this name: the kit's own, else
    /// the environment's.
    pub(super) fn named(&self, name: &str) -> Option<PathBuf> {
        let own = self.env.iter().find(|(known, _)| *known == name);
        own.map(|(_, path)| path.clone()).or_else(|| {
            std::env::var_os(name)
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
        })
    }

    /// The backend the launcher runs, with its default from `options.sh`.
    pub(super) fn backend(&self) -> PathBuf {
        self.named("REB_ORIGIN_TRACE_BACKEND").unwrap_or_else(|| {
            let root = self.script.parent().and_then(Path::parent);
            root.unwrap_or(Path::new(""))
                .join("apps/origin-trace-backend/target/debug/origin-trace-backend")
        })
    }
}

pub(super) fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is required to start a live session".into())
}

pub(super) fn kit() -> Result<Kit, String> {
    let executable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|error| format!("Cannot locate this reb-api build: {error}"))?;
    let directory = executable
        .parent()
        .ok_or("Cannot locate this reb-api build")?;
    if let Some(script) = std::env::var_os("REB_LIVE_SESSION_SCRIPT") {
        let root = std::env::var_os("REB_LIVE_SESSION_ROOT")
            .map(PathBuf::from)
            .ok_or("REB_LIVE_SESSION_SCRIPT also needs REB_LIVE_SESSION_ROOT")?;
        return Ok(Kit {
            script: PathBuf::from(script),
            env: Vec::new(),
            sessions_root: root,
            brave: None,
        });
    }
    // Packaged: <App>.app/Contents/MacOS/OriginTraceAPI beside the helpers.
    let resources = directory.join("../Resources/run-live-session.sh");
    if directory.ends_with("Contents/MacOS") && resources.is_file() {
        let bundle = directory
            .parent()
            .and_then(Path::parent)
            .ok_or("Cannot locate the Origin Trace app bundle")?
            .to_path_buf();
        let support = home()?.join("Library/Application Support/Origin Trace");
        let helper = |name: &str| directory.join(name);
        let sibling = bundle
            .parent()
            .map(|parent| {
                parent
                    .join("Brave Browser Development.app/Contents/MacOS/Brave Browser Development")
            })
            .filter(|path| path.is_file());
        return Ok(Kit {
            script: resources,
            env: vec![
                ("REB_BROKER_BINARY", helper("OriginTraceEventBroker")),
                (
                    "REB_ARTIFACT_RECEIVER_BINARY",
                    helper("OriginTraceArtifactReceiver"),
                ),
                ("REB_RECORDER_BINARY", helper("OriginTraceRecorder")),
                (
                    "REB_RECORDING_VERIFY_BINARY",
                    helper("OriginTraceRecordingVerify"),
                ),
                ("REB_DECODER_BINARY", helper("OriginTraceDecoder")),
                ("REB_DEOBFUSCATOR_WORKER", helper("OriginTraceDeobfuscator")),
                ("REB_ORIGIN_TRACE_BACKEND", helper("OriginTraceBackend")),
                ("REB_VM_ANALYZER", helper("OriginTraceVMAnalyzer")),
                ("REB_ORIGIN_TRACE_APP", bundle),
                (
                    "REB_API_COLLECTION_STORE",
                    support.join("api-collection-v1.json"),
                ),
                (
                    "REB_LOCAL_ANALYST_STORE",
                    support.join("local-analyst-workspace-v1.json"),
                ),
                (
                    "REB_BRAVE_CACHE_ROOT",
                    home()?.join("Library/Caches/Origin Trace/sessions/live"),
                ),
            ],
            sessions_root: support.join("sessions/live"),
            brave: sibling,
        });
    }
    // Checkout: apps/origin-trace-backend/target/<profile>/reb-api.
    for ancestor in directory.ancestors().take(6) {
        let script = ancestor.join("scripts/run-live-session.sh");
        if script.is_file() && ancestor.join("AGENTS.md").is_file() {
            return Ok(Kit {
                script,
                env: Vec::new(),
                sessions_root: ancestor.join("build/sessions/live"),
                brave: None,
            });
        }
    }
    Err("No run-live-session.sh belongs with this reb-api build. Use the reb-api inside Origin Trace.app or a checkout build, or set REB_LIVE_SESSION_SCRIPT to a launcher with its live-session folder beside it.".into())
}
