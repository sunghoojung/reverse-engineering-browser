//! The live capture's Console binding: publishing it for the capture
//! browser, the handshake that waits for that browser's first answer, and how
//! a session or binding ends. The capture browser connects its binding once,
//! so a lost binding stays lost until the capture restarts.
use super::{
    Inner,
    process::BridgeProcess,
    session::{ConsoleDir, Session},
};
use crate::{error::Result, worker};
use std::{
    ffi::CString,
    io::Write,
    os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

// The live capture's Console binding. The capture browser connects to its
// bridge once, at launch, and the bridge accepts one connection, so a lost
// binding cannot be re-armed: it stays lost until the capture restarts. A loss
// is entered only through `Inner::lose`, which records why for state reads.
pub(super) enum LiveBridge {
    // No binding was published for this capture.
    Absent,
    // Published. The handshake task owns the bridge until the capture browser
    // answers its first document listing.
    Connecting,
    // Answered and idle, ready for `connect_live`.
    Ready(Box<Session>),
    // Lent to the Console connection in `Inner::session`. A Stop that confirms
    // its cleanup hands it back as `Ready`.
    Connected,
    // Ended. The reason completes `lost_message`.
    Lost(&'static str),
}
impl LiveBridge {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Connecting => "connecting",
            Self::Ready(_) => "ready",
            Self::Connected => "connected",
            Self::Lost(_) => "lost",
        }
    }
}

impl Inner {
    // Ending a live binding closes its wire connection, and the browser drops
    // the armed set once it notices. That is not a confirmed clear, so it is
    // recorded rather than reported as an idle experiment.
    pub(super) async fn retire(&self, session: Session) {
        if session.live && session.document_start_armed {
            self.document_start_unconfirmed
                .store(true, Ordering::Relaxed);
        }
        session.stop().await;
    }
    // A session that can no longer be used. A live one takes its binding with
    // it, because the capture browser never connects another.
    pub(super) async fn end(&self, session: Session, why: &'static str) {
        if session.live {
            let mut live = self.live.lock().await;
            self.lose(&mut live, Some(session), why).await;
        } else {
            self.retire(session).await;
        }
    }
    pub(super) async fn lose(
        &self,
        live: &mut LiveBridge,
        session: Option<Session>,
        why: &'static str,
    ) {
        if let LiveBridge::Ready(ready) = std::mem::replace(live, LiveBridge::Lost(why)) {
            self.retire(*ready).await;
        }
        if let Some(session) = session {
            self.retire(session).await;
        }
    }
    pub(super) async fn stop(&self) {
        let handshake = self.handshake.lock().unwrap().take();
        if let Some(handshake) = handshake {
            handshake.abort();
        }
        // A running command holds the session until it returns. Stop it, and
        // wait no longer than the browser's own Stop deadline: processes left
        // with the action are killed when it is dropped at exit.
        let _ = self.stop_running(None).await;
        if let Ok(mut guard) =
            tokio::time::timeout(Duration::from_secs(10), self.session.lock()).await
            && let Some(session) = guard.take()
        {
            session.stop().await;
        }
        let mut live = self.live.lock().await;
        if !matches!(*live, LiveBridge::Absent)
            && let LiveBridge::Ready(session) =
                std::mem::replace(&mut *live, LiveBridge::Lost(LOST_STOPPED))
        {
            session.stop().await;
        }
    }
    pub(super) async fn arm_live_bridge(self: &Arc<Self>) {
        let Some(directory) = self.live_directory.clone() else {
            return;
        };
        if !private_directory(&directory) {
            return;
        }
        // Exactly one marker describes this arm, even in a reused directory,
        // so the launcher never reads an earlier backend's binding.
        let _ = std::fs::remove_file(directory.join("binding"));
        let _ = std::fs::remove_file(directory.join("binding.absent"));
        if !worker::executable(&self.helper) {
            write_absent(&directory);
            return;
        }
        // Capture paths can exceed sockaddr_un.sun_path, especially beneath
        // macOS Application Support. Publish the binding there, but keep the
        // authenticated socket and token in a short, privately owned directory.
        let transport = match tempfile::Builder::new()
            .prefix("reb-console-live.")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
        {
            Ok(directory) => directory,
            Err(_) => {
                write_absent(&directory);
                return;
            }
        };
        let bridge = match self.spawn_bridge(transport.path()).await {
            Ok(bridge) => bridge,
            Err(_) => {
                write_absent(&directory);
                return;
            }
        };
        if !wait_for_socket(&bridge.socket).await || write_binding(&directory, &bridge).is_err() {
            bridge.stop().await;
            write_absent(&directory);
            return;
        }
        self.handshake(bridge.session(ConsoleDir::Live(transport), true))
            .await;
    }
    // The capture browser launches only after it reads the binding, so its
    // first answer can take as long as browser startup. That wait happens here,
    // never in a state read or an action.
    pub(super) async fn handshake(self: &Arc<Self>, mut session: Session) {
        *self.live.lock().await = LiveBridge::Connecting;
        let inner = self.clone();
        let task = tokio::spawn(async move {
            let mut listed = session.list_live().await;
            // A page that opens with a dialog holds up the first answer too.
            while listed.is_err() && session.late.is_some() && session.ended().is_none() {
                listed = session.list_live().await;
            }
            let mut live = inner.live.lock().await;
            if !matches!(*live, LiveBridge::Connecting) {
                session.stop().await;
            } else if listed.is_ok() {
                *live = LiveBridge::Ready(Box::new(session));
            } else {
                inner.lose(&mut live, Some(session), LOST_HANDSHAKE).await;
            }
        });
        *self.handshake.lock().unwrap() = Some(task.abort_handle());
    }
}

