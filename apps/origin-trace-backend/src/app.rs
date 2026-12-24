//! The Origin Trace HTTP app: `App`, its construction, the UI asset list and
//! the dispatch tables. `get` maps each GET path to its route and `post` each
//! JSON action path; `analyst_action`, `invocation_site_action` and
//! `capture_action` dispatch on the action name. They stay in this file
//! because protocol/openapi.json cites them here and an http test reads
//! their action names from it, and Node checks under tools/ read `UI_ASSETS`
//! and `App::new` from it as text. The routes live in children by domain:
//! `events`, `session`, `native`, `requests`, `artifacts`, `library`,
//! `sources`, `invocation_sites`, `wasm_modules`, `vm_analysis`, `flow` and
//! `backend_maps`.
//! The HTTP entry point is in `http`, answers in `response`, blocking work in
//! `work` and query parsing in `query`.
mod api_calls;
mod artifacts;
mod backend_maps;
mod events;
mod flow;
mod http;
mod invocation_sites;
mod library;
mod native;
mod query;
mod recording;
#[cfg(test)]
mod recording_replay_tests;
#[cfg(test)]
mod recording_tests;
mod requests;
mod response;
mod session;
mod sources;
mod streamed;
#[cfg(test)]
mod tests;
mod vm_analysis;
#[cfg(all(test, unix))]
mod vm_analysis_tests;
mod vm_states;
mod wasm_modules;
mod websockets;
mod work;

use crate::{
    analysis_catalog,
    analyst::Analyst,
    capture::{self, Capture},
    config::{CaptureMode, Options},
    decoder::Decoder,
    deobfuscation::Deobfuscator,
    error::{Code, Error, Result},
    event_query, event_window, evidence, js_invocation_sites,
    live_browser::LiveBrowser,
    live_wasm::LiveWasm,
    native_console::NativeConsole,
    native_debugger_pause::NativeDebuggerPause,
    owned_vm_debugger::OwnedVmDebugger,
    request_index::{self, RequestIndex, SharedIndex},
    source_facts, source_format, validation,
    workspace::{Kind, Store},
};
use axum::{
    Router,
    http::HeaderMap,
    response::{IntoResponse, Response},
};
pub(crate) use events::validate_event;
use http::handle;
pub(crate) use query::Query;
use response::bytes_response;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};

