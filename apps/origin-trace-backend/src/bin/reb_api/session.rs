//! `reb-api session start`, which runs the same launcher as `make live`.
use super::cli::SessionCommand;

#[cfg(unix)]
pub(super) async fn run_session(
    command: SessionCommand,
) -> Result<i32, Box<dyn std::error::Error>> {
    let SessionCommand::Start {
        url,
        wasm_dispatch,
        wasm_call_indirect,
        wasm_samples_per_function,
        wasm_samples_per_indirect_site,
        wasm_function_allow,
        wasm_function_deny,
        wasm_module_allowlist,
        wasm_every_record,
        guest_adapter,
        js_dispatch_sites,
        quiet,
        category_mask,
        duration_seconds,
        localhost_only,
        canvas_images,
        request_content,
        request_stacks,
        promise_stacks,
        document_start,
        native_debugger,
        complete_recording,
        light_recording,
        browser_internal,
        extension_traffic,
        fresh_profile,
        shields_lists,
        js_invocation_sites,
        js_invocation_saved_sites,
        js_invocation_digests,
        confirm_sensitive_capture,
        publish_canonical_endpoint,
        brave_binary,
        sessions_root,
        timeout_seconds,
    } = command;
    let mut options = origin_trace_backend::session_launch::StartOptions {
        url,
        wasm_samples_per_function,
        wasm_samples_per_indirect_site,
        wasm_function_allow,
        wasm_function_deny,
        wasm_module_allowlist,
        wasm_budget_malformed: false,
        guest_adapter,
        js_dispatch_sites,
        category_mask,
        duration_seconds,
        localhost_only,
        browser_internal,
        extension_traffic,
        fresh_profile,
        shields_lists,
        promise_stacks,
        native_debugger,
        complete_recording,
        light_recording,
        js_invocation_sites,
        js_invocation_saved_sites,
        confirm_sensitive_capture,
        publish_canonical_endpoint,
        brave_binary,
        timeout_seconds,
        sessions_root,
        ..Default::default()
    };
    options.resolve(origin_trace_backend::session_launch::Switches {
        wasm_dispatch,
        wasm_call_indirect,
        quiet,
        canvas_images,
        request_content,
        request_stacks,
        document_start,
        js_invocation_digests,
        wasm_every_record: wasm_every_record.then_some(true),
    });
    match origin_trace_backend::session_launch::launch(&options).await {
        Ok(started) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&started.document(&options, true))?
            );
            Ok(0)
        }
        Err(error) => {
            eprintln!("{error}");
            Ok(1)
        }
    }
}
#[cfg(not(unix))]
pub(super) async fn run_session(_: SessionCommand) -> Result<i32, Box<dyn std::error::Error>> {
    Err("Live sessions start only on macOS and Linux".into())
}