pub(super) const LIVE_CAPTURE_MESSAGE: &str =
    "These documents come from the live capture. A second browser profile is not opened.";

pub(super) const LIVE_CONNECTING: &str = "Waiting for the capture browser to connect its Console binding. \
     Its documents appear here once it answers. No second browser profile is opened.";

pub(super) const LIVE_UNAVAILABLE: &str = "This capture runs without its Console: the Console helper is missing from this copy of Origin Trace, or \
     it could not start. Releases from v0.3.2 on include it, so install Origin Trace again and start a new capture. \
     Recording is not affected, and no second browser profile was launched.";

// Why a live binding ended, completing `lost_message`.
pub(super) const LOST_EXCHANGE: &str =
    "a native exchange failed or timed out, and an ambiguous pipe is never reused";
pub(super) const LOST_HANDSHAKE: &str =
    "the capture browser did not answer its first document listing";
pub(super) const LOST_EXITED: &str = "its bridge process exited";
pub(super) const LOST_CLEANUP: &str = "live value cleanup was not confirmed";
pub(super) const LOST_DOCUMENT_START: &str =
    "the capture browser did not confirm clearing document-start scripts";
const LOST_STOPPED: &str = "the backend stopped";

pub(super) fn lost_message(why: &str) -> String {
    format!(
        "The live capture's Console binding ended: {why}. The capture browser connects its binding once, \
         so restart the capture to use the live Console again. No second browser profile was launched."
    )
}

fn private_directory(path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_dir() || metadata.permissions().mode() & 0o777 != 0o700 {
        return false;
    }
    let Ok(path) = CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    let mut info = unsafe { std::mem::zeroed::<libc::stat>() };
    unsafe { libc::lstat(path.as_ptr(), &mut info) == 0 && info.st_uid == libc::geteuid() }
}

fn write_absent(directory: &Path) {
    let path = directory.join("binding.absent");
    if path.exists() {
        return;
    }
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
}

fn write_binding(directory: &Path, bridge: &BridgeProcess) -> Result<()> {
    let temporary = directory.join(format!("binding.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(
        format!(
            "{}\n{}\n{}\n",
            bridge.id,
            bridge.socket.display(),
            bridge.token.display()
        )
        .as_bytes(),
    )?;
    file.sync_all()?;
    std::fs::rename(temporary, directory.join("binding"))?;
    Ok(())
}

async fn wait_for_socket(path: &Path) -> bool {
    for _ in 0..100 {
        if std::fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket()) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}
