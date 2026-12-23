//! Starts a live capture session for `reb-api session start` and the MCP
//! `start_live_session` tool. It runs the same launcher as `make live` and the
//! packaged app, detached from the caller, with named capture options in place
//! of environment variables. A switch the start leaves unset takes the app's
//! default (`StartOptions::resolve`), and none is inherited from the caller's
//! shell.
//!
//! `launch` builds the launcher's environment here. The options are in
//! `options`, the launcher and helper set in `kit`, the session's private
//! files in `session_files`, the launcher process and its log in `launcher`,
//! the started session's backend in `backend`, and one over an ended session's
//! files in `stored`.
use crate::{count_text::plural, home_path::home_path};
use serde_json::{Value, json};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

mod backend;
mod kit;
mod launcher;
mod options;
mod session_files;
mod stored;
mod stores;

pub use options::{StartOptions, Switches};
pub use stored::Stored;

use backend::{instance, open_url};
use kit::{home, kit};
use launcher::{dispatch_sites_left_out, exited, failure, ready, stop, with_option_names};
use session_files::{invocation_sites, named_sites, private_directory, wasm_module_allowlist_file};

const POLL: Duration = Duration::from_millis(200);

/// A ready session. Paths are for local callers; the MCP tool gives only the
/// evidence folder.
#[derive(Debug)]
pub struct Started {
    pub session_id: String,
    pub session_dir: PathBuf,
    pub endpoint: String,
    pub endpoint_file: PathBuf,
    pub instance_id: String,
    pub log_file: PathBuf,
    pub canonical_endpoint: bool,
    pub url_opened: Option<bool>,
    pub url_error: Option<String>,
    /// What the page's tab shows. None without a url, or when the browser
    /// could not be asked.
    pub page_state: Option<String>,
    /// Whether a stored record followed the opened page. Null without a url.
    pub capture_observed: Option<bool>,
    /// How many invocation sites this session armed, when it armed any.
    pub js_invocation_sites_armed: Option<usize>,
    /// JavaScript dispatch sites the launcher left out because this Brave
    /// cannot observe them. None when the launcher did not say.
    pub js_dispatch_sites_left_out: Option<u32>,
    /// The stores the session shares with the others of its root, as the
    /// launcher printed them. Null when it printed none.
    pub stores: Value,
    /// It was started as a complete or a light recording.
    pub records: bool,
    /// The capture browser, when the start named one.
    pub browser: Option<PathBuf>,
    /// Set when the launcher has ended and everything is stored.
    pub launcher_ended: Arc<AtomicBool>,
}

impl Started {
    pub fn document(&self, options: &StartOptions, paths: bool) -> Value {
        let mut value = json!({
            "session_id": self.session_id,
            "endpoint": self.endpoint,
            "instance_id": self.instance_id,
            "canonical_endpoint": self.canonical_endpoint,
            "options": options.effective(),
            "url_opened": self.url_opened,
            "capture_observed": self.capture_observed,
            "js_dispatch_sites_left_out": self.js_dispatch_sites_left_out,
            "stores": self.stores,
        });
        if let Some(error) = &self.url_error {
            value["url_error"] = json!(error);
        }
        if let Some(state) = &self.page_state {
            value["page_state"] = json!(state);
        }
        if let Some(count) = self.js_invocation_sites_armed {
            value["js_invocation_sites_armed"] = json!(count);
        }
        if paths {
            value["session_dir"] = json!(self.session_dir.display().to_string());
            value["endpoint_file"] = json!(self.endpoint_file.display().to_string());
            value["log_file"] = json!(self.log_file.display().to_string());
        }
        value
    }
}

/// Where prepared folders of Shields' filter lists are, one per name. The
/// app's start panel offers the one named `default`.
pub fn shields_lists_root(home: &Path) -> PathBuf {
    home.join(".config/origin-trace/shields-lists")
}

/// The prepared folder a start names. It must be a folder of its own under the
/// root, not a link out of it; the launcher checks what it holds.
fn shields_lists_folder(home: &Path, name: &str) -> Result<PathBuf, String> {
    let folder = shields_lists_root(home).join(name);
    if std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir()) {
        return Ok(folder);
    }
    Err(format!(
        "No filter lists are prepared as {name}: ~/.config/origin-trace/shields-lists/{name} is not a folder. Prepare it with tools/check-brave-parity.py components --out (docs/development/brave-filter-lists.md), or leave shields_lists unset."
    ))
}