const UI_ASSETS: [&str; 195] = [
    "index.html",
    "block_graph.css",
    "block_graph.js",
    "block_graph_view.js",
    "block_graph_panels.js",
    "wasm_readable.js",
    "wasm_readable.css",
    "block_graph_model.js",
    "block_graph_layout.js",
    "wasm_diff_view.css",
    "wasm_diff_view.js",
    "wasm_comments.css",
    "wasm_comments.js",
    "wasm_carry.js",
    "graph_layout_client.js",
    "flow_graph.css",
    "flow_graph.js",
    "flow_graph_viewport.js",
    "flow_graph_draw.js",
    "flow_graph_select.js",
    "flow_graph_details.js",
    "flow_graph_input.js",
    "flow_graph_model.js",
    "flow_graph_layout_order.js",
    "flow_graph_layout_place.js",
    "flow_graph_layout_route.js",
    "flow_graph_layout.js",
    "flow_graph_worker.js",
    "flow_timeline.js",
    "flow_workspace.css",
    "flow_workspace.js",
    "flow_workspace_cfg.js",
    "flow_workspace_related.js",
    "flow_workspace_keys.js",
    "app.css",
    "traffic_inspector.css",
    "fingerprinting.css",
    "sources_view.css",
    "tool_workspaces.css",
    "shell_layout.css",
    "traffic_ledger.css",
    "console_workbench.css",
    "evidence_notebook.css",
    "vm_workspace.css",
    "vm_workbench.css",
    "screen_polish.css",
    "workbench_polish.css",
    "control_system.css",
    "color_system.css",
    "entropy_map.css",
    "entropy_map.js",
    "wasm_identification.css",
    "wasm_identification.js",
    "backend_map.css",
    "backend_map.js",
    "wasm_inspection.js",
    "agent_panel.css",
    "agent_panel.js",
    "agent_panel_model.js",
    "agent_panel_choices.js",
    "agent_panel_transcript.js",
    "agent_panel_tools.js",
    "agent_panel_loop.js",
    "agent_panel_session.js",
    "agent_panel_menus.js",
    "agent_panel_surface.js",
    "session_panel.css",
    "session_panel.js",
    "agent_runtime_claude.js",
    "agent_runtime_chatgpt.js",
    "command_palette.js",
    "count_text.js",
    "evidence_chips.js",
    "evidence_chips.css",
    "app_state.js",
    "evidence_models.js",
    "evidence_models_chromium.js",
    "evidence_models_vm_records.js",
    "evidence_models_request_records.js",
    "evidence_models_sockets.js",
    "evidence_models_responses.js",
    "evidence_models_requests.js",
    "evidence_models_vm.js",
    "evidence_models_vm_opcodes.js",
    "evidence_models_vm_dispatch.js",
    "evidence_models_vm_workspace.js",
    "evidence_records.js",
    "evidence_observations.js",
    "evidence_package.js",
    "float32_inspector.js",
    "evidence_comparison.js",
    "source_syntax.js",
    "source_syntax_mapping.js",
    "source_syntax_pretty.js",
    "source_syntax_tokens.js",
    "source_syntax_highlight.js",
    "source_format.js",
    "code_view.js",
    "source_facts.js",
    "source_search.js",
    "source_tree.js",
    "investigation_navigation.js",
    "investigation_notebook.js",
    "evidence_names.js",
    "wasm_function_names.js",
    "invocation_sites.js",
    "request_stack.js",
    "debugger_pause.js",
    "debugger_pause.css",
    "traffic_view.js",
    "traffic_view_rows.js",
    "traffic_view_coverage.js",
    "network_scope.js",
    "request_tabs.js",
    "traffic_body_view.js",
    "traffic_response.js",
    "traffic_messages.js",
    "traffic_message_list.js",
    "traffic_messages.css",
    "traffic_headers.js",
    "traffic_cookies.js",
    "traffic_payload_model.js",
    "traffic_payload.js",
    "traffic_index.js",
    "traffic_filter.js",
    "traffic_columns.js",
    "traffic_overview.js",
    "traffic_copy.js",
    "captured_client_templates.js",
    "captured_client.js",
    "captured_export_dialog.js",
    "captured_export_formats.js",
    "vm_semantics.js",
    "vm_static.js",
    "vm_static_view.js",
    "vm_analysis_packs.js",
    "vm_opcode_ledger.js",
    "vm_opcode_ledger_view.js",
    "vm_states.css",
    "vm_states_model.js",
    "vm_states_draw.js",
    "vm_states_values.js",
    "vm_states_program.js",
    "vm_states_time.js",
    "vm_states_steps.js",
    "vm_states.js",
    "vm_contextual.js",
    "vm_contextual_evidence.js",
    "vm_contextual_view.js",
    "vm_debugger.js",
    "vm_program_workspace.js",
    "fingerprint_canvas.js",
    "fingerprint_view.js",
    "vm_lab_sections.js",
    "vm_lab_workspace.js",
    "vm_lab.js",
    "traffic_list.js",
    "traffic_requests.js",
    "traffic_selection.js",
    "request_inspector.js",
    "origin_trace_view.js",
    "api_collection.js",
    "local_analyst.js",
    "local_analyst_view.js",
    "decoder_tools.js",
    "local_analyst_actions.js",
    "source_catalog.js",
    "source_window.js",
    "source_content.js",
    "source_deobfuscation.js",
    "source_loading.js",
    "evidence_poll.js",
    "screen_controls.js",
    "app_start.js",
    "app.js",
    "pane_layout.js",
    "native_console_transcript.js",
    "native_console_results.js",
    "native_console_document_start.js",
    "native_console.js",
    "native_console_completion.js",
    "xrefs_view.js",
    "xrefs_view.css",
    "wasm_runner.js",
    "wasm_runner.css",
    "value_flow_view.js",
    "value_flow_view.css",
    "debugger_sidebar.js",
    "debugger_sidebar_records.js",
    "debugger_sidebar_dom.js",
    "debugger_sidebar_threads.js",
    "debugger_sidebar_watch.js",
    "debugger_sidebar_observations.js",
    "debugger_sidebar_mount.js",
    "debugger_sidebar.css",
];
/// Flags blocking work (cross-references, an artifact map or a facts admission) as abandoned
/// when its request future is dropped.
pub(crate) struct CancelOnDrop(pub(crate) Arc<AtomicBool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
enum PackageOperation {
    Validate,
    Export,
    Compare,
}
/// What every route reports about the capture, from one observation.
#[derive(Clone, Copy)]
struct CaptureView {
    mode: CaptureMode,
    state: capture::State,
}
impl CaptureView {
    /// Health and events keep the UI's reading of `broker_connected`: false
    /// means a live broker is gone, so a backend without one reports true.
    /// Session context and summary report only a running live broker.
    /// `capture_state` names the lifecycle on all of them.
    fn source_connected(self) -> bool {
        self.mode != CaptureMode::Live || self.state.broker_running()
    }
    fn stopped(self) -> bool {
        self.state == capture::State::Stopped
    }
}

pub struct App {
    options: Options,
    port: u16,
    ui_root: PathBuf,
    collection: Arc<Store>,
    workspace: Arc<Store>,
    decoder: Decoder,
    analyst: Analyst,
    deobfuscator: Deobfuscator,
    source_facts: source_facts::SourceFacts,
    source_format: source_format::SourceFormat,
    /// Process-lifetime identity for `/api/health` and `X-REB-Expected-Instance`.
    instance_id: String,
    native_console: NativeConsole,
    live_wasm: LiveWasm,
    native_debugger_pause: NativeDebuggerPause,
    owned_vm_debugger: OwnedVmDebugger,
    vm_experiments: crate::vm_experiment::Experiments,
    /// Offline runs of captured Wasm functions; derived records only.
    wasm_runs: crate::wasm_run::Runs,
    /// The live capture lifecycle; `capture` serializes stop and clear.
    lifecycle: Arc<Capture>,
    capture: Mutex<()>,
    /// The reader slots, `READER_SLOTS` of them.
    io: Arc<Semaphore>,
    api_calls: Arc<api_calls::ApiCalls>,
    package_io: Arc<Semaphore>,
    /// Streamed request exports, which run for as long as their client reads.
    exports: Arc<Semaphore>,
    backend_maps: std::sync::Mutex<backend_maps::BackendMaps>,
    /// The one VM analysis of the stores, on a thread of its own.
    vm_analysis: crate::vm::service::Service,
    /// Cursors of the current cross-reference selection; one entry only.
    xrefs: Arc<crate::xrefs::Cursors>,
    /// The store's drop gaps, extended only over appended bytes.
    gaps: Arc<crate::gap_tally::GapTally>,
    /// Each kept session's flow graph fold, advanced as the stores grow.
    flow_graph: Arc<crate::flow_graph::Graphs>,
    /// The recording streams of the session, one reader each and one index
    /// worker; `capture clear` removes them with the evidence.
    recordings: Arc<crate::recording_stream::service::Service>,
    /// The states of the session's guest VMs, and the replays that write them.
    vm_replay: Arc<crate::vm_replay::VmReplay>,
    /// Researcher names and comments on Wasm functions, reread only when a
    /// file changes.
    annotations: Arc<crate::wasm_annotations::Store>,
    /// The Analyst library's last ETag and the file state it was computed
    /// from, so the UI's 2 s names poll costs one `stat` while nothing changed.
    analyst_etag: Arc<std::sync::Mutex<Option<(crate::wasm_names::Fingerprint, String)>>>,
    events: Arc<Mutex<event_window::EventWindowCache>>,
    requests: Arc<SharedIndex>,
    /// Searches over the messages of a WebSocket, for the next page of each.
    socket_scans: Arc<crate::websocket::scan::Scans>,
    initiator_frames: Arc<Mutex<crate::request_stack::InitiatorFrames>>,
    observation_sites: Arc<std::sync::Mutex<crate::request_stack::ObservationSites>>,
    /// Serializes artifact lookups before they take a shared reader slot, so
    /// callers waiting on the manifest index cannot hold every slot.
    artifact_lookup: Arc<Mutex<()>>,
    /// Identity indexes of the event and edge stores, which Origin Trace walks.
    indexes: Arc<std::sync::Mutex<crate::event_index::Indexes>>,
    /// Bounds concurrent reads that wait on the server, `/api/events/wait`
    /// and `/api/requests` with `wait_ms`; a full pool refuses.
    waiters: Arc<Semaphore>,
    closing: Closing,
    live_browser: LiveBrowser,
    invocation_sites: Arc<js_invocation_sites::Store>,
    invocation_session: Arc<js_invocation_sites::Session>,
    /// Script-text digests of immutable artifacts, by artifact SHA-256.
    text_digests: Arc<std::sync::Mutex<BTreeMap<String, String>>>,
}
/// How many reads of the stores and artifacts run at once.
const READER_SLOTS: usize = 4;
/// How many request exports and backend maps run at once.
const EXPORT_PLACES: usize = 2;
/// How often, and for how long at a time, the background indexer folds.
const INDEX_INTERVAL: Duration = Duration::from_secs(1);

/// Set once this backend ends.
struct Closing(tokio::sync::watch::Sender<bool>);
impl Default for Closing {
    fn default() -> Self {
        Self(tokio::sync::watch::Sender::new(false))
    }
}
impl Closing {
    /// How long a call that does work still has to answer.
    const LAST_ANSWERS: Duration = Duration::from_millis(1500);

    /// Returns when a call has to give up: at once for one that `waits`.
    async fn over(&self, waits: bool) {
        let mut closing = self.0.subscribe();
        // The sender lives as long as this value, so this ends only when set.
        let _ = closing.wait_for(|closing| *closing).await;
        if !waits {
            tokio::time::sleep(Self::LAST_ANSWERS).await;
        }
    }
}

impl App {
    /// Ends what runs here. A read that waits is answered first, with the end
    /// of its session: the listener stays until every call is answered, and a
    /// wait of a minute kept it until the launcher killed this process.
    pub async fn stop(&self) {
        self.closing.0.send_replace(true);
        self.analyst.stop();
        self.vm_analysis.close();
        let replays = self.vm_replay.clone();
        let _ = tokio::task::spawn_blocking(move || replays.shut()).await;
        self.native_console.stop().await;
        if self.owned_vm_debugger.stop().await.is_err() {
            eprintln!("Owned VM helper shutdown could not be confirmed");
        }
    }
    pub async fn new(options: Options, port: u16) -> Arc<Self> {
        let native_console = NativeConsole::new(&options);
        let live_wasm = LiveWasm::new(options.live_wasm_socket.clone());
        let native_debugger_pause =
            NativeDebuggerPause::new(options.native_debugger_socket.clone());
        let invocation_sites = Arc::new(js_invocation_sites::Store::new(
            options.js_invocation_site_store.clone(),
        ));
        let invocation_session = Arc::new(js_invocation_sites::Session::read(
            options.js_invocation_session_sites.as_deref(),
            options.js_invocation_session_state.as_deref(),
            options.js_invocation_session_digests,
            options.js_invocation_session_generation.as_deref(),
            &invocation_sites,
        ));
        let workspace = Arc::new(Store::new(options.local_analyst.clone(), Kind::Analyst));
        let lifecycle = Arc::new(Capture::new(&options));
        let recordings = Arc::new(crate::recording_stream::service::Service::new());
        let app = Arc::new(Self {
            port,
            ui_root: options.ui_root(),
            collection: Arc::new(Store::new(options.api_collection.clone(), Kind::Collection)),
            annotations: Arc::new(crate::wasm_annotations::Store::new(workspace.clone())),
            workspace,
            decoder: Decoder::new(options.worker(
                &options.decoder,
                "OriginTraceDecoder",
                "build/reb-decoder",
            )),
            analyst: Analyst::new(&options).await,
            deobfuscator: Deobfuscator::new(options.worker(
                &options.deobfuscator,
                "OriginTraceDeobfuscator",
                "apps/deobfuscator-worker/target/debug/reb-deobfuscator-worker",
            )),
            source_facts: source_facts::SourceFacts::default(),
            source_format: source_format::SourceFormat::default(),
            instance_id: format!(
                "{}:{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
            native_console,
            live_wasm,
            native_debugger_pause,
            owned_vm_debugger: OwnedVmDebugger::new(options.worker(
                &options.owned_vm_fixture,
                "OriginTraceOwnedVmFixture",
                "build/reb-native-vm-fixture",
            )),
            vm_experiments: crate::vm_experiment::Experiments::new(
                options.artifacts.clone(),
                options.worker(
                    &options.owned_vm_fixture,
                    "OriginTraceOwnedVmFixture",
                    "build/reb-native-vm-fixture",
                ),
            ),
            wasm_runs: crate::wasm_run::Runs::new(options.artifacts.clone()),
            vm_analysis: crate::vm::service::Service::new(
                options.artifacts.clone(),
                options.store.clone(),
            ),
            live_browser: LiveBrowser::new(&options, lifecycle.clone()),
            lifecycle,
            requests: Arc::new(
                RequestIndex::new(&options.store)
                    .with_artifacts(&options.artifacts)
                    .into(),
            ),
            indexes: Arc::new(std::sync::Mutex::new(crate::event_index::Indexes::new(
                &options.store,
                &options.trace_store,
                &options.signal_store,
            ))),
            socket_scans: Arc::default(),
            initiator_frames: Arc::default(),
            observation_sites: Arc::default(),
            invocation_sites,
            invocation_session,
            text_digests: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            vm_replay: Arc::new(crate::vm_replay::VmReplay::new(
                &options,
                recordings.clone(),
            )),
            options,
            capture: Mutex::new(()),
            io: Arc::new(Semaphore::new(READER_SLOTS)),
            api_calls: Arc::default(),
            package_io: Arc::new(Semaphore::new(2)),
            exports: Arc::new(Semaphore::new(EXPORT_PLACES)),
            backend_maps: Default::default(),
            xrefs: Arc::default(),
            gaps: Arc::default(),
            flow_graph: Arc::default(),
            recordings,
            analyst_etag: Arc::default(),
            events: Arc::new(Mutex::new(event_window::EventWindowCache::default())),
            artifact_lookup: Arc::default(),
            waiters: Arc::new(Semaphore::new(event_query::MAX_WAITERS)),
            closing: Closing::default(),
        });
        // Every read of an unreadable store fails; the one who started the
        // backend should not have to find that out from the first of them.
        for store in [
            &app.options.store,
            &app.options.artifacts.join("manifest.jsonl"),
        ] {
            if let Err(error) = crate::evidence::regular_file(store)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("{error}");
            }
        }
        app.native_console.arm_live_bridge().await;
        // Keeps the disk indexes up with their stores, so a lookup in a long
        // session reads an index instead of building one, and opening stored
        // evidence indexes it once in the background. The gap tally is kept
        // up the same way: its first scan reads the whole store, so a Headers,
        // Cookies or provenance read finds it done.
        let weak = Arc::downgrade(&app);
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(INDEX_INTERVAL);
            loop {
                ticks.tick().await;
                let Some(app) = weak.upgrade() else {
                    break;
                };
                let (root, indexes) = (app.options.artifacts.clone(), app.indexes.clone());
                let (store, gaps) = (app.options.store.clone(), app.gaps.clone());
                let follow_pages = app.live_browser.follower();
                drop(app);
                let _ = tokio::task::spawn_blocking(move || {
                    let deadline = std::time::Instant::now() + INDEX_INTERVAL;
                    follow_pages(deadline);
                    let _ = crate::artifact_lookup::catch_up(&root, deadline);
                    let _ = indexes
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .catch_up(deadline);
                    let _ = gaps.drops(&store, "");
                })
                .await;
            }
        });
        // The request index folds in slices, so a Traffic read waits for the
        // lock at most one slice while a long store is first indexed.
        let weak = Arc::downgrade(&app);
        tokio::spawn(async move {
            loop {
                let Some(app) = weak.upgrade() else {
                    break;
                };
                let index = app.requests.clone();
                drop(app);
                let behind = index
                    .run(|index| {
                        index.refresh(request_index::FOLD_SLICE)?;
                        Ok(!index.is_caught_up())
                    })
                    .await
                    .unwrap_or(false);
                if !behind {
                    tokio::time::sleep(INDEX_INTERVAL).await;
                }
            }
        });
        app
    }
    pub fn router(self: &Arc<Self>) -> Router {
        Router::new().fallback(handle).with_state(self.clone())
    }
    async fn get(&self, path: &str, raw_query: &str, headers: &HeaderMap) -> Result<Response> {
        if path == "/api/vm-debugger/trace" {
            return self
                .owned_vm_debugger
                .trace(raw_query)
                .await
                .map(|value| axum::Json(value).into_response());
        }
        if path == "/api/wasm/functions" || path == "/api/wasm/graph" {
            return self.wasm_graph_route(path, raw_query).await;
        }
        if path == "/api/wasm/runs" {
            return self.wasm_runs_route(raw_query).await;
        }
        if path == "/api/wasm/runs/memory" {
            return self.wasm_run_memory_route(raw_query).await;
        }
        if path == "/api/wasm/pseudocode" {
            return self.wasm_pseudocode_route(raw_query).await;
        }
        if path == "/api/wasm/diff" {
            return self.wasm_diff_route(raw_query).await;
        }
        if path == "/api/wasm/value-flow" {
            return self.wasm_value_flow_route(raw_query).await;
        }
        if path == "/api/wasm/call-sites" {
            return self.wasm_call_sites_route(raw_query).await;
        }
        let q = Query::new(raw_query);
        let replay = self.recording_replay(path, &q).await?;
        let mut value = match path {
            "/api/health" => {
                let capture = self.capture_view();
                json!({"status":"ok","instance_id":self.instance_id,"store":self.options.store,"store_exists":self.options.store.exists(),"trace_store":self.options.trace_store,"trace_store_exists":self.options.trace_store.exists(),"signal_store":self.options.signal_store,"signal_store_exists":self.options.signal_store.exists(),"artifact_store":self.options.artifacts,"artifact_store_exists":self.options.artifacts.exists(),"artifact_receiver_configured":self.options.artifact_socket.is_some(),"artifact_receiver_connected":self.receiver_connected().await,"api_collection_store":self.collection.path,"api_collection_store_exists":self.collection.path.exists(),"local_analyst_store":self.workspace.path,"local_analyst_store_exists":self.workspace.path.exists(),"local_analyst_runner_available":self.analyst.state()["available"],"decoder_available":self.decoder.state()["available"],"broker_connected":capture.source_connected(),"capture_mode":capture.mode.as_str(),"capture_state":capture.state.as_str(),"browser_state":self.live_browser.state(),"debugger_state":"unavailable","api_calls":self.api_calls.document(self.io.available_permits(), self.exports.available_permits())})
            }
            "/api/session/context" => return self.session_context_route(q, headers).await,
            "/api/browser/tabs" => {
                q.only(&[], &[])?;
                self.live_only("No browser was read.")?;
                self.live_browser.tabs().await?
            }
            "/api/browser/snapshot" => {
                let request = crate::browser_page::PageRequest::parse(&q)?;
                self.live_only("No browser was read.")?;
                self.live_browser.snapshot(request).await?
            }
            "/api/browser/screenshot" => {
                let request = crate::native_screen::ShotRequest::parse(&q)?;
                self.live_only("Nothing was captured.")?;
                self.live_browser.screenshot(request).await?
            }
            "/api/analysis/catalog" => analysis_catalog::catalog()?,
            "/api/decoder" => self.decoder.state(),
            "/api/live-wasm" => {
                if !q.0.is_empty() {
                    return Err(Error::bad("Live Wasm state takes no query parameters"));
                }
                self.live_wasm.state()?
            }
            "/api/native-debugger" => self.native_debugger_route(q).await?,
            "/api/native-console" => self.native_console_route().await,
            "/api/native-console/document-start" => self.document_start_route(q).await?,
            "/api/analysis/vm/experiments" => self.vm_experiments.list()?,
            "/api/vm-debugger" => self.owned_vm_debugger.state().await?,
            "/api/wasm" => self.wasm_route(q).await?,
            "/api/wasm/search" => self.wasm_search_route(q).await?,
            "/api/wasm/identification" => self.wasm_identification_route(q).await?,
            "/api/wasm/annotations" => {
                return self.wasm_annotations_route(raw_query, headers).await;
            }
            "/api/artifact-map" => self.artifact_map_route(q).await?,
            "/api/api-collection" | "/api/local-analyst" => {
                return self.library_route(path, headers).await;
            }
            "/api/local-analyst/runner" => self.analyst.state(),
            "/api/source-facts" => self.source_facts_route(q).await?,
            "/api/source-facts/rows" => self.source_fact_rows_route(q).await?,
            "/api/source-format" => self.source_format_route(q).await?,
            "/api/js-invocation-sites" => {
                if !q.0.is_empty() {
                    return Err(Error::bad(
                        "The saved invocation site set takes no query parameters",
                    ));
                }
                self.invocation_site_set().await?
            }
            "/api/js-invocation-sites/resolve" => self.invocation_site_resolve_route(q).await?,
            "/api/request-stack" => self.request_stack_route(q).await?,
            "/api/deobfuscation" => self.deobfuscation_route(q).await?,
            "/api/events" => return self.events_route(q, headers).await,
            "/api/requests" => return self.requests_route(q, raw_query, headers).await,
            "/api/backend-map" => return self.backend_map_route(q, raw_query, headers).await,
            "/api/recording/streams" => self.recording_streams_route(q).await?,
            "/api/recording/functions" => self.recording_functions_route(q).await?,
            "/api/recording/steps" => self.recording_steps_route(q).await?,
            "/api/recording/site" => self.recording_site_route(q).await?,
            "/api/recording/dispatchers" => self.recording_dispatchers_route(q).await?,
            "/api/recording/source" => self.recording_source_route(q).await?,
            "/api/recording/values" => self.recording_values_route(q).await?,
            "/api/recording/locate" => self.recording_locate_route(q).await?,
            _ if path.starts_with("/api/recording/states") => self.vm_states_route(path, q).await?,
            "/api/requests/har" => {
                let credentials = q.credentials()?;
                let query = request_index::RequestQuery::parse_export(
                    &q,
                    raw_query,
                    &["credential_values", "offset", "limit"],
                )?;
                return self.requests_har(query, credentials, q.page()?).await;
            }
            "/api/artifacts" => return self.artifacts_route(q, raw_query, headers).await,
            "/api/events/wait" => {
                q.only(&event_query::EVENT_QUERY_KEYS, &["limit", "timeout_ms"])?;
                return self.wait_for_events(&q).await;
            }
            "/api/session/summary" => return self.session_summary_route(q, headers).await,
            "/api/session/completeness" => {
                return self.session_completeness_route(q, headers).await;
            }
            "/api/origin-trace" => return self.origin_trace_route(q, headers).await,
            "/api/request-headers" => return self.request_headers_route(q, headers).await,
            "/api/request-cookies" => return self.request_cookies_route(q, headers).await,
            "/api/websocket" => return self.websocket_route(q, raw_query, headers).await,
            "/api/websocket/messages" => {
                return self.websocket_messages_route(q, raw_query, headers).await;
            }
            "/api/websocket/message" => self.websocket_message_route(q).await?,
            "/api/websocket/message/content" => {
                return self.websocket_message_content_route(q).await;
            }
            "/api/cookie-provenance" => return self.cookie_provenance_route(q, headers).await,
            "/api/request-signal-profile" => return self.signal_profile_route(q, headers).await,
            "/api/analysis/vm" => return self.vm_analysis_route(q, headers).await,
            "/api/flow-graph" => return self.flow_graph_route(q).await,
            "/api/flow-graph/paths" => return self.flow_paths_route(q).await,
            "/api/xrefs" => self.xrefs_route(q).await?,
            "/api/analysis/vm/host-links" => return self.host_links_route(q, headers).await,
            "/api/analysis/vm/opcodes" => return self.opcode_workspace_route(q, headers).await,
            "/api/artifacts/search" => self.artifact_search_route(q).await?,
            _ if path.starts_with("/api/artifacts/") && path.ends_with("/text") => {
                self.artifact_text_route(path, q).await?
            }
            _ if path.starts_with("/api/artifacts/") && path.ends_with("/content") => {
                return self.artifact_content_route(path, q).await;
            }
            _ if path.starts_with("/api/") => {
                return Err(Error::new(404, "Application resource not found"));
            }
            _ => return self.ui_asset_route(path).await,
        };
        if let Some(replay) = replay {
            self.mark_replay(&mut value, replay).await?;
        }
        Ok(axum::Json(value).into_response())
    }
    async fn ui_asset_route(&self, path: &str) -> Result<Response> {
        let asset = if path == "/" {
            "index.html"
        } else {
            path.strip_prefix('/').unwrap_or("")
        };
        if !UI_ASSETS.contains(&asset) {
            return Err(Error::new(404, "Not found"));
        }
        let path = self.ui_root.join(asset);
        let bytes = tokio::fs::read(path)
            .await
            .map_err(|_| Error::new(404, "Not found"))?;
        Ok(bytes_response(
            bytes,
            if asset.ends_with(".html") {
                "text/html; charset=utf-8"
            } else if asset.ends_with(".css") {
                "text/css; charset=utf-8"
            } else {
                "text/javascript; charset=utf-8"
            },
        ))
    }
    async fn invocation_site_action(&self, value: &Value) -> Result<Value> {
        let store = self.invocation_sites.clone();
        let mut result = match value["action"].as_str() {
            Some("add") => {
                let target = js_invocation_sites::Target::from_fields(
                    value.get("name"),
                    value.get("byte_offset"),
                )?;
                let (document, artifact) = self
                    .resolve_invocation_site(
                        value["session_id"].as_str().unwrap_or_default(),
                        value["artifact_id"].as_str().unwrap_or_default(),
                        &target,
                        value["label"].as_str(),
                    )
                    .await?;
                // A refusal saves nothing; it returns the reason and candidates.
                if document["status"] != "resolved" {
                    json!({"ok": true, "added": false, "resolution": document})
                } else {
                    let saved = js_invocation_sites::saved_from(&document, &artifact)
                        .ok_or_else(|| Error::new(500, "The resolved site could not be saved"))?;
                    self.blocking(move || store.add(saved)).await?;
                    json!({"ok": true, "added": true, "resolution": document})
                }
            }
            Some("remove") => {
                let sha = value["source_sha256"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let anchor = value["anchor_offset"].as_u64().unwrap_or(u64::MAX);
                let anchor = u32::try_from(anchor)
                    .map_err(|_| Error::bad("anchor_offset must be a UTF-16 offset"))?;
                self.blocking(move || store.remove(&sha, anchor)).await?;
                json!({"ok": true, "removed": true})
            }
            Some("clear") => {
                let cleared = self.blocking(move || store.clear()).await?;
                json!({"ok": true, "cleared": cleared})
            }
            _ => return Err(Error::bad("Invocation site action is invalid")),
        };
        result["set"] = self.invocation_site_set().await?;
        Ok(result)
    }
    async fn find_artifact(&self, id: &str) -> Result<Value> {
        if validation::canonical(&json!(id), 64, false, "Artifact ID").is_err() {
            return Err(Error::new(404, "Artifact not found"));
        }
        let root = self.options.artifacts.clone();
        let id = id.to_owned();
        // Wait for the index before taking a shared reader permit.
        let gate = self.artifact_lookup.clone().lock_owned().await;
        self.blocking(move || {
            let _gate = gate;
            evidence::find_artifact(&root, &id)
        })
        .await
    }
    /// The analyst actions take their request whole: a library replacement
    /// or a run's evidence snapshot moves into the work instead of being
    /// copied.
    async fn analyst_action(&self, value: Value) -> Result<Response> {
        let answer = match value["action"].as_str().unwrap_or("") {
            "replace_local_analyst_workspace" => return self.library_save(true, value).await,
            "run_local_analyst_script" => {
                let store = self.workspace.clone();
                let workspace = self.blocking(move || store.load()).await?;
                let run = crate::analyst::Run::new(value, &workspace)?;
                // The script reads the stored, SHA-256 verified bytes of
                // the artifact the page selected, whatever their size.
                let selected = match run.selected() {
                    Some(id) => {
                        let artifact = self.find_artifact(id).await?;
                        run.admit(&artifact)?;
                        let root = self.options.artifacts.clone();
                        let record = artifact.clone();
                        let bytes = self
                            .cancellable(move |cancelled| {
                                evidence::verified_range_cancellable(
                                    &root,
                                    &record,
                                    0,
                                    usize::MAX,
                                    cancelled,
                                )
                            })
                            .await?;
                        Some((artifact, bytes))
                    }
                    None => None,
                };
                self.analyst.run(run, selected).await
            }
            "set_wasm_function_name" => {
                self.annotate(move |store, _| {
                    crate::wasm_annotations::set_function_name(store, &value)
                })
                .await
            }
            "cancel_local_analyst_script" => {
                validation::fields(&value, &["action", "run_id"], "Analyst cancellation")?;
                let cancelled = self.analyst.cancel(&value["run_id"])?;
                Ok(json!({"ok":true,"run_id":value["run_id"],"cancel_requested":cancelled}))
            }
            _ => Err(Error::bad("Analyst workspace action is invalid")),
        };
        answer.map(|value| axum::Json(value).into_response())
    }
    async fn post(&self, path: &str, value: &Value) -> Result<Value> {
        match path {
            "/api/live-wasm/actions" => self.live_wasm.action(value),
            "/api/recording/states/actions" => self.vm_state_action(value).await,
            "/api/wasm/annotations/actions" => {
                let (value, root) = (value.clone(), self.options.artifacts.clone());
                // A carry compares two modules, as heavy as the module diff.
                let reader = if crate::wasm_annotations::compares(&value) {
                    let permit = self.io.clone().acquire_owned().await;
                    Some(permit.map_err(|_| Error::new(503, "Evidence reader is unavailable"))?)
                } else {
                    None
                };
                self.annotate(move |store, cancelled| {
                    crate::wasm_annotations::action(store, &root, &value, cancelled, reader)
                })
                .await
            }
            "/api/native-debugger/actions" => {
                // The command blocks on the peer socket, so it does not run
                // on an async worker.
                let pause = self.native_debugger_pause.clone();
                let command = value.clone();
                tokio::task::spawn_blocking(move || {
                    crate::native_debugger::action(&command, &pause)
                })
                .await
                .map_err(|_| Error::new(500, "Native debugger command failed"))?
            }
            "/api/native-console/actions" => self.native_console_action(value).await,
            "/api/js-invocation-sites/actions" => {
                validation::schema("JsInvocationSiteAction", value, 400)?;
                self.invocation_site_action(value).await
            }
            "/api/session/actions" => {
                validation::schema("SessionAction", value, 400)?;
                if self.options.capture_mode() != CaptureMode::Live {
                    return Err(Error::conflict(
                        "This backend is not a live capture session. No browser was changed.",
                    )
                    .with_code(Code::IdleBackend));
                }
                let recording = self.lifecycle.state() == capture::State::Running;
                self.live_browser.action(value, recording).await
            }
            "/api/browser/actions" => self.browser_action_route(value).await,
            "/api/capture/actions" => {
                validation::schema("CaptureAction", value, 400)?;
                self.capture_action(value).await
            }
            _ => Err(Error::new(404, "Application resource not found")),
        }
    }
    /// Stop and clear change the capture only through `Capture`'s
    /// transitions; `capture` keeps them from interleaving.
    async fn capture_action(&self, value: &Value) -> Result<Value> {
        let mode = self.options.capture_mode();
        if mode != CaptureMode::Live {
            return Err(Error::conflict(format!(
                "{} backend: live capture controls are unavailable",
                if mode == CaptureMode::Demo {
                    "Demo"
                } else {
                    "Idle"
                }
            ))
            .with_code(Code::IdleBackend));
        }
        if !self.lifecycle.controls_available() {
            return Err(Error::conflict("Live capture controls are unavailable"));
        }
        let _guard = self.capture.lock().await;
        let mut removed = None;
        if *value == json!({"action":"stop"}) {
            self.stop_capture().await?;
        } else if *value == json!({"action":"clear","confirm":true}) {
            if self.lifecycle.state().broker_running() {
                return Err(Error::conflict(
                    "Stop native capture before clearing events",
                ));
            }
            let paths = vec![
                self.options.store.clone(),
                self.options.trace_store.clone(),
                self.options.signal_store.clone(),
            ];
            // The recording holds page source and every step the page took, so it
            // goes first: a refusal (its recorder still runs, or a file in it is
            // not private) leaves everything else as it was.
            let recording = self.options.recording_directory.clone();
            removed = match recording {
                Some(directory) => {
                    self.blocking(move || crate::recording_clear::clear(&directory))
                        .await?
                }
                None => None,
            };
            // The index a reader built from the recording and the replays of it
            // hold what the recording held, so they go at once after it: no later step that
            // fails can leave them behind. A clear that refused above removed
            // nothing, and both stay with the recording they describe.
            if let Some(folder) = self.options.store.parent().map(std::path::PathBuf::from) {
                let (recordings, states) = (self.recordings.clone(), self.vm_replay.clone());
                self.blocking(move || {
                    // A replay that still runs would write into what is cleared.
                    states.stop();
                    states.machines.forget();
                    recordings.clear_derived(&folder).map_err(|error| {
                        Error::storage(format!("Clear removed the recording but not what was made from it (its index and its replays): {error}. Clear again to finish."))
                    })
                })
                .await?;
            }
            let recording = match &removed {
                Some(_) => " Only the recording was cleared.",
                None => "",
            };
            let (gaps, sites) = (self.gaps.clone(), self.observation_sites.clone());
            let xrefs = self.xrefs.clone();
            let indexes = self.indexes.clone();
            let cleared = self
                .requests
                .run(move |index| {
                    // On disk before any evidence goes: a clear that cannot say it
                    // happened does not happen, and a verdict over what remains
                    // then says the session was cleared.
                    crate::session_completeness::files::journal_clear(
                        &paths[0],
                        &crate::session_completeness::files::clear_entry([
                            &paths[0], &paths[1], &paths[2],
                        ]),
                    )
                    .map_err(|error| {
                        Error::storage(format!(
                            "The clear could not be recorded in the session folder ({error}), so the events and artifacts stay.{recording} Free disk space or give your user write access to the folder, then clear again."
                        ))
                    })?;
                    index.discard()?;
                    indexes
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .discard()?;
                    gaps.reset();
                    xrefs.clear();
                    // Kept observation sites belong to the evidence being cleared.
                    sites
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clear();
                    evidence::clear_stores(&paths)?;
                    Ok(())
                })
                .await;
            // What the analysis worker and the kept maps say of the records goes
            // with them.
            self.vm_analysis.reset();
            self.clear_backend_maps();
            cleared?;
        } else {
            return Err(Error::bad("Capture action is invalid"));
        }
        let capture = self.capture_view();
        let mut result = json!({"ok":true,"capture_stopped":capture.stopped(),"broker_connected":capture.source_connected(),"capture_state":capture.state.as_str()});
        if let Some(removed) = removed {
            result["recording_removed"] = removed.to_json();
        }
        Ok(result)
    }
}
