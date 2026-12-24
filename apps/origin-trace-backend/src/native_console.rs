//! The native Console backend behind /api/native-console: a disposable browser
//! opened with `start`, or one document of the live capture selected with
//! `connect_live`, then evaluate, runtime commands and document-start rules in
//! it. This file keeps the public handle, the action dispatch and the request
//! validation, because protocol/openapi.json cites them here (bind_live, launch
//! and interrupt among them) and tests/http/openapi_contract.rs reads the
//! action names from `Inner::action` in this file. The record format is in
//! `wire`, the wire connection in `session`, the owned processes in `process`,
//! the live binding in `live`, running commands in `running`, reads in `reads`,
//! document-start grammar and report parts in `document_start`, frame relations
//! in `frames`, and refusals in `refusals`.
mod document_start;
mod frames;
mod live;
mod process;
mod reads;
mod refusals;
mod running;
mod session;
#[cfg(test)]
mod tests;
mod wire;

use crate::{
    config::Options,
    error::{Code, Error, Result},
    validation, worker,
};
use document_start::{
    DOCUMENT_START_BROWSER_UNSUPPORTED, DOCUMENT_START_UNAVAILABLE, DOCUMENT_START_UNCONFIRMED,
    document_start_origin, document_start_path, document_start_unavailable,
};
use live::{
    LIVE_CONNECTING, LOST_CLEANUP, LOST_DOCUMENT_START, LOST_EXCHANGE, LiveBridge, lost_message,
};
use process::OwnedProcess;
use refusals::{
    BROWSER_MISSING, HELPER_MISSING, SESSION_CHANGED, already_open, not_selected, stale_answer,
    stale_document,
};
use running::RunningSlot;
use serde_json::{Value, json};
use session::{ConsoleDir, Session};
use std::{
    collections::BTreeSet,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Stdio,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tokio::{process::Command, sync::Mutex};
use wire::{RECORD_LIMIT, never_began, timed_out};

// Chromium refuses a URL longer than this (url::kMaxURLChars), so a Console
// URL can be any URL the browser can open.
const URL_LIMIT: usize = 2 * 1024 * 1024;

// A Stop that a page holds up is not confirmed, so the connection stays open.
const STOP_AGAIN: &str = " The Console is still connected; send stop again then.";

pub struct NativeConsole {
    // Every operation runs to completion on its own task. An HTTP client that
    // disconnects mid-exchange would otherwise abandon a half-written request
    // or an unread reply, leaving the pipe ambiguous, and for a live capture
    // that ends the one binding its browser connects.
    inner: Arc<Inner>,
}
impl NativeConsole {
    pub fn new(options: &Options) -> Self {
        Self {
            inner: Arc::new(Inner::new(options)),
        }
    }
    pub async fn state(&self) -> Value {
        let inner = self.inner.clone();
        detach(async move { inner.state().await })
            .await
            .unwrap_or_else(|error| {
                json!({"contract_version":2,"available":false,"state":"idle","session_id":null,"message":error.message})
            })
    }
    /// The state, or after `limit` the last one read with `busy` set, for a
    /// reader that has more to say than what the Console waits for. The read it
    /// gave up on goes on, and only one goes on at a time.
    pub async fn state_within(&self, limit: Duration) -> Value {
        let read = async {
            let reading = self.inner.reading.clone().lock_owned().await;
            let inner = self.inner.clone();
            detach(async move {
                let state = inner.state().await;
                *inner.last_state.lock().unwrap() = state.clone();
                drop(reading);
                state
            })
            .await
        };
        if let Ok(Ok(state)) = tokio::time::timeout(limit, read).await {
            return state;
        }
        let mut state = self.inner.last_state.lock().unwrap().clone();
        state["busy"] = json!(true);
        state
    }
    /// The confirmed watch rules as `armed` and the scope the browser keeps
    /// as `kept`, each null when there is none, and as `unknown` whether rules
    /// may be armed that nobody confirmed. `None` while an action holds the
    /// session. Never exchanges with the browser.
    pub fn watch(&self) -> Option<Value> {
        let guard = self.inner.session.try_lock().ok()?;
        let Some(session) = guard.as_ref() else {
            return Some(json!({"armed": null, "kept": null, "unknown": false}));
        };
        let armed = session.watch.as_ref().map(|(target, rules)| {
            json!({"session_id": session.id, "target_id": target.to_string(), "rules": rules})
        });
        let kept = session.kept.as_ref().map(|(target, kept)| {
            let mut kept = kept.clone();
            kept["session_id"] = json!(session.id);
            kept["target_id"] = json!(target.to_string());
            kept
        });
        Some(json!({"armed": armed, "kept": kept, "unknown": session.watch_unknown.is_some()}))
    }
    pub async fn document_start(&self, after: u64) -> Result<Value> {
        let inner = self.inner.clone();
        detach(async move { inner.document_start(after).await }).await?
    }
    pub async fn action(&self, request: &Value) -> Result<Value> {
        let (inner, request) = (self.inner.clone(), request.clone());
        detach(async move { inner.action(&request).await }).await?
    }
    pub async fn stop(&self) {
        self.inner.stop().await;
    }
    pub async fn arm_live_bridge(&self) {
        self.inner.arm_live_bridge().await;
    }
}

async fn detach<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Result<T> {
    tokio::spawn(work)
        .await
        .map_err(|_| Error::new(500, "Native console task ended unexpectedly"))
}

struct Inner {
    helper: PathBuf,
    browser: Option<PathBuf>,
    // Lock order: `action`, `session`, then `live`. An action holds `action`
    // throughout, so a second action is refused rather than queued; reads take
    // only `session`, so a read never makes an action fail.
    action: Mutex<()>,
    session: Mutex<Option<Session>>,
    live: Mutex<LiveBridge>,
    live_directory: Option<PathBuf>,
    handshake: std::sync::Mutex<Option<tokio::task::AbortHandle>>,
    // A live binding that may have held an armed set ended without the browser
    // confirming the set was cleared. Reads report that instead of an idle
    // experiment until the capture, and with it this backend, is restarted.
    document_start_unconfirmed: AtomicBool,
    // The capture launcher passed Brave the document-start permission. A live
    // browser that still lists no support then lacks the overlay, which is a
    // different next step from a capture started without the permission.
    live_document_start_permitted: bool,
    running: RunningSlot,
    // Held by the one read of `state_within` that goes on, and what it read.
    reading: Arc<Mutex<()>>,
    last_state: std::sync::Mutex<Value>,
}
impl Inner {
    fn new(options: &Options) -> Self {
        Self {
            helper: options.worker(
                &options.native_console,
                "OriginTraceNativeConsole",
                "build/reb-console",
            ),
            browser: options.brave_binary.clone(),
            action: Mutex::new(()),
            session: Mutex::new(None),
            live: Mutex::new(LiveBridge::Absent),
            live_directory: options.native_console_live_directory.clone(),
            handshake: std::sync::Mutex::new(None),
            document_start_unconfirmed: AtomicBool::new(false),
            live_document_start_permitted: options.session_document_start,
            running: RunningSlot::default(),
            reading: Arc::default(),
            last_state: std::sync::Mutex::new(json!({"state": "idle"})),
        }
    }
    fn unavailable_message(&self, session: &Session) -> &'static str {
        if session.live && self.live_document_start_permitted {
            DOCUMENT_START_BROWSER_UNSUPPORTED
        } else {
            DOCUMENT_START_UNAVAILABLE
        }
    }
    fn available(&self) -> bool {
        self.missing().is_none()
    }
    /// What a disposable Console session lacks here, where it comes from and
    /// what works without it.
    fn missing(&self) -> Option<&'static str> {
        if !worker::executable(&self.helper) {
            Some(HELPER_MISSING)
        } else if !self.browser.as_deref().is_some_and(worker::executable) {
            Some(BROWSER_MISSING)
        } else {
            None
        }
    }
    // Stops the command another action is running, without waiting for that
    // action. The renderer ends the command at its next interrupt check and
    // answers it as `stopped`; changes it already made stay.
    async fn interrupt(&self, request: &Value) -> Result<Value> {
        validation::fields(
            request,
            &["action", "session_id"],
            "Native console interrupt",
        )?;
        validation::canonical(&request["session_id"], 64, true, "Console session")?;
        let answer = |command: &str| {
            json!({"contract_version":2,"state":"ready","session_id":request["session_id"],
                "command":command})
        };
        if self.stop_running(Some(&request["session_id"])).await? {
            return Ok(answer("stopping"));
        }
        // Nothing runs for this session. A free session still checks the
        // identity, like every other action.
        if let Ok(guard) = self.session.try_lock()
            && guard
                .as_ref()
                .is_none_or(|session| request["session_id"] != session.id)
        {
            return Err(Error::conflict(SESSION_CHANGED));
        }
        Ok(answer("none"))
    }
    async fn action(&self, request: &Value) -> Result<Value> {
        let action = request["action"].as_str().unwrap_or("");
        // A Stop never waits for the command it stops.
        if action == "interrupt" {
            return self.interrupt(request).await;
        }
        let _action = self
            .action
            .try_lock()
            .map_err(|_| Error::conflict("Another native console action is running"))?;
        // Only a read can hold the session here, and briefly: no command runs
        // without this action.
        let mut guard = self.session.lock().await;
        if action == "start" {
            // The experiment opt-in is optional so an existing caller that never
            // asks for it keeps working unchanged.
            let allowed: &[&str] = if request.get("document_start").is_some() {
                &["action", "url", "document_start"]
            } else {
                &["action", "url"]
            };
            validation::fields(request, allowed, "Native console start")?;
            if let Some(open) = guard.as_ref() {
                return Err(Error::conflict(already_open(open)));
            }
            if let Some(missing) = self.missing() {
                return Err(Error::new(503, missing).with_code(Code::DependencyUnavailable));
            }
            let address =
                validation::text(&request["url"], "Console URL", URL_LIMIT, false, false)?;
            let url =
                url::Url::parse(address).map_err(|_| Error::bad("Provide an HTTP or HTTPS URL"))?;
            if !["http", "https"].contains(&url.scheme())
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(Error::bad(
                    "Console URL must use HTTP or HTTPS without embedded credentials",
                ));
            }
            // Permitting document-start scripts is a launch-time decision for
            // this disposable browser. The switch alone arms nothing, and a
            // session started without it can never arm.
            let document_start = match request.get("document_start") {
                None => false,
                Some(Value::Bool(value)) => *value,
                Some(_) => {
                    return Err(Error::bad(
                        "document_start must be true or false on a native console start",
                    ));
                }
            };
            let mut session = self.launch(url.as_str(), document_start).await?;
            let result = session.exchange(1, 0, "").await;
            if result.is_ok() {
                *guard = Some(session);
                return result;
            }
            // Its browser is stopped with it, so no late answer is waited for.
            let late = session.waits();
            self.retire(session).await;
            return if late { Err(timed_out()) } else { result };
        }
        if action == "connect_live" {
            validation::fields(
                request,
                &["action", "target_id", "binding_id", "confirm_live"],
                "Native console live connect",
            )?;
            if let Some(open) = guard.as_ref() {
                return Err(Error::conflict(already_open(open)));
            }
            if request["confirm_live"] != true {
                return Err(Error::bad(
                    "Confirm that commands can change the specifically selected captured document",
                ));
            }
            let selected =
                validation::canonical(&request["target_id"], 64, true, "Console target")?;
            let binding =
                validation::canonical(&request["binding_id"], 64, true, "Console binding")?;
            let (session, result) = self.bind_live(selected, binding).await?;
            *guard = Some(session);
            return Ok(result);
        }
        if action != "start" && !(action == "stop" && request["session_id"].is_null()) {
            validation::canonical(&request["session_id"], 64, true, "Console session")?;
        }
        if action == "stop" {
            validation::fields(request, &["action", "session_id"], "Native console stop")?;
            if let Some(session) = guard.as_ref()
                && request["session_id"] != session.id
            {
                return Err(Error::conflict(SESSION_CHANGED));
            }
            if let Some(mut session) = guard.take() {
                let ended = session.ended();
                if session.live && ended.is_none() {
                    if let Err(error) = session.release_live_values().await {
                        if session.waits() {
                            *guard = Some(session);
                            return Err(error.with_note(STOP_AGAIN));
                        }
                        self.end(session, LOST_CLEANUP).await;
                        return Err(error);
                    }
                    // The capture browser keeps an armed set for as long as this
                    // wire connection stays open, so the binding is handed back
                    // only after the browser confirms it holds no script.
                    if session.document_start_armed
                        && let Err(error) = session.clear_document_start().await
                    {
                        if session.waits() {
                            *guard = Some(session);
                            return Err(error.with_note(STOP_AGAIN));
                        }
                        self.end(session, LOST_DOCUMENT_START).await;
                        return Err(error);
                    }
                    session.live_target = None;
                    session.stale_target = None;
                    let mut live = self.live.lock().await;
                    if matches!(*live, LiveBridge::Connected) {
                        *live = LiveBridge::Ready(Box::new(session));
                    } else {
                        self.retire(session).await;
                    }
                } else if let Some(why) = ended.filter(|_| session.live) {
                    let unconfirmed = session.document_start_armed;
                    self.end(session, why).await;
                    if unconfirmed {
                        return Err(Error::conflict(DOCUMENT_START_UNCONFIRMED));
                    }
                } else {
                    self.retire(session).await;
                }
            }
            return Ok(json!({"contract_version":2,"state":"idle","session_id":null}));
        }
        let allowed = if action == "targets" {
            vec!["action", "session_id"]
        } else if action == "runtime" {
            vec!["action", "session_id", "target_id", "command"]
        } else if action == "evaluate" {
            vec!["action", "session_id", "target_id", "source"]
        } else if action == "arm_document_start" || action == "add_document_start" {
            vec!["action", "session_id", "scripts", "confirm_document_start"]
        } else if action == "remove_document_start" {
            vec!["action", "session_id", "script_ids"]
        } else if action == "clear_document_start" {
            vec!["action", "session_id"]
        } else {
            return Err(Error::bad("Native console action is invalid"));
        };
        validation::fields(request, &allowed, "Native console action")?;
        let session = guard.as_mut().ok_or_else(|| {
            Error::conflict(if self.live_directory.is_some() {
                "Start a native console session first: read get_native_console for binding_id and a target id, then send connect_live with confirm_live true. No command was sent."
            } else {
                "Start a native console session first: send start with an authorized URL. No command was sent."
            })
        })?;
        if request["session_id"] != session.id {
            return Err(Error::conflict(SESSION_CHANGED));
        }
        if let Some(why) = session.ended() {
            self.end(guard.take().unwrap(), why).await;
            return Err(Error::conflict(
                "Native console session ended; start another session",
            ));
        }
        if action == "targets" && session.live {
            let result = session.list_live().await;
            if result.is_err() && !session.waits() {
                self.end(guard.take().unwrap(), LOST_EXCHANGE).await;
            }
            return result;
        }
        let runtime_source;
        let document_start_source;
        let (operation, target, source) = if action == "targets" {
            (1, 0, "")
        } else if action.ends_with("_document_start") {
            if !session.document_start {
                if action == "clear_document_start" {
                    // Nothing can be armed in a session that never permitted
                    // the experiment, so report that instead of sending an
                    // operation this browser would reject.
                    return Ok(document_start_unavailable(
                        &session.id,
                        self.unavailable_message(session),
                    ));
                }
                return Err(Error::new(503, self.unavailable_message(session))
                    .with_code(Code::DependencyUnavailable));
            }
            document_start_source = if action == "clear_document_start" {
                r#"{"operation":"clear"}"#.to_owned()
            } else if action == "remove_document_start" {
                let ids = validate_script_ids(&request["script_ids"])?;
                serde_json::to_string(&json!({"operation":"remove","script_ids":ids}))?
            } else {
                if request["confirm_document_start"] != true {
                    return Err(Error::bad(
                        "Confirm that armed snippets run automatically in every new matching document",
                    ));
                }
                let scripts = validate_document_start(&request["scripts"])?;
                session.document_start_armed = true;
                let operation = if action == "arm_document_start" {
                    "arm"
                } else {
                    "add"
                };
                serde_json::to_string(&json!({"operation":operation,"scripts":scripts}))?
            };
            if document_start_source.len() > RECORD_LIMIT {
                return Err(Error::bad(
                    "Document-start command exceeds the 4 GiB a Console record can name as JSON; send its scripts in several add_document_start actions",
                )
                .with_code(Code::ResourceLimit));
            }
            (4, 0, document_start_source.as_str())
        } else if action == "runtime" {
            validate_command(&request["command"])?;
            runtime_source = serde_json::to_string(&request["command"])?;
            if runtime_source.len() > RECORD_LIMIT {
                return Err(Error::bad(
                    "Runtime command exceeds the 4 GiB a Console record can name as JSON",
                )
                .with_code(Code::ResourceLimit));
            }
            (
                3,
                validation::canonical(&request["target_id"], 64, true, "Console target")?,
                runtime_source.as_str(),
            )
        } else {
            let source =
                validation::text(&request["source"], "JavaScript", RECORD_LIMIT, false, true)?;
            if source.is_empty() || source.contains('\0') {
                return Err(Error::bad(
                    "JavaScript must be nonempty and contain no NUL bytes",
                ));
            }
            let target = validation::canonical(&request["target_id"], 64, true, "Console target")?;
            (2, target, source)
        };
        if session.live && operation != 1 && operation != 4 {
            // Reject unknown ownership before any request. Refreshing may remove
            // the exact ID but must never translate it to a replacement document.
            if session.live_target != Some(target) {
                return Ok(not_selected(session, target));
            }
            if !session.native_targets.contains(&target) {
                session.live_target = None;
                session.stale_target = Some(target);
                return Ok(stale_document(&session.id, target));
            }
            if let Err(error) = session.list_live().await {
                if !session.waits() {
                    self.end(guard.take().unwrap(), LOST_EXCHANGE).await;
                }
                return Err(error);
            }
            if !session.native_targets.contains(&target) {
                return Ok(stale_document(&session.id, target));
            }
            session.accessed_targets.insert(target);
        }
        let mut result = if operation == 2 || operation == 3 {
            let state = self.running_state(session);
            let result = session
                .exchange_running(operation, target, source, Some((&self.running, state)))
                .await;
            *self.running.running.lock().unwrap() = None;
            result
        } else {
            session.exchange(operation, target, source).await
        };
        if session.live
            && let Ok(value) = result.as_mut()
            && value["status"] == "stale_target"
        {
            session.live_target = None;
            session.stale_target = Some(target);
            let said = value["text"].as_str().unwrap_or_default();
            value["text"] = json!(stale_answer(target, said));
        }
        let watch = request["command"]["operation"].as_str();
        let nothing_done = match &result {
            Ok(answer) => never_began(answer),
            // It was not sent: the browser still owes an earlier answer.
            Err(_) => session.waits(),
        };
        if nothing_done {
            // Neither the page nor the browser did anything, so what was armed
            // and kept still is, and a Console Stop still has to disarm it.
        } else if operation == 3 && matches!(watch, Some("watch" | "unwatch")) {
            // A refused watch leaves nothing armed (renderer/native_console_runtime.cc).
            let confirmed = result
                .as_ref()
                .ok()
                .filter(|value| watch == Some("watch") && value["runtime"]["status"] == "ok");
            session.watch = confirmed.map(|_| (target, request["command"]["rules"].clone()));
            // Without the page's own answer it may have armed the rules, or
            // left the earlier ones armed.
            session.watch_unknown = result
                .as_ref()
                .is_ok_and(|value| {
                    !value["runtime"].is_object() && value["status"] != "stale_target"
                })
                .then_some(target);
            // The browser replaces or clears its kept scope on every confirmed
            // watch and forgets it with any other answer to an unwatch; a
            // refused watch leaves it as it was.
            if watch == Some("unwatch") && result.is_ok() {
                session.kept = None;
            } else if let Some(value) = confirmed {
                session.kept = kept_scope(&value["runtime"]["kept"], &request["command"]["rules"])
                    .map(|kept| (target, kept));
            }
        } else if let Some(gone) = session.stale_target {
            session.watch = session.watch.take().filter(|(armed, _)| *armed != gone);
            session.watch_unknown = session.watch_unknown.filter(|target| *target != gone);
        }
        if result.is_err() && !session.waits() {
            self.end(guard.take().unwrap(), LOST_EXCHANGE).await;
        }
        result
    }
    async fn bind_live(&self, selected: u64, binding: u64) -> Result<(Session, Value)> {
        let mut live = self.live.lock().await;
        let session = match &mut *live {
            LiveBridge::Ready(session) => session,
            LiveBridge::Connecting => return Err(Error::conflict(LIVE_CONNECTING)),
            LiveBridge::Lost(why) => return Err(Error::conflict(lost_message(why))),
            LiveBridge::Absent | LiveBridge::Connected => {
                return Err(Error::conflict(
                    "The live capture has no native console binding. Restart the capture; a second browser profile was not launched.",
                ));
            }
        };
        if session.binding_id != binding.to_string() {
            return Err(Error::conflict(
                "Live capture binding changed; select and authorize a current document. Read get_native_console for the current binding_id.",
            ));
        }
        if let Some(why) = session.ended() {
            self.lose(&mut live, None, why).await;
            return Err(Error::conflict(lost_message(why)));
        }
        match session.list_live().await {
            Ok(_) => {}
            Err(error) if session.waits() => return Err(error),
            Err(error) => {
                self.lose(&mut live, None, LOST_EXCHANGE).await;
                return Err(error);
            }
        };
        if !session.native_targets.contains(&selected) {
            return Err(Error::conflict(format!(
                "Selected live document changed; explicitly select a current document. Document {selected} is not in the current listing: it was replaced or closed. Read get_native_console and pick a current id."
            )));
        }
        // HTTP connections get a fresh identity, independently of the existing
        // authenticated wire connection. Requests and handles from before Stop
        // cannot become valid again after reconnecting to the capture browser.
        let mut random = [0u8; 8];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let next = u64::from_le_bytes(random).max(1).to_string();
        if next == session.id {
            return Err(Error::conflict("Console identity collision; connect again"));
        }
        session.id = next;
        session.live_target = Some(selected);
        session.stale_target = None;
        let listing = session.last_listing();
        let LiveBridge::Ready(session) = std::mem::replace(&mut *live, LiveBridge::Connected)
        else {
            unreachable!("the binding was ready above");
        };
        Ok((*session, listing))
    }
    async fn launch(&self, address: &str, document_start: bool) -> Result<Session> {
        let directory = tempfile::Builder::new()
            .prefix("reb-console.")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let bridge = self.spawn_bridge(directory.path()).await?;
        let mut browser = Command::new(self.browser.as_ref().unwrap());
        browser
            .arg(format!(
                "--user-data-dir={}",
                directory.path().join("profile").display()
            ))
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--password-store=basic",
                "--use-mock-keychain",
                "--reb-native-console",
            ])
            // Keeps macOS from asking about windows of an earlier crash, over
            // the page (scripts/live-session/browser.sh says why this form).
            .args(["-ApplePersistenceIgnoreState", "<true/>"])
            .arg(format!(
                "--reb-native-console-socket={}",
                bridge.socket.display()
            ))
            .arg(format!(
                "--reb-native-console-token-file={}",
                bridge.token.display()
            ))
            .arg(format!("--reb-native-console-session-id={}", bridge.id));
        if document_start {
            browser.arg("--reb-native-console-document-start");
        }
        browser
            .arg(address)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let browser = OwnedProcess::spawn(&mut browser)?;
        let mut session = bridge.session(ConsoleDir::Disposable(directory), false);
        session.browser = Some(browser);
        Ok(session)
    }
}