impl StartOptions {
    /// Refuses what can be told from the options and the files they name, so
    /// that a start which ends another session first does not end it for
    /// nothing. The launcher checks what those files hold.
    pub fn check(&self) -> Result<(), String> {
        self.validate()?;
        for (name, path) in [
            ("brave_binary", &self.brave_binary),
            ("guest_adapter", &self.guest_adapter),
            ("js_dispatch_sites", &self.js_dispatch_sites),
            ("js_invocation_sites", &self.js_invocation_sites),
        ] {
            if let Some(path) = path.as_ref().filter(|path| !path.is_file()) {
                return Err(format!("{name} is not a file: {}", path.display()));
            }
        }
        if let Some(name) = &self.shields_lists {
            shields_lists_folder(&home()?, name)?;
        }
        if let Some(path) = &self.js_invocation_sites {
            named_sites(path)?;
        }
        Ok(())
    }
}

pub async fn launch(options: &StartOptions) -> Result<Started, String> {
    options.validate()?;
    let kit = kit()?;
    let home = home()?;
    let shields_lists = options
        .shields_lists
        .as_deref()
        .map(|name| shields_lists_folder(&home, name))
        .transpose()?;
    let nonce = format!(
        "{}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id()
    );
    // An explicit root wins, then the operator's REB_LIVE_SESSION_ROOT, as
    // for make live, then the build's own default.
    let sessions_root = options
        .sessions_root
        .clone()
        .or_else(|| {
            std::env::var_os("REB_LIVE_SESSION_ROOT")
                .filter(|root| !root.is_empty())
                .map(home_path)
        })
        .or_else(|| kit.own_root.clone())
        .ok_or("REB_LIVE_SESSION_SCRIPT also needs REB_LIVE_SESSION_ROOT")?;
    let sessions_root = std::path::absolute(&sessions_root)
        .map_err(|error| format!("Cannot use {}: {error}", sessions_root.display()))?;
    private_directory(&sessions_root)?;
    let default_root = [kit.own_root.clone(), Some(kit::app_root(&home))]
        .iter()
        .flatten()
        .any(|root| stores::same_folder(&sessions_root, root));
    let named_root = (!default_root).then_some(&*sessions_root);
    let agent_folder = stores::agent_folder(&home, named_root);
    let agent = agent_folder.join(&nonce);
    private_directory(&agent)?;
    let saved_sites = stores::saved_sites(&agent_folder);
    let armed_sites = invocation_sites(options, &saved_sites, &agent).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&agent);
    })?;
    let module_allowlist = wasm_module_allowlist_file(options, &agent).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&agent);
    })?;
    let log_file = agent.join("launch.log");
    let log = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&log_file)
            .map_err(|error| format!("Cannot create the launch log: {error}"))?
    };
    {
        // The named options lead the log, so what this session was asked for
        // is visible beside what the launcher reports it passed to Brave.
        use std::io::Write;
        let mut named = options.effective();
        if let Some((_, count, _)) = &armed_sites {
            named["js_invocation_site_count"] = json!(count);
        }
        writeln!(&log, "Agent session options: {named}")
            .map_err(|error| format!("Cannot write the launch log: {error}"))?;
    }
    let active_endpoint = if options.publish_canonical_endpoint {
        home.join(".config/origin-trace/reb-api.endpoint")
    } else {
        agent.join("active.endpoint")
    };
    let brave = options
        .brave_binary
        .clone()
        .or_else(|| std::env::var_os("REB_BRAVE_BINARY").map(PathBuf::from))
        .or(kit.brave);
    let mut command = Command::new("/bin/bash");
    command.arg(&kit.script);
    // The packaged app's embedded handshake and any inherited capture switch
    // must not leak into a session whose options were named explicitly.
    for name in [
        "REB_EMBEDDED_SESSION",
        "REB_SESSION_HANDSHAKE",
        "REB_SESSION_OWNER_PID",
        "REB_BRAVE_PROFILE",
        "REB_NATIVE_WASM_GUEST_ADAPTER",
        "REB_NATIVE_WASM_SAMPLES_PER_FUNCTION",
        "REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE",
        "REB_NATIVE_WASM_FUNCTION_ALLOW",
        "REB_NATIVE_WASM_FUNCTION_DENY",
        "REB_NATIVE_WASM_MODULE_ALLOWLIST",
        "REB_NATIVE_JS_DISPATCH_SITES",
        // Invocation sites arm only from a named option, never from the
        // researcher's file or saved set. A named set is strict: a Brave
        // without invocation capture refuses the start instead of dropping it.
        "REB_NATIVE_JS_INVOCATION_SITES",
        "REB_NATIVE_JS_INVOCATION_IF_SUPPORTED",
        "REB_NATIVE_JS_INVOCATION_LIVE",
        "REB_NATIVE_REQUEST_STACKS",
        "REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED",
        // Request stacks are on by default, so an inherited Promise stacks
        // switch would apply silently; only the named option turns it on.
        "REB_NATIVE_PROMISE_STACKS",
        "REB_BRAVE_BINARY",
        // Filter lists change what a page loads, so only the named option
        // turns them on, never an inherited folder.
        "REB_BRAVE_COMPONENTS",
        "REB_CAPTURE_DURATION_SECONDS",
    ] {
        command.env_remove(name);
    }
    // A root named for this start keeps its names and its collection: stores the
    // environment brought along belong to other sessions. A root the environment
    // names stands beside them, named the same way.
    if options.sessions_root.is_some() {
        command
            .env_remove("REB_LOCAL_ANALYST_STORE")
            .env_remove("REB_API_COLLECTION_STORE");
    }
    for (name, path) in &kit.env {
        command.env(name, path);
    }
    // The browser's cache of a named root stays in its profile, inside it.
    if let (None, None, Some(cache)) = (
        named_root,
        std::env::var_os("REB_BRAVE_CACHE_ROOT"),
        &kit.browser_cache,
    ) {
        command.env("REB_BRAVE_CACHE_ROOT", cache);
    }
    let switch = |on: bool| if on { "1" } else { "0" };
    command
        .env("REB_LIVE_SESSION_ROOT", &sessions_root)
        .env("REB_ACTIVE_ENDPOINT_FILE", &active_endpoint)
        // The app's saved invocation sites arm its captures, so agent
        // sessions keep their own saved set and never change the researcher's.
        .env("REB_JS_INVOCATION_SITE_STORE", &saved_sites)
        .env("REB_NATIVE_WASM_DISPATCH", switch(options.wasm_dispatch))
        .env(
            "REB_NATIVE_WASM_CALL_INDIRECT",
            switch(options.wasm_call_indirect),
        )
        // Named or off, never inherited, like the allowances it replaces.
        .env(
            "REB_NATIVE_WASM_EVERY_RECORD",
            switch(options.wasm_every_record),
        )
        .env("REB_NATIVE_QUIET_MODE", switch(options.quiet))
        .env("REB_CAPTURE_CANVAS_IMAGES", switch(options.canvas_images))
        // Request paths, queries and bodies are sensitive: on only when the
        // start names request_content, never from an inherited switch.
        .env(
            "REB_CAPTURE_REQUEST_CONTENT",
            switch(options.request_content),
        )
        // A named request is strict, like named invocation sites: a Brave
        // without the flag refuses. The default is dropped by one, as in the app.
        .env("REB_NATIVE_REQUEST_STACKS", switch(options.request_stacks))
        .env(
            "REB_NATIVE_REQUEST_STACKS_IF_SUPPORTED",
            switch(options.request_stacks_if_supported),
        )
        .env("REB_NATIVE_PROMISE_STACKS", switch(options.promise_stacks))
        // Browser-internal and extension evidence are opt-ins, never inherited.
        .env(
            "REB_CAPTURE_BROWSER_INTERNAL",
            switch(options.browser_internal),
        )
        .env(
            "REB_CAPTURE_EXTENSION_TRAFFIC",
            switch(options.extension_traffic),
        )
        // Document-start Console scripts run code in new matching documents.
        // The browser-session permission comes only from document_start, never
        // from an inherited switch, and it arms nothing by itself.
        .env("REB_CONSOLE_DOCUMENT_START", switch(options.document_start))
        // A page can be paused only in a session that named the experiment,
        // never because the caller's environment had it on.
        .env("REB_NATIVE_DEBUGGER", switch(options.native_debugger))
        // Complete recording slows the page and keeps content, so it is on
        // only when the start names it, never from an inherited switch.
        .env("REB_COMPLETE_RECORDING", switch(options.complete_recording))
        .env("REB_LIGHT_RECORDING", switch(options.light_recording))
        // Settled-value digests are sensitive capture and need named sites.
        .env(
            "REB_NATIVE_JS_INVOCATION_DIGESTS",
            switch(options.js_invocation_digests),
        )
        .env("REB_LOCALHOST_ONLY", switch(options.localhost_only))
        // An agent cannot answer a macOS Keychain prompt, so agent sessions use
        // Chromium's prompt-free mock Keychain, in a research profile of their
        // own. Do not save passwords in it.
        .env("REB_USE_SYSTEM_KEYCHAIN", "0")
        .env(
            "REB_RESEARCH_PROFILE_ROOT",
            stores::browser_profiles(&agent_folder),
        )
        .env("REB_FRESH_PROFILE", switch(options.fresh_profile))
        .env(
            "REB_CAPTURE_CATEGORY_MASK",
            options.category_mask.unwrap_or(4095).to_string(),
        );
    // Unset, the session runs until it is ended.
    if let Some(seconds) = options.duration_seconds {
        command.env("REB_CAPTURE_DURATION_SECONDS", seconds.to_string());
    }
    if let Some(folder) = &shields_lists {
        command.env("REB_BRAVE_COMPONENTS", folder);
    }
    if let Some(path) = &options.guest_adapter {
        command.env("REB_NATIVE_WASM_GUEST_ADAPTER", path);
    }
    if let Some(limit) = options.wasm_samples_per_function {
        command.env("REB_NATIVE_WASM_SAMPLES_PER_FUNCTION", limit.to_string());
    }
    if let Some(limit) = options.wasm_samples_per_indirect_site {
        command.env(
            "REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE",
            limit.to_string(),
        );
    }
    if !options.wasm_function_allow.is_empty() {
        command.env(
            "REB_NATIVE_WASM_FUNCTION_ALLOW",
            options
                .wasm_function_allow
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if !options.wasm_function_deny.is_empty() {
        command.env(
            "REB_NATIVE_WASM_FUNCTION_DENY",
            options
                .wasm_function_deny
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if let Some(path) = &module_allowlist {
        command.env("REB_NATIVE_WASM_MODULE_ALLOWLIST", path);
    }
    if let Some(path) = &options.js_dispatch_sites {
        command.env("REB_NATIVE_JS_DISPATCH_SITES", path);
    }
    if let Some((path, _, live)) = &armed_sites {
        command.env("REB_NATIVE_JS_INVOCATION_SITES", path);
        if *live {
            command.env("REB_NATIVE_JS_INVOCATION_LIVE", "1");
        }
    }
    if let Some(path) = &brave {
        command.env("REB_BRAVE_BINARY", path);
    }
    let output = log
        .try_clone()
        .map_err(|error| format!("Cannot share the launch log: {error}"))?;
    // Everything that can fail is prepared before the launcher starts, so an
    // early error never leaves an unwatched session running.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|error| error.to_string())?;
    let mut read = std::fs::File::open(&log_file).map_err(|error| error.to_string())?;
    {
        use std::os::unix::process::CommandExt;
        // Its own process group keeps the session alive when the caller's
        // terminal or MCP client sends a signal to its group.
        command.process_group(0);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(log)
        .spawn()
        .map_err(|error| format!("Cannot run {}: {error}", kit.script.display()))?;
    let deadline = Instant::now() + Duration::from_secs(options.timeout());
    let mut bytes = Vec::new();
    let mut ready_id = None;
    let started = loop {
        let _ = read.read_to_end(&mut bytes);
        let text = String::from_utf8_lossy(&bytes);
        if let Some(cause) = failure(&text) {
            // The launcher is already exiting; let its cleanup finish first.
            if !exited(&mut child, Duration::from_secs(15)) {
                stop(&mut child);
            }
            return Err(format!(
                "The live session did not start: {}",
                with_option_names(&cause)
            ));
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "The live-session launcher exited ({status}) before capture was ready."
            ));
        }
        if ready_id.is_none() {
            ready_id = ready(&text);
        }
        if let Some(id) = &ready_id {
            let session_dir = sessions_root.join(id);
            let endpoint_file = session_dir.join("research-ui.endpoint");
            if let Ok(endpoint) = std::fs::read_to_string(&endpoint_file) {
                let endpoint = endpoint.trim().to_owned();
                if let Some(instance_id) = instance(&client, &endpoint, "live").await {
                    break Started {
                        session_id: id.clone(),
                        session_dir,
                        endpoint,
                        endpoint_file,
                        instance_id,
                        log_file: log_file.clone(),
                        canonical_endpoint: options.publish_canonical_endpoint,
                        url_opened: None,
                        url_error: None,
                        page_state: None,
                        capture_observed: None,
                        js_invocation_sites_armed: armed_sites.as_ref().map(|(_, count, _)| *count),
                        js_dispatch_sites_left_out: dispatch_sites_left_out(&text),
                        stores: stores::reported(&text),
                        records: options.complete_recording || options.light_recording,
                        browser: brave.clone(),
                        launcher_ended: Arc::default(),
                    };
                }
            }
        }
        if Instant::now() >= deadline {
            stop(&mut child);
            return Err(format!(
                "The live session was not ready within {} and was stopped.",
                plural(options.timeout(), "second", "seconds")
            ));
        }
        tokio::time::sleep(POLL).await;
    };
    // The session outlives this call; reap the launcher when it ends.
    let ended = started.launcher_ended.clone();
    std::thread::spawn(move || {
        let _ = child.wait();
        ended.store(true, Ordering::Release);
    });
    let mut started = started;
    if let Some(url) = &options.url {
        match open_url(&client, &started.endpoint, &started.instance_id, url).await {
            Ok(page) => {
                started.url_opened = Some(page.error.is_none());
                started.url_error = page.error;
                started.page_state = page.state;
                started.capture_observed = Some(page.observed);
            }
            Err(error) => {
                started.url_opened = Some(false);
                started.url_error = Some(error);
            }
        }
    }
    Ok(started)
}

#[cfg(test)]
mod tests;
