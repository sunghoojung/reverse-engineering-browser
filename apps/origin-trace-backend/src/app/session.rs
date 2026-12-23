//! The capture as the routes report it, the session context and summary,
//! the live-only refusal, and stopping the live broker.

use super::response::{etag_json, tagged_json};
use super::{App, CaptureView, Query};
use crate::{
    capture::{self, StopRefusal},
    config::CaptureMode,
    error::{Code, Error, Result},
    session_completeness::files::Stores,
    session_context, session_summary,
};
use axum::{http::HeaderMap, response::Response};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

impl App {
    /// One observation of the capture for every route that reports it.
    pub(super) fn capture_view(&self) -> CaptureView {
        CaptureView {
            mode: self.options.capture_mode(),
            state: self.lifecycle.state(),
        }
    }
    pub(super) async fn receiver_connected(&self) -> bool {
        socket_connected(self.options.artifact_socket.as_deref()).await
    }
    pub(super) async fn session_context_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        let etag;
        let value = {
            if !q.0.is_empty() {
                return Err(Error::bad("Session context takes no query parameters"));
            }
            let snapshot = session_context::retired_debugger(&self.instance_id);
            let root = self.options.artifacts.clone();
            let mut value = session_context::with_artifacts(
                snapshot,
                self.blocking(move || session_context::artifacts(&root)),
            )
            .await?;
            value["protocol_version"] = json!(1);
            value["endpoint"] = json!(format!(
                "http://{}:{}",
                if self.options.host.contains(':') {
                    "[::1]"
                } else {
                    "127.0.0.1"
                },
                self.port
            ));
            let capture = self.capture_view();
            value["capture_mode"] = json!(capture.mode.as_str());
            let broker_connected = capture.state.broker_running();
            value["live_admission"] = json!(session_context::live_admission(
                capture.mode.as_str(),
                broker_connected,
            ));
            value["broker_connected"] = json!(broker_connected);
            value["capture_state"] = json!(capture.state.as_str());
            value["capture_options"] =
                session_context::capture_options(&self.options, &self.invocation_session.value());
            value["allow_effects"] = Value::Null;
            value["effects_admission"] = json!("caller_specific_unknown");
            value["limits"] = json!({"items_per_inventory":session_context::ITEMS,"url_policy":"origin_or_wasm_label","title_policy":"omitted","artifact_linkage":"not_inferred"});
            etag = Some(session_context::etag(&value));
            value
        };
        etag_json(value, headers, etag)
    }
    pub(super) async fn session_summary_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        if !q.0.is_empty() {
            return Err(Error::bad("Session summary takes no query parameters"));
        }
        let capture = self.capture_view();
        let state = (
            capture.mode.as_str(),
            capture.state.broker_running(),
            capture.stopped(),
            self.options.artifact_socket.is_some(),
            self.receiver_connected().await,
            capture.state.as_str(),
        );
        // Per request, so they come from the request index's rows. The
        // index is held only for its counts, and a failure leaves the
        // rest of the summary standing.
        let index = self.requests.clone().lock_owned().await;
        let counts = self
            .blocking(move || {
                let mut index = index;
                Ok(index.response_bodies().map_err(|error| error.message))
            })
            .await?;
        let indexes = self.indexes.clone();
        let artifacts = self.options.artifacts.clone();
        let instance = self.instance_id.clone();
        let left_out = self.options.session_js_dispatch_left_out;
        let workers = self.options.session_js_dispatch_workers;
        let mut summary = self
            .blocking(move || {
                let mut indexes = indexes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut summary = session_summary::build(
                    &mut indexes,
                    &artifacts,
                    &session_summary::CaptureState {
                        instance_id: &instance,
                        capture_mode: state.0,
                        broker_connected: state.1,
                        capture_stopped: state.2,
                        artifact_receiver_configured: state.3,
                        artifact_receiver_connected: state.4,
                    },
                    std::time::Instant::now() + session_summary::FOLD,
                )?;
                session_summary::add_response_bodies(&mut summary, counts);
                session_summary::add_js_dispatch_left_out(&mut summary, left_out);
                session_summary::add_js_dispatch_workers(&mut summary, workers);
                Ok(summary)
            })
            .await?;
        summary["capture_state"] = json!(state.5);
        // Read from the indexes in a few rows, so it is tagged by its
        // bytes: an answer counted mid-store never revalidates as
        // the complete one.
        Ok(tagged_json(&summary, headers, ""))
    }
    /// Whether the stored session holds everything its capture produced, from
    /// the files on disk (session_completeness).
    pub(super) async fn session_completeness_route(
        &self,
        q: Query,
        headers: &HeaderMap,
    ) -> Result<Response> {
        q.only(&["verify"], &[])?;
        // Reading every stored blob back costs disk and time, so it is asked
        // for by name, and one answer reads as much as its time allows.
        let verify = match q.one("verify")? {
            None => false,
            Some("contents") => true,
            Some(_) => return Err(Error::bad("verify must be contents")),
        };
        let broker_connected = self.capture_view().state.broker_running();
        let indexes = self.indexes.clone();
        let options = &self.options;
        let (events, trace, signals, artifacts) = (
            options.store.clone(),
            options.trace_store.clone(),
            options.signal_store.clone(),
            options.artifacts.clone(),
        );
        let verdict = self
            .blocking(move || {
                let stores = Stores {
                    events: &events,
                    trace: &trace,
                    signals: &signals,
                    artifacts: &artifacts,
                };
                let files = session_summary::completeness_files(&stores, verify);
                let mut indexes = indexes
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                session_summary::completeness(
                    &mut indexes,
                    &files,
                    broker_connected,
                    std::time::Instant::now() + session_summary::FOLD,
                )
            })
            .await?;
        // Read from the stores in a few rows, so it is tagged by its bytes.
        Ok(tagged_json(&verdict, headers, ""))
    }
    /// The browser tools act only on this backend's own live capture.
    pub(super) fn live_only(&self, nothing: &str) -> Result<()> {
        if self.options.capture_mode() != CaptureMode::Live {
            return Err(Error::conflict(format!(
                "This backend is not a live capture session. {nothing}"
            ))
            .with_code(Code::IdleBackend));
        }
        Ok(())
    }
    /// Signals a running broker and waits for it to exit. A timed-out stop
    /// stays requested, and a retry signals again.
    pub(super) async fn stop_capture(&self) -> Result<()> {
        let unavailable = |message: &str| {
            Error::conflict(format!("{message}: stop was not dispatched"))
                .with_code(Code::DependencyUnavailable)
        };
        match self.lifecycle.request_stop() {
            Ok(_) | Err(StopRefusal::NotRunning(capture::State::Stopped)) => {}
            Err(StopRefusal::NotRunning(capture::State::Lost)) => {
                return Err(unavailable(
                    "The live capture broker exited without shutting down",
                ));
            }
            Err(StopRefusal::NotRunning(_)) => {
                return Err(unavailable("The live capture broker already ended"));
            }
            Err(StopRefusal::UnconfirmedBroker) => {
                return Err(unavailable(
                    "The configured broker PID is not the process this session started with",
                ));
            }
            Err(StopRefusal::Signal(error)) => return Err(error.into()),
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while self.lifecycle.state().broker_running() {
            if tokio::time::Instant::now() >= deadline {
                return Err(Error::new(
                    408,
                    "Native capture did not stop in time. The stop request was delivered; stop again to retry.",
                )
                .with_code(Code::Timeout));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(())
    }
}

async fn socket_connected(path: Option<&Path>) -> bool {
    let Some(path) = path else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        tokio::fs::metadata(path)
            .await
            .is_ok_and(|m| m.file_type().is_socket())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}
