//! One cooperative, repository-owned fixture. The cached public view is never a
//! command channel. In particular, inspecting or exporting it cannot dispatch.
use crate::error::{Cause, Code, Error, Reason, Result};
use serde_json::Value;
use std::{future::Future, io::Read, path::PathBuf, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    sync::{Mutex, mpsc, oneshot, watch},
    task::JoinHandle,
};

mod control;
mod model;
mod native;
mod owner;
mod validate;

pub use model::Decimal;

use control::{ControlRequest, TraceSelector};
use model::{Diagnostics, PublicView};
use native::{NativeReply, ProcessFactory, SpawnSpec, WireRequest};
use owner::Owner;

const SCHEMA: &str = "reb-owned-vm-debug-session-v1";
const MAGIC: u32 = 0x314d5652;
const BODY_LIMIT: usize = 2048;
const REPLY_LIMIT: usize = 32768;
const VIEW_LIMIT: usize = 1024 * 1024;
const STDERR_LIMIT: u64 = 8192;
const RUN_INTERVAL: Duration = Duration::from_millis(250);
const LIFETIME: Duration = Duration::from_secs(60);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(5);
const PCS: [u64; 10] = [0, 1, 2, 3, 4, 5, 6, 8, 10, 10];

type Exchange = Pin<Box<dyn Future<Output = Result<NativeReply>> + Send>>;
type Disposal<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}
struct MonotonicClock(tokio::time::Instant);
impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}
trait NativeChild: Send {
    fn exchange(&self, request: WireRequest) -> Exchange;
    fn dispose(&mut self) -> Disposal<'_>;
    fn diagnostics(&self) -> Diagnostics;
}
trait Factory: Send + Sync {
    fn available(&self) -> bool;
    fn spawn(&self, spec: &SpawnSpec) -> Result<(Box<dyn NativeChild>, String)>;
}
fn dependency() -> Error {
    Error::new(
        503,
        "Owned VM helper is unavailable or changed during admission",
    )
    .with_code(Code::DependencyUnavailable)
}
fn uncertain(cause: Cause) -> Error {
    Error::new(
        502,
        "Owned VM instruction outcome is unknown; reset the selected run",
    )
    .with_reason(Reason::uncertain(cause))
}
fn busy() -> Error {
    Error::conflict("Owned VM control is busy; inspect state before another command")
}

struct Envelope {
    request: ControlRequest,
    reply: oneshot::Sender<Result<Value>>,
}
/// One actor and eight queued messages total: seven ordinary slots and one
/// reserved quiescing slot. Pending controls do not hold a mutex around native
/// I/O. A Pause accepted during I/O is acknowledged only after that I/O settles.
pub struct OwnedVmDebugger {
    normal: mpsc::Sender<Envelope>,
    urgent: mpsc::Sender<Envelope>,
    published: watch::Receiver<PublicView>,
    shutdown: watch::Sender<bool>,
    owner: Mutex<Option<JoinHandle<Result<()>>>>,
}
impl OwnedVmDebugger {
    pub fn new(helper: PathBuf) -> Self {
        let mut nonce = [0u8; 16];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut nonce))
            .expect("Operating system random source");
        Self::with_factory(
            Arc::new(ProcessFactory { path: helper }),
            Arc::new(MonotonicClock(tokio::time::Instant::now())),
            hex::encode(nonce),
        )
    }
    fn with_factory(factory: Arc<dyn Factory>, clock: Arc<dyn Clock>, instance: String) -> Self {
        let (normal_tx, normal) = mpsc::channel(7);
        let (urgent_tx, urgent) = mpsc::channel(1);
        let (shutdown_tx, shutdown) = watch::channel(false);
        let available = factory.available();
        let (published, receiver) = watch::channel(PublicView {
            schema: SCHEMA,
            available,
            unavailable_reason: if available {
                None
            } else {
                Some("owned_vm_helper_unavailable")
            },
            backend_instance_id: instance.clone(),
            session: None,
            command_id: None,
            ack: None,
        });
        let owner = Owner {
            factory,
            clock,
            instance,
            normal,
            urgent,
            shutdown,
            published,
            session: None,
            child: None,
            exchange: None,
            pending: None,
            pause: None,
            next_session: 1,
            next_generation: 1,
        };
        Self {
            normal: normal_tx,
            urgent: urgent_tx,
            published: receiver,
            shutdown: shutdown_tx,
            owner: Mutex::new(Some(tokio::spawn(owner.run()))),
        }
    }
    pub async fn state(&self) -> Result<Value> {
        bounded_value(&self.published.borrow().clone())
    }
    pub async fn action_bytes(&self, bytes: &[u8]) -> Result<Value> {
        let request = ControlRequest::parse(bytes)?;
        let (reply, receive) = oneshot::channel();
        let urgent = request.action.urgent();
        let message = Envelope { request, reply };
        let sender = if urgent { &self.urgent } else { &self.normal };
        sender.try_send(message).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => {
                Error::new(409, "Owned VM control mailbox is full").with_code(Code::ResourceLimit)
            }
            mpsc::error::TrySendError::Closed(_) => {
                Error::new(503, "Owned VM owner has stopped").with_code(Code::DependencyUnavailable)
            }
        })?;
        // Cancellation drops only this receiver. Before admission, the owner
        // skips it; after admission, the owner completes or retires independently.
        receive.await.map_err(|_| {
            Error::new(503, "Owned VM owner stopped before replying")
                .with_reason(Reason::uncertain(Cause::Disconnected))
        })?
    }
    pub async fn trace(&self, query: &str) -> Result<Value> {
        let selected = TraceSelector::parse(query)?;
        let view = self.published.borrow().clone();
        let current = view
            .session
            .as_ref()
            .ok_or_else(|| Error::conflict("No owned VM run is selected"))?;
        if current.backend_instance_id != selected.backend_instance_id
            || current.session_id != selected.session_id
            || current.run_id != selected.run_id
            || current.run_generation != selected.run_generation
        {
            return Err(Error::conflict("Owned VM trace selection is stale")
                .with_code(Code::StaleGeneration));
        }
        bounded_value(&view)
    }
    pub async fn stop(&self) -> Result<()> {
        let _ = self.shutdown.send(true);
        if let Some(owner) = self.owner.lock().await.take() {
            owner.await.map_err(|_| {
                Error::new(503, "Owned VM owner stopped unexpectedly")
                    .with_code(Code::ApplicationFailed)
            })??;
        }
        Ok(())
    }
}
impl Drop for OwnedVmDebugger {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}
fn bounded_value(view: &PublicView) -> Result<Value> {
    let bytes = serde_json::to_vec(view)?;
    if bytes.len() > VIEW_LIMIT {
        return Err(Error::new(422, "Owned VM view exceeds 1 MiB").with_code(Code::ResourceLimit));
    }
    serde_json::from_slice(&bytes).map_err(Error::from)
}

#[cfg(test)]
mod tests;
