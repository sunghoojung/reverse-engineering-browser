//! The detached launcher process: stopping it, and reading the session id or
//! the failure it logs, with the named option beside each switch it names.

use std::{
    process::Child,
    time::{Duration, Instant},
};

const READY_LINE: &str = "Origin Trace live session ";
const FAILURE_LINE: &str = "REB_LIVE_SESSION_FAILURE: ";
const LEFT_OUT_LINE: &str = "REB_LIVE_SESSION_JS_DISPATCH_LEFT_OUT: ";

/// Waits for a launcher that is already exiting, such as after its failure
/// line, so its own cleanup can finish.
pub(super) fn exited(child: &mut Child, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Stops a launcher that has not reported a ready session. Its own trap stops
/// the browser and every helper it started. If it does not exit, its whole
/// process group, which holds those helpers, is killed.
pub(super) fn stop(child: &mut Child) {
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    if exited(child, Duration::from_secs(10)) {
        return;
    }
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    let _ = child.wait();
}

pub(super) fn failure(log: &str) -> Option<String> {
    log.lines()
        .rev()
        .find_map(|line| line.split_once(FAILURE_LINE).map(|(_, cause)| cause))
        .map(|cause| cause.chars().take(1000).collect())
}

/// Launcher refusals name its environment switches. An agent sets named
/// options instead, so the switch's option is named beside the cause.
pub(super) fn with_option_names(cause: &str) -> String {
    let names = [
        ("REB_CAPTURE_REQUEST_CONTENT", "request_content"),
        ("REB_NATIVE_REQUEST_STACKS", "request_stacks"),
        ("REB_NATIVE_PROMISE_STACKS", "promise_stacks"),
        ("REB_CONSOLE_DOCUMENT_START", "document_start"),
        ("REB_NATIVE_DEBUGGER", "native_debugger"),
        ("REB_COMPLETE_RECORDING", "complete_recording"),
        ("REB_LIGHT_RECORDING", "light_recording"),
        ("REB_CAPTURE_BROWSER_INTERNAL", "browser_internal"),
        ("REB_CAPTURE_EXTENSION_TRAFFIC", "extension_traffic"),
        ("REB_FRESH_PROFILE", "fresh_profile"),
        ("REB_BRAVE_COMPONENTS", "shields_lists"),
        ("REB_CAPTURE_DURATION_SECONDS", "duration_seconds"),
        (
            "REB_NATIVE_JS_INVOCATION_SITES",
            "js_invocation_sites or js_invocation_saved_sites",
        ),
        ("REB_NATIVE_JS_INVOCATION_DIGESTS", "js_invocation_digests"),
        ("REB_NATIVE_JS_DISPATCH_SITES", "js_dispatch_sites"),
        ("REB_NATIVE_WASM_GUEST_ADAPTER", "guest_adapter"),
        ("REB_NATIVE_WASM_DISPATCH", "wasm_dispatch"),
        ("REB_NATIVE_WASM_CALL_INDIRECT", "wasm_call_indirect"),
        (
            "REB_NATIVE_WASM_SAMPLES_PER_FUNCTION",
            "wasm_samples_per_function",
        ),
        (
            "REB_NATIVE_WASM_SAMPLES_PER_INDIRECT_SITE",
            "wasm_samples_per_indirect_site",
        ),
        ("REB_NATIVE_WASM_FUNCTION_ALLOW", "wasm_function_allow"),
        ("REB_NATIVE_WASM_FUNCTION_DENY", "wasm_function_deny"),
        ("REB_NATIVE_WASM_MODULE_ALLOWLIST", "wasm_module_allowlist"),
        ("REB_NATIVE_WASM_EVERY_RECORD", "wasm_every_record"),
        ("REB_NATIVE_QUIET_MODE", "quiet"),
        ("REB_CAPTURE_CANVAS_IMAGES", "canvas_images"),
        ("REB_CAPTURE_CATEGORY_MASK", "category_mask"),
        ("REB_BRAVE_BINARY", "brave_binary"),
    ];
    let named = names
        .iter()
        .filter(|(switch, _)| {
            cause.match_indices(switch).any(|(at, _)| {
                !cause[at + switch.len()..]
                    .starts_with(|c: char| c == '_' || c.is_ascii_uppercase())
            })
        })
        .map(|(switch, option)| format!("{switch} is the option {option}"))
        .collect::<Vec<_>>();
    if named.is_empty() {
        cause.to_owned()
    } else {
        format!("{cause} (For this start: {}.)", named.join("; "))
    }
}

/// How many JavaScript dispatch sites the launcher says it left out of this
/// session, 0 included. It says so before its ready line. None when it did not
/// say, which is never read as 0.
pub(super) fn dispatch_sites_left_out(log: &str) -> Option<u32> {
    log.lines().find_map(|line| {
        let count = line.strip_prefix(LEFT_OUT_LINE)?;
        count
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| count.parse().ok())
            .flatten()
    })
}

pub(super) fn ready(log: &str) -> Option<String> {
    log.lines().find_map(|line| {
        let id = line.strip_prefix(READY_LINE)?.trim();
        (!id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| id.to_owned())
    })
}
