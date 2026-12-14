//! A stand-in capture broker that holds the writer guard and answers on the
//! session socket, and the capture action helper.
use super::{Server, assert_contract_response};
use serde_json::Value;
use std::path::Path;

/// What the backend observes of a running native event broker: its
/// exclusive lifetime lock on the event store guard, and its socket.
#[cfg(unix)]
pub(crate) struct FakeBroker {
    socket: std::path::PathBuf,
    listener: Option<std::os::unix::net::UnixListener>,
    guard: Option<std::fs::File>,
}

#[cfg(unix)]
impl FakeBroker {
    pub(crate) fn start(store_root: &Path, socket: &Path) -> Self {
        use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
        let path = store_root.join("events.jsonl.reb-lock-v1");
        std::fs::write(&path, b"REB_EVIDENCE_GUARD_V1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let guard = std::fs::File::open(&path).unwrap();
        assert_eq!(
            unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        Self {
            socket: socket.to_owned(),
            listener: Some(std::os::unix::net::UnixListener::bind(socket).unwrap()),
            guard: Some(guard),
        }
    }
    /// The broker's own shutdown path unlinks its socket before it exits.
    pub(crate) fn exit(&mut self) {
        self.listener = None;
        let _ = std::fs::remove_file(&self.socket);
        self.release();
    }
    /// A killed broker releases its lock and leaves its socket behind.
    pub(crate) fn kill(&mut self) {
        self.release();
    }
    /// A broker's exit frees its lock at once. In this shared test process,
    /// another test's child can hold a copy of the descriptor until its exec,
    /// so dropping the file alone can keep the capture reading as running.
    fn release(&mut self) {
        use std::os::fd::AsRawFd;
        if let Some(guard) = self.guard.take() {
            assert_eq!(unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_UN) }, 0);
        }
    }
}

#[cfg(unix)]
pub(crate) async fn capture_action(server: &Server, body: Value, status: u16) -> Value {
    let response = server.action("/api/capture/actions", body).await;
    serde_json::from_slice(
        &assert_contract_response(response, "post", "/api/capture/actions", status).await,
    )
    .unwrap()
}
