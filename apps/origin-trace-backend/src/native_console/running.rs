//! A command the renderer runs until it returns or is stopped. While one
//! runs, a read reports its state instead of waiting for the session, and
//! interrupt writes a Stop that names it.
use super::{
    Inner,
    live::LIVE_CAPTURE_MESSAGE,
    session::Session,
    wire::{MAGIC, VERSION},
};
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, process::ChildStdin, sync::Mutex};

// A command the renderer runs until it returns or is stopped. Registered while
// the session's input is locked to send it, so a Stop written under the same
// lock can name only this command or the one just answered, which the bridge
// and browser ignore; never a later command.
pub(super) struct Running {
    pub(super) session_id: String,
    pub(super) request_id: u64,
    pub(super) input: Arc<Mutex<ChildStdin>>,
    pub(super) stopping: bool,
    // What a state read reports until the command returns.
    pub(super) state: Value,
}

#[derive(Default)]
pub(super) struct RunningSlot {
    pub(super) running: std::sync::Mutex<Option<Running>>,
    // Wakes a state read that waits for the session, because the action
    // holding it has started a command that may run for a long time.
    pub(super) registered: tokio::sync::Notify,
}
impl RunningSlot {
    fn state(&self) -> Option<Value> {
        let running = self.running.lock().unwrap();
        let running = running.as_ref()?;
        let mut state = running.state.clone();
        state["command"] = json!({"status":if running.stopping {"stopping"} else {"running"},
            "request_id":running.request_id.to_string()});
        Some(state)
    }
}

impl Inner {
    // The session, once a short action or read holding it is done. A command
    // runs until it returns, so while one runs this returns its state instead
    // of waiting.
    pub(super) async fn session(
        &self,
    ) -> std::result::Result<tokio::sync::MutexGuard<'_, Option<Session>>, Value> {
        loop {
            let registered = self.running.registered.notified();
            tokio::pin!(registered);
            registered.as_mut().enable();
            if let Some(state) = self.running.state() {
                return Err(state);
            }
            tokio::select! {
                guard = self.session.lock() => return Ok(guard),
                () = &mut registered => {}
            }
        }
    }
    // What a state read reports while `session` runs a command, the same as
    // it would report between commands.
    pub(super) fn running_state(&self, session: &Session) -> Value {
        if !session.live || self.live_directory.is_none() {
            return json!({"contract_version":2,"available":self.available(),"state":"ready",
                "session_id":session.id,"message":"Native console uses a separate disposable browser profile"});
        }
        let mut state = session.last_listing();
        state["available"] = json!(self.available());
        state["live_available"] = json!(true);
        state["binding_state"] = json!("connected");
        state["message"] = json!(LIVE_CAPTURE_MESSAGE);
        state
    }
    // Sends Stop to the running command, of `session_id` when one is named.
    // False when no such command runs.
    pub(super) async fn stop_running(&self, session_id: Option<&Value>) -> Result<bool> {
        let running = {
            let running = self.running.running.lock().unwrap();
            running
                .as_ref()
                .filter(|running| session_id.is_none_or(|id| *id == running.session_id))
                .map(|running| (running.input.clone(), running.request_id))
        };
        let Some((input, request_id)) = running else {
            return Ok(false);
        };
        let mut input = input.lock().await;
        // Under the input lock no later command can be sent, so the Stop names
        // the running command or the one just answered, which is ignored.
        {
            let mut running = self.running.running.lock().unwrap();
            match running.as_mut() {
                Some(running) if running.request_id == request_id => running.stopping = true,
                _ => return Ok(false),
            }
        }
        write_stop(&mut input, request_id).await?;
        Ok(true)
    }
}

// The one record that may be sent while a request is in flight: a Stop that
// names it. One that crosses the answer is ignored.
pub(super) async fn write_stop(input: &mut ChildStdin, request_id: u64) -> Result<()> {
    let mut header = [0u8; 32];
    header[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    header[4..6].copy_from_slice(&VERSION.to_le_bytes());
    header[6..8].copy_from_slice(&5u16.to_le_bytes());
    header[8..16].copy_from_slice(&request_id.to_le_bytes());
    tokio::time::timeout(Duration::from_secs(5), async {
        input.write_all(&header).await?;
        input.flush().await
    })
    .await
    .map_err(|_| Error::new(503, "Native console did not accept the Stop"))?
    .map_err(|_| Error::new(503, "Native console disconnected before the Stop"))
}
