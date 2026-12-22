//! State and document-start reads. Neither arms, clears, launches or
//! evaluates. A state read lists again, which is how a reader sees its
//! document go stale, and records a session that already ended or whose
//! listing failed; a document-start read never retires a session.
use super::{
    Inner,
    document_start::{
        DOCUMENT_START_LIVE_RETIRE, DOCUMENT_START_UNCONFIRMED, document_start_limits,
        document_start_unavailable, document_start_unsupported,
    },
    live::{
        LIVE_CAPTURE_MESSAGE, LIVE_CONNECTING, LIVE_UNAVAILABLE, LOST_EXCHANGE, LiveBridge,
        lost_message,
    },
    session::Session,
};
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

impl Inner {
    pub(super) async fn state(&self) -> Value {
        let mut guard = match self.session().await {
            Ok(guard) => guard,
            Err(running) => return running,
        };
        if let Some(why) = guard.as_mut().and_then(Session::ended) {
            // Records an end that already happened; a usable session is never
            // ended by a read.
            self.end(guard.take().unwrap(), why).await;
        }
        if guard.as_ref().is_some_and(|session| !session.live) || self.live_directory.is_none() {
            let id = guard.as_ref().map(|session| session.id.as_str());
            return json!({"contract_version":2,"available":self.available(),"state":if id.is_some() {"ready"} else {"idle"},
                "session_id":id,"message":if self.available() {"Native console uses a separate disposable browser profile"} else {"Configure a rebuilt custom Brave executable using REB_BRAVE_BINARY"}});
        }
        // Listing again is how a connected reader sees its selected document
        // go stale. A failed listing leaves an ambiguous pipe, so it ends the
        // binding with that reason rather than being retried. One the browser
        // only has not answered yet ends nothing.
        if let Some(session) = guard.as_mut() {
            match session.list_live().await {
                Ok(mut listing) => {
                    listing["available"] = json!(self.available());
                    listing["live_available"] = json!(true);
                    listing["binding_state"] = json!("connected");
                    listing["message"] = json!(LIVE_CAPTURE_MESSAGE);
                    return listing;
                }
                Err(error) if session.late.is_some() => {
                    return self.busy_state(session, "connected", error);
                }
                Err(_) => self.end(guard.take().unwrap(), LOST_EXCHANGE).await,
            }
        }
        let mut live = self.live.lock().await;
        drop(guard);
        // Discovery before any connection: the idle bridge is the only source
        // of live documents. A failed listing leaves an ambiguous pipe.
        let listed = match &mut *live {
            LiveBridge::Ready(session) => Some(match session.ended() {
                Some(why) => Err(why),
                None => match session.list_live().await {
                    Err(error) if session.late.is_some() => {
                        let mut state = self.busy_state(session, "ready", error);
                        state["state"] = json!("idle");
                        state["session_id"] = Value::Null;
                        return state;
                    }
                    listed => listed.map_err(|_| LOST_EXCHANGE),
                },
            }),
            _ => None,
        };
        match listed {
            Some(Ok(mut listing)) => {
                listing["available"] = json!(self.available());
                listing["live_available"] = json!(true);
                listing["binding_state"] = json!("ready");
                listing["message"] = json!(LIVE_CAPTURE_MESSAGE);
                listing["state"] = json!("idle");
                listing["session_id"] = Value::Null;
                return listing;
            }
            Some(Err(why)) => self.lose(&mut live, None, why).await,
            None => {}
        }
        // A vanished or unavailable binding never changes the execution mode.
        // Recover by restarting the capture, not by launching another browser.
        let message = match &*live {
            LiveBridge::Connecting => LIVE_CONNECTING.to_owned(),
            LiveBridge::Lost(why) => lost_message(why),
            _ => LIVE_UNAVAILABLE.to_owned(),
        };
        json!({"contract_version":2,"available":self.available(),"live_available":false,"state":"idle","session_id":null,
            "document_source":"live_capture","binding_state":live.name(),"targets":[],"truncated":false,"message":message})
    }
    // The documents as they were last listed, while the browser cannot list
    // them again.
    fn busy_state(&self, session: &Session, binding: &str, why: Error) -> Value {
        let mut state = session.last_listing();
        state["available"] = json!(self.available());
        state["live_available"] = json!(true);
        state["binding_state"] = json!(binding);
        state["busy"] = json!(true);
        state["message"] = json!(why.message);
        state
    }
    // Read-only. It never arms, clears, drains, launches, evaluates, or retires
    // a session, including a poisoned one: retirement stays with
    // the explicit actions so a read can never destroy a researcher's context.
    pub(super) async fn document_start(&self, after: u64) -> Result<Value> {
        let mut guard = self.session().await.map_err(|_| {
            Error::conflict(
                "A Console command is running; read document-start output once it returns or is stopped",
            )
        })?;
        let Some(session) = guard.as_mut() else {
            if self.document_start_unconfirmed.load(Ordering::Relaxed) {
                return Ok(
                    json!({"contract_version":4,"available":self.available(),"state":"idle","session_id":null,
                    "document_start":{"status":"unconfirmed","permitted":false,"scripts":[],
                        "message":DOCUMENT_START_UNCONFIRMED},
                    "limits":document_start_limits(),"unsupported":document_start_unsupported()}),
                );
            }
            return Ok(
                json!({"contract_version":4,"available":self.available(),"state":"idle","session_id":null,
                "document_start":{"status":"idle","permitted":false,"scripts":[],
                    "message":"Connect the Console with document-start scripts enabled, then arm a rule."},
                "limits":document_start_limits(),"unsupported":document_start_unsupported()}),
            );
        };
        let ended = if let Some(browser) = session.browser.as_mut() {
            browser.child.try_wait().ok().flatten().is_some()
        } else {
            session.bridge.child.try_wait().ok().flatten().is_some()
        };
        if session.poisoned || ended {
            // A live binding's armed set lives in the capture browser, which
            // keeps it while the connection is open and confirms nothing when
            // the connection ends, so neither case may read as gone.
            let (status, message) = if !session.live || !session.document_start_armed {
                (
                    "error",
                    "This Console session ended. Start another session; armed scripts and their output are gone.",
                )
            } else if ended {
                ("unconfirmed", DOCUMENT_START_UNCONFIRMED)
            } else {
                ("unconfirmed", DOCUMENT_START_LIVE_RETIRE)
            };
            return Ok(
                json!({"contract_version":4,"available":self.available(),"state":"ready","session_id":session.id,
                "document_start":{"status":status,"permitted":false,"scripts":[],"message":message},
                "limits":document_start_limits(),"unsupported":document_start_unsupported()}),
            );
        }
        if !session.document_start {
            let mut result =
                document_start_unavailable(&session.id, self.unavailable_message(session));
            result["available"] = json!(self.available());
            result["limits"] = document_start_limits();
            result["unsupported"] = document_start_unsupported();
            return Ok(result);
        }
        let command = json!({"operation":"state","after":after.to_string()});
        let mut result = session
            .exchange(4, 0, &serde_json::to_string(&command)?)
            .await?;
        result["available"] = json!(self.available());
        result["limits"] = document_start_limits();
        result["unsupported"] = document_start_unsupported();
        Ok(result)
    }
}