// The browser revalidates every field and owns the rule grammar. These checks
// refuse an obviously wrong declaration before it reaches the wire, so a
// researcher sees which field is wrong instead of one opaque refusal.
fn validate_document_start(scripts: &Value) -> Result<Value> {
    let list = scripts
        .as_array()
        .ok_or_else(|| Error::bad("Document-start scripts must be an array"))?;
    if list.is_empty() {
        return Err(Error::bad("Arm at least one document-start script"));
    }
    let mut normalized = Vec::with_capacity(list.len());
    for script in list {
        let fields: Vec<&str> = if script.get("path_prefix").is_some() {
            vec!["frame", "origin", "path_prefix", "source"]
        } else {
            vec!["frame", "origin", "source"]
        };
        validation::fields(script, &fields, "Document-start script")?;
        let origin = validation::text(
            &script["origin"],
            "Document-start origin",
            RECORD_LIMIT,
            false,
            false,
        )?;
        if !document_start_origin(origin) {
            return Err(Error::bad(
                "A document-start origin is one exact http:// or https:// origin as the browser serializes it: \
                 a lowercase host name, an IPv4 address or a canonical bracketed IPv6 address, and a port only \
                 when it is not the scheme's default. No path, credentials, wildcard or trailing slash.",
            ));
        }
        let frame = script["frame"].as_str().unwrap_or("");
        if frame != "top" && frame != "child" {
            return Err(Error::bad(
                "A document-start rule matches frame \"top\" or \"child\"; request both as two rules",
            ));
        }
        let prefix = match script.get("path_prefix") {
            Some(value) => Some(validation::text(
                value,
                "Document-start path prefix",
                RECORD_LIMIT,
                false,
                false,
            )?),
            None => None,
        };
        if let Some(prefix) = prefix
            && !document_start_path(prefix)
        {
            return Err(Error::bad(
                "A document-start path prefix is a literal printable-ASCII path starting with / and carries no query or fragment",
            ));
        }
        let source = validation::text(
            &script["source"],
            "Document-start snippet",
            RECORD_LIMIT,
            false,
            true,
        )?;
        if source.is_empty() || source.contains('\0') {
            return Err(Error::bad(
                "A document-start snippet must be nonempty and contain no NUL bytes",
            ));
        }
        let mut entry = json!({"origin":origin,"frame":frame,"source":source});
        if let Some(prefix) = prefix {
            entry["path_prefix"] = json!(prefix);
        }
        normalized.push(entry);
    }
    Ok(Value::Array(normalized))
}

