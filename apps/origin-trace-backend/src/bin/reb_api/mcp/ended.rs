//! The session a connection goes on reading once it is over. Its own backend
//! stops with it, so another one is opened over its files at the first call
//! that needs one, and goes when the last call and the connection are done.
use super::super::endpoint::McpEndpointGuard;
use super::session::Session;
use std::sync::Arc;

/// How long a call waits for a session to be stored. It is shorter than the
/// shortest patience of the clients in use.
#[cfg(unix)]
const STORED: std::time::Duration = std::time::Duration::from_secs(20);

pub(super) struct Ended {
    pub(super) session: Arc<Session>,
    /// The backend over its files, once it was asked for. Several calls may need
    /// it at once, and one of them opens it.
    #[cfg(unix)]
    stored: tokio::sync::Mutex<Option<origin_trace_backend::session_launch::Stored>>,
}

/// Why an ended session cannot be read.
pub(super) enum Refused {
    /// It is still being stored and checked: the same call works later.
    #[cfg(unix)]
    Ending(String),
    Failed(String),
}

impl Ended {
    pub(super) fn of(session: Arc<Session>) -> Self {
        Self {
            session,
            #[cfg(unix)]
            stored: tokio::sync::Mutex::new(None),
        }
    }

    /// The backend that answers from its files, with `guard` bound to it. One that
    /// is gone is opened again: the files are still there.
    #[cfg(unix)]
    pub(super) async fn open(&self, guard: &mut McpEndpointGuard) -> Result<String, Refused> {
        let started = self.session.started();
        // Nothing is held here, so that calls sent together wait at the same time.
        if !started.is_over(STORED).await {
            return Err(Refused::Ending(self.session.ending()));
        }
        let mut stored = self.stored.lock().await;
        if let Some(open) = &*stored {
            guard.rebind(open.endpoint_file.clone(), open.instance_id.clone());
            if guard.verify_endpoint(&open.endpoint).is_ok() {
                return Ok(open.endpoint.clone());
            }
        }
        *stored = None;
        let open = started
            .reopen()
            .await
            .map_err(|error| Refused::Failed(self.session.unreadable(&error)))?;
        guard.rebind(open.endpoint_file.clone(), open.instance_id.clone());
        Ok(stored.insert(open).endpoint.clone())
    }

    #[cfg(not(unix))]
    pub(super) async fn open(&self, _: &mut McpEndpointGuard) -> Result<String, Refused> {
        Err(Refused::Failed(super::session::UNBOUND.to_owned()))
    }
}
