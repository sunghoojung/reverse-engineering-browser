//! The processes a Console session owns. Each runs in its own process group
//! and is killed with it, and the bridge's authenticated socket and token are
//! created here.
use super::{
    Inner,
    session::{ConsoleDir, Session},
};
use crate::error::{Code, Error, Result};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};
use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};

// Own both process groups, including Chromium descendants. kill_on_drop alone
// stops only the immediate process and can leave renderer/profile owners alive.
pub(super) struct OwnedProcess {
    pub(super) child: Child,
    group: i32,
}
impl OwnedProcess {
    pub(super) fn spawn(command: &mut Command) -> Result<Self> {
        let child = command
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .map_err(|_| {
                Error::new(503, "Native console process could not start")
                    .with_code(Code::DependencyUnavailable)
            })?;
        let group = i32::try_from(
            child
                .id()
                .ok_or_else(|| Error::new(503, "Native process ID unavailable"))?,
        )
        .map_err(|_| Error::new(503, "Native process ID is out of range"))?;
        Ok(Self { child, group })
    }
    pub(super) async fn stop(&mut self) {
        if self.group > 0 {
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
        }
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        self.group = 0;
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if self.group > 0 {
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
        }
    }
}

impl Inner {
    pub(super) async fn spawn_bridge(&self, directory: &Path) -> Result<BridgeProcess> {
        let mut random = [0u8; 40];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let token = directory.join("token");
        let mut token_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token)?;
        token_file.write_all(format!("{}\n", hex::encode(&random[..32])).as_bytes())?;
        let id = u64::from_le_bytes(random[32..].try_into().unwrap())
            .max(1)
            .to_string();
        let socket = directory.join("console.sock");
        let mut helper = Command::new(&self.helper);
        helper
            .args(["--bridge", "--socket"])
            .arg(&socket)
            .arg("--token-file")
            .arg(&token)
            .arg("--session")
            .arg(&id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut bridge = OwnedProcess::spawn(&mut helper)?;
        let input = bridge
            .child
            .stdin
            .take()
            .ok_or_else(|| Error::new(503, "Native console input unavailable"))?;
        let output = bridge
            .child
            .stdout
            .take()
            .ok_or_else(|| Error::new(503, "Native console output unavailable"))?;
        Ok(BridgeProcess {
            id,
            bridge,
            input,
            output,
            socket,
            token,
        })
    }
}

pub(super) struct BridgeProcess {
    pub(super) id: String,
    bridge: OwnedProcess,
    input: ChildStdin,
    output: ChildStdout,
    pub(super) socket: PathBuf,
    pub(super) token: PathBuf,
}
impl BridgeProcess {
    pub(super) fn session(self, directory: ConsoleDir, live: bool) -> Session {
        Session {
            binding_id: self.id.clone(),
            id: self.id,
            bridge: self.bridge,
            browser: None,
            input: Arc::new(Mutex::new(self.input)),
            output: self.output,
            directory,
            next_request: 1,
            poisoned: false,
            late: None,
            busy: false,
            live,
            live_target: None,
            stale_target: None,
            native_targets: BTreeSet::new(),
            accessed_targets: BTreeSet::new(),
            document_start: false,
            stop_answered: false,
            document_start_armed: false,
            watch: None,
            watch_unknown: None,
            kept: None,
            listing: Value::Null,
        }
    }
    pub(super) async fn stop(mut self) {
        self.bridge.stop().await;
    }
}