// The armed ids to remove, as the browser lists them: decimal strings, each
// once.
fn validate_script_ids(ids: &Value) -> Result<Value> {
    let list = ids
        .as_array()
        .ok_or_else(|| Error::bad("script_ids must be an array of armed script ids"))?;
    if list.is_empty() {
        return Err(Error::bad("Name at least one armed script id to remove"));
    }
    let mut seen = BTreeSet::new();
    for id in list {
        let id = validation::canonical(id, 64, true, "Document-start script id")?;
        if !seen.insert(id) {
            return Err(Error::bad("Each script id is named once"));
        }
    }
    Ok(ids.clone())
}

// What the browser said it keeps, with the rules it keeps: the confirmed set
// without its DOM rules, which name one document's nodes.
fn kept_scope(kept: &Value, rules: &Value) -> Option<Value> {
    let origin = kept["origin"].as_str()?;
    let frame = kept["frame"]
        .as_str()
        .filter(|frame| ["top", "child"].contains(frame))?;
    let mut rules = rules.clone();
    rules.as_object_mut()?.remove("dom");
    Some(json!({"origin": origin, "frame": frame, "rules": rules}))
}

// Runtime inspection commands have exact fields. Source is only accepted by
// explicit evaluation; completion never receives an executable expression.
fn validate_command(command: &Value) -> Result<()> {
    let operation = command["operation"].as_str().unwrap_or("");
    let fields: &[&str] = match operation {
        "evaluate" => &["operation", "source"],
        "inspect" => &["operation", "handle", "offset"],
        "complete" => &["operation", "path", "prefix"],
        "await" | "release" | "store" | "cancel" | "source" | "listeners" | "monitor"
        | "unmonitor" => &["operation", "handle"],
        "poll" | "clear" | "last" | "traffic" | "unwatch" => &["operation"],
        "watch" if command.get("keep").is_some() => &["operation", "rules", "keep"],
        "watch" => &["operation", "rules"],
        _ => return Err(Error::bad("Invalid runtime operation")),
    };
    validation::fields(command, fields, "Runtime command")?;
    if operation == "watch" {
        crate::debugger_watch::validate(&command["rules"])?;
        if command.get("keep").is_some_and(|keep| !keep.is_boolean()) {
            return Err(Error::bad("keep must be true or false"));
        }
    }
    if operation == "evaluate" {
        let source = validation::text(&command["source"], "JavaScript", RECORD_LIMIT, false, true)?;
        if source.is_empty() || source.contains('\0') {
            return Err(Error::bad("JavaScript must be nonempty without NUL"));
        }
    }
    if fields.contains(&"handle") {
        validation::canonical(&command["handle"], 64, true, "Value handle")?;
    }
    // Any member position an array or typed array can have, up to 2^53 - 1,
    // which a JSON number holds exactly.
    if operation == "inspect"
        && !command["offset"]
            .as_u64()
            .is_some_and(|n| n <= 9_007_199_254_740_991)
    {
        return Err(Error::bad("Property offset must be 0 to 2^53 - 1"));
    }
    if operation == "complete" {
        let path = command["path"]
            .as_array()
            .ok_or_else(|| Error::bad("Completion path must be an array"))?;
        for key in path {
            validation::text(key, "Completion component", RECORD_LIMIT, false, false)?;
        }
        validation::text(
            &command["prefix"],
            "Completion prefix",
            RECORD_LIMIT,
            true,
            false,
        )?;
    }
    Ok(())
}
