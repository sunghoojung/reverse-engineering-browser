//! What a failure, refusal, gap or response body case means, in plain
//! language. The reason itself always stays beside its meaning.

use crate::{count_text::plural, session_completeness::DataUrls};

/// What an `artifact_capture_failed` reason means when the reason alone does
/// not say it. Unknown reasons are reported as they are.
pub(super) fn failure_meaning(reason: &str) -> Option<&'static str> {
    Some(match reason {
        super::refusals::NO_ANSWER => {
            "the artifact receiver had not answered when the capture ended, and the list of stored artifacts does not hold them"
        }
        "disk_reserve" => {
            "storing them would have left less free disk than the artifact receiver's reserve (4 GiB by default). Free space on the store's volume: later artifacts are kept again once there is room"
        }
        "compiled_script_source_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images; each such script_compiled record keeps its source length and digest"
        }
        "complete_recording_credit_wait_expired" => {
            "a complete recording's page thread waited 3 seconds for the browser to copy out earlier script sources and modules, and gave up; that script_compiled record and every later one in the capture keeps its source length and digest, with retention transfer_backlog"
        }
        "stack_script_source_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images; each such script_identity record keeps its source length and digest, and its frames report source_backlog"
        }
        "wasm_module_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images; the module's compile record keeps its length and digest"
        }
        "runtime_typed_array_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images, so a typed array was not copied"
        }
        "runtime_buffer_checkpoint_limit" => {
            "one task kept more waiting than its page thread holds until it ends, 256 MiB of buffers and their scripts, so these were not read. Older builds counted instead: more than 64 buffers in v0.6.1, or 16 through v0.6.0. Builds through v0.6.0 also keep a place for each view a growing Wasm memory has already emptied, so views of the final memory can be among them"
        }
        "runtime_typed_array_session_limit" => {
            "only builds through v0.6.1 report this: a page process had sent its 64 buffer snapshots, or the session had its 1024, so later buffers were not copied. Builds through v0.6.0 stop at 16 and count every repeat of the same content"
        }
        "runtime_buffer_checkpoint_invalid" => {
            "each buffer was detached, resized or shared before its task ended. Builds through v0.6.0 also report every view a growing Wasm memory replaced here"
        }
        "runtime_buffer_wasm_memory_grown" => {
            "the page's Wasm memory grew before the task ended, which empties every earlier view of it. A view made after the last growth covers the same memory and is read as its own snapshot"
        }
        "runtime_buffer_detached" => {
            "the page transferred or detached each buffer before its task ended, so its bytes had left it"
        }
        "canvas_data_url_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images; the canvas.toDataURL call is recorded without its image"
        }
        "generated_artifact_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images, so a generated artifact was not sent"
        }
        "compiled_script_source_not_delivered" => {
            "the renderer's script_compiled record said the text was queued, and the transport refused it or lost it. The record keeps the length and digest, the next compile of the same text sends it again, and this record's parent names the script_compiled record"
        }
        "script_source_capture_disabled" => {
            "the session did not capture request content, which retaining script text needs. The script_compiled record keeps the length and digest"
        }
        "generated_metadata_or_size_limit" => {
            "the browser could not accept the record: a kind and origin it does not admit, no execution context, no URL or one too long, or content that was empty or too short to keep"
        }
        "generated_url_invalid" => {
            "the URL the content came from was empty or longer than the artifact record allows"
        }
        "active_memory_limit" => {
            "the browser had no room in its in-flight pool to hold the bytes while it copied them to the receiver. A later artifact is kept again once there is room"
        }
        "transfer_disconnected" => {
            "the artifact receiver's connection ended or refused the transfer before the bytes were stored"
        }
        "wasm_bytes_too_large_to_copy" => {
            "a WebAssembly call that failed, was blocked or only validated was handed a buffer larger than V8's 1 GiB module limit, so the renderer neither copied, hashed nor stored it. The module's record keeps its outcome and the buffer's length, with retention unavailable and no digest"
        }
        "wasm_error_text_backlog" => {
            "a renderer was still waiting for the browser to copy out 256 MiB of earlier script sources, Wasm modules, buffers and canvas images, so V8's error text for a Wasm module was not sent. The module's compile record keeps its outcome, length and digest"
        }
        "wasm_error_text_not_delivered" => {
            "the renderer's Wasm record said V8's error text was queued, and the transport refused it or lost it. This record's parent names the Wasm module record, which keeps its outcome, length and digest"
        }
        "compiled_script_source_budget" | "compiled_script_source_too_large" => {
            "a source budget or size limit of the browser that recorded this session. Current capture keeps every source whole"
        }
        _ => return None,
    })
}

/// What the capture leaves out on purpose. It records these reasons as the same
/// event as a failure, but no evidence of the page is lost.
pub(super) fn exclusion_meaning(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "runtime_buffer_no_vm_signal" => {
            "the script that made them shows no sign of a virtual machine. Each page thread reports this once, not once per buffer"
        }
        "allocating_script_url_unavailable" => {
            "the browser's own pages, such as the New Tab page, or an extension made them. Builds through v0.6.0 also leave out buffers of a page script whose name is not a plain URL"
        }
        _ => return None,
    })
}

/// The name of one record of `category`, and of several.
fn content_nouns(category: &str) -> (&'static str, &'static str) {
    match category {
        "request_body" => ("request body", "request bodies"),
        "response_body" => ("response body", "response bodies"),
        "request_headers" => ("request header block", "request header blocks"),
        "response_headers" => ("response header block", "response header blocks"),
        "cookie_list" => ("cookie list", "cookie lists"),
        _ => ("full request target", "full request targets"),
    }
}

pub(super) fn content_meaning(category: &str, reason: &str, count: u64) -> String {
    let (one, many) = content_nouns(category);
    let (were, their, they, them) = if count == 1 {
        ("was", "its", "it is", "it")
    } else {
        ("were", "their", "they are", "them")
    };
    let headers = matches!(
        category,
        "request_headers" | "response_headers" | "cookie_list"
    );
    let why = match reason {
        "not_captured_block_limit" if category == "cookie_list" => {
            format!("{were} longer than a cookie list record can describe (4 GiB), or than the 2 MiB list limit of the browser that recorded this session, so only {their} counts and size are recorded")
        }
        "not_captured_block_limit" => {
            format!("{were} longer than a header record can describe (4 GiB), or than the 320 KiB block limit of the browser that recorded this session, so only {their} header count and size are recorded")
        }
        "not_captured_session_budget" if headers => {
            format!("arrived after {their} configuration retained 64 MiB of header blocks and cookie lists, a limit of the browser that recorded this session. Current capture has none")
        }
        "not_captured_session_budget" | "not_retained_session_budget" => {
            "arrived after this session's content budget was used, a limit of the browser that recorded this session. Current capture keeps every body and target whole".to_owned()
        }
        "not_captured_disk_reserve" => {
            format!("{were} refused because storing {them} would have left less free disk than the artifact receiver's reserve (4 GiB by default). Free space on the store's volume: later content is kept again once there is room")
        }
        "not_captured_url" if headers => {
            "had a hop the capture no longer tracked, or, from an older browser, a URL that is not HTTP(S) or is longer than 8 KiB".to_owned()
        }
        "captured_truncated" => {
            format!("{were} longer than 16 MiB, so only {their} first 16 MiB is retained, a limit of the browser that recorded this session. Current capture keeps every body whole")
        }
        "not_captured_type" => {
            "held an image, audio, video or a font that a page element loads, which the browser that recorded this session skipped. Current content sessions keep them".to_owned()
        }
        "not_captured_body_kind" => {
            format!("had a part the browser does not read, so {they} described but not read")
        }
        "not_captured_read_incomplete" => {
            "had a file, blob or stream part that changed, failed or was cancelled before it was read whole".to_owned()
        }
        "not_captured_credential_form" => {
            "came from a password form post, which keeps neither bytes nor a digest".to_owned()
        }
        "not_captured_url" => {
            "had no HTTP(S) URL, or exceeded Chromium's URL limit, in the browser that recorded this session. Current capture keeps every body".to_owned()
        }
        "not_retained_url" => "exceeded Chromium's 2 MiB URL limit".to_owned(),
        "not_captured_transfer_refused" if category == "response_body" => {
            format!("{were} refused by the in-flight memory pool, the artifact channel or the receiver. An older browser also gave this reason for the text of a data: document, which nothing refused")
        }
        "not_captured_artifact_unavailable" | "not_retained_artifact_unavailable" => {
            "had no artifact channel: the Artifact category was off or the receiver was disconnected".to_owned()
        }
        _ => format!("{were} refused by the in-flight memory pool, the artifact channel or the receiver"),
    };
    format!("{} {why}.", plural(count, one, many))
}

/// Long URLs that name no server. Each keeps its length and first 116 bytes.
pub(crate) fn long_data_url_meaning(urls: DataUrls) -> String {
    let mut text = format!(
        "{} recorded by length and first 116 bytes, on purpose: a page that holds its images as data: URLs would otherwise be stored twice.",
        plural(
            urls.left_out(),
            "long URL with no server, such as the data: URL of an image inside a page, is",
            "long URLs with no server, such as the data: URLs of images inside a page, are"
        )
    );
    if urls.canvas_images > 0 {
        text += &format!(
            " {} read off a canvas, which this session keeps whole (canvas_data_url).",
            plural(
                urls.canvas_images,
                "is an image a script",
                "are images a script"
            )
        );
    }
    if urls.others > 0 {
        text += " The rest of a URL is in this session only where a stored document, style sheet or script holds it. An image's record does not say whether a script made the URL.";
    }
    text + " This is a named exclusion, not a gap."
}

/// Those a script asked for, whose bytes may have been made while it ran.
pub(crate) fn script_data_url_meaning(count: u64) -> String {
    format!(
        "{} recorded by length and first 116 bytes. The rest is in this session only if the text of a stored script holds it, which is not checked: a URL the script made as it ran is lost.",
        plural(
            count,
            "long URL with no server that a script asked for, such as a fetch() of a data: URL, is",
            "long URLs with no server that scripts asked for, such as a fetch() of a data: URL, are"
        )
    )
}

/// Whether a gap reason counts Wasm sampling windows and not records. The
/// renderer names each of these once per window and stream, however many
/// executions the window left out; the browser's own reasons
/// (`_browser_`, `_unbound` and the rest) take one record's slot each.
pub(crate) fn counts_windows(reason: &str) -> bool {
    filled_window(reason)
        || ["dispatch", "indirect", "execution"].iter().any(|stream| {
            reason
                .strip_prefix("native_wasm_")
                .and_then(|rest| rest.strip_prefix(stream))
                .is_some_and(|rest| {
                    matches!(rest, "_filtered" | "_input_unavailable" | "_module_backlog")
                })
        })
}

/// Whether a gap reason names what the researcher's own sample policy left
/// out (an allow or deny list of modules or functions). It is not evidence the
/// capture failed to keep, so it is named apart and is in no total of losses.
/// The UI decides by the same ending (`isSamplePolicyReason`).
pub(crate) fn excluded_by_filter(reason: &str) -> bool {
    reason.ends_with("_filtered")
}

/// A window that ended early because its sampling budget was used up.
fn filled_window(reason: &str) -> bool {
    matches!(
        reason,
        "native_wasm_dispatch_budget_incomplete"
            | "native_wasm_indirect_budget_incomplete"
            | "native_wasm_execution_budget_incomplete"
            | "native_wasm_dispatch_function_budget_incomplete"
            | "native_wasm_indirect_function_budget_incomplete"
            | "native_wasm_dispatch_site_budget_incomplete"
            | "native_wasm_indirect_site_budget_incomplete"
    )
}

/// Plain-language meaning of a producer gap reason, from its shape. The reason
/// itself stays in the check, so an unfamiliar one is never hidden.
pub(super) fn gap_meaning(reason: &str) -> &'static str {
    if reason == "service_worker_page_decision_unshared" {
        "A service-worker request's class 68 answer was evicted before its other half asked, so that half decided alone: the request may have one half recorded without the other, as a row without a tab, or one half left out. The count is the evicted answers (protocol/native-network-v3.md)."
    } else if reason == "native_script_cookie_reads_unwritten" {
        "A renderer process ended before it wrote how many cookie reads it had made since its last record of them: it crashed, was killed or did not answer in time, or a page thread was inside a cookie read until the capture ended. The reads that are recorded are exact, and every cookie name a script read is recorded at its first read. The count is renderer processes, not reads (protocol/native-stream-end-v1.md)."
    } else if reason == "native_vm_step_counts_unwritten" {
        "A renderer process ended before it wrote how many VM steps it had left out since its last count of them: it crashed, was killed or did not answer in time. The steps that are recorded are exact, and its omitted counts are too low by a number nobody knows. The count is renderer processes, not steps (protocol/native-stream-end-v1.md)."
    } else if reason == "native_gap_reasons_unwritten" {
        "A full queue had refused a reason for a gap, and the renderer process that kept it ended before the queue had room again. Observations of this process can be missing for a reason that is in no record. The count is renderer processes, not reasons (protocol/native-stream-end-v1.md)."
    } else if reason == "native_js_invocation_ids_exhausted" {
        "V8 used every invocation ID of this renderer process, so its later calls of tracked functions were not recorded. A new session starts new renderer processes."
    } else if reason == "native_js_dispatch_ids_exhausted" {
        "One V8 isolate used every dispatch activation ID it has, so later activations of armed dispatch sites in it were not recorded. A renderer process has one isolate for its documents and one for each worker, and the others are not affected. A new session starts new ones."
    } else if reason == "native_wasm_module_backlog" {
        "A renderer's 256 MiB artifact credit had less room left than these Wasm records' module copies needed, because the browser had not yet copied out earlier modules, scripts and buffers, so those records were not sent; a record with a smaller module, or one naming a module already sent, could still be. The count is the refused records: the build that recorded this session named each one in its own sequence slot (protocol/native-wasm-dispatch-v1.md)."
    } else if reason == "native_guest_module_backlog" {
        "A renderer's 256 MiB artifact credit had less room left than these Wasm records' module copies needed, because the browser had not yet copied out earlier modules, scripts and buffers, so those records were not sent; a record with a smaller module, or one naming a module already sent, could still be. The count is guest adapter configurations, not records: an adapter names this once per configuration (protocol/native-wasm-guest-v1.md)."
    } else if reason.ends_with("_module_backlog") {
        "A renderer's 256 MiB artifact credit had less room left than these Wasm records' module copies needed, because the browser had not yet copied out earlier modules, scripts and buffers, so those records were not sent; a record with a smaller module, or one naming a module already sent, could still be. The count is sample windows, not records: each Wasm stream names this once per sample window (the first execution after a window's second closes it, and a budget reset or a new configuration closes it sooner), and br_table and call_indirect keep the refused sites as overflow identities and an omitted count (protocol/native-wasm-dispatch-v1.md)."
    } else if matches!(
        reason,
        "recording_rings_unavailable"
            | "recording_ring_limit_reached"
            | "recording_process_without_probe"
    ) {
        "A renderer of a complete recording ran without a ring or without a probe, so the page script it ran is not in the recording. get_session_completeness counts it as a loss of the recording with the verifier's own reasons (protocol/native-recording-stream-v1.md)."
    } else if excluded_by_filter(reason) {
        "A sample policy excluded these observations before a sample slot was taken. Retained observations are unchanged."
    } else if reason.contains("limit_or_invalid") || reason.contains("module_invalid") {
        "The record was malformed or outside a structural bound, so it was refused before a sample slot was taken."
    } else if filled_window(reason) {
        "A one-second Wasm sampling budget filled. Retained samples are exact, and the next second samples again. The count is the windows that filled, not lost records. A session started with wasm_every_record has no such window (protocol/native-wasm-dispatch-v1.md)."
    } else if reason.contains("_parent_") {
        "The activation or dispatch these observations ran under could not be established, so they are recorded without that link."
    } else if reason.contains("budget") || reason.contains("limit") || reason.contains("capped") {
        "A sampling budget or limit was reached, so later occurrences were not sampled. Sample fewer sites, or start a new session for a fresh budget."
    } else if reason.contains("unavailable") || reason.contains("lost") {
        "A capture stage was unavailable, so these observations were not recorded."
    } else if reason.contains("unbound") || reason.contains("unresolved") {
        "The browser could not tell which Wasm module these observations belong to, so it refused them and they were not kept."
    } else if reason.contains("mismatch") {
        "These observations came with another Wasm module or guest adapter than the one this session tracks, so they were refused and not kept."
    } else if reason.contains("unsupported") || reason.contains("left_liftoff") {
        "This execution was outside document Liftoff code, so it was named and not sampled."
    } else {
        "The capture refused or dropped these observations for this reason."
    }
}

/// What the first check a refused record failed means
/// (protocol/broker-refusal-v1.md).
pub(super) fn refusal_meaning(reason: &str) -> &'static str {
    match reason {
        "protocol_version" => "an event protocol version this broker does not read",
        "header_size" => "a header size other than 144 bytes",
        "process_id" => "the process ID the broker reserves for its own records",
        "payload_size" => "a payload size over 128 bytes",
        "reserved" => "reserved bytes that are not zero",
        "category" => "an unknown category",
        "type" => "an unknown event type, or a broker_refusal a producer sent",
        "flags" => "unknown flags",
        "network_class" => "a scheme class or loader kind this record cannot carry",
        _ => "a payload its type's validator refused",
    }
}

/// What each request's response body case of the request index means
/// (protocol/native-network-v3.md "Bodies the proxy never sees").
pub(super) fn body_case_meaning(case: &str) -> &'static str {
    match case {
        "captured" => "retained in full",
        "captured_truncated" => {
            "retained up to the 16 MiB capture limit of the browser that recorded this session"
        }
        "partial" => "still arriving; the newest snapshot is retained",
        "aborted" => "the network failed mid-body; what arrived is retained",
        "cancelled" => "the page or browser stopped reading; what arrived is retained",
        "unobserved" => "its end was not seen, so it may not be whole; what arrived is retained",
        "empty" => {
            "the body had no bytes; an older browser also says this of a body it blocked (blocked_by_orb)"
        }
        "not_modified" => "HTTP 304: the server sent no body",
        "redirected" => {
            "answered with a redirect that nothing followed, or redirected and then ended with no other response; Chromium discards redirect bodies"
        }
        "not_captured_type" => {
            "images, audio, video or fonts that page elements load, which the browser that recorded this session skipped"
        }
        "not_captured_artifact_unavailable" => {
            "no artifact channel: the Artifact category was off or the receiver was disconnected"
        }
        "not_captured_transfer_refused" => {
            "refused by the in-flight memory pool, the artifact channel or the receiver, or, from an older browser, the text of a data: document"
        }
        "not_captured_session_budget" => {
            "arrived after the response body budget of the browser that recorded this session was used"
        }
        "not_captured_disk_reserve" => {
            "refused by the artifact receiver's free-disk reserve; earlier snapshots it kept are retained"
        }
        "blocked_by_orb" => {
            "Chromium's Opaque Response Blocking kept a body of another origin from the page, which got an empty one or a network error. The response body record of an empty one has the size the server announced, if it did"
        }
        "malformed" => "the response body record is malformed",
        "source_artifact" => "a script or Wasm response, retained as a source artifact",
        "no_record" => {
            "the browser saw a response but no body record is indexed: not a content capture session, still arriving, or answered by Shields itself"
        }
        "memory_cache" => "reused from Blink's memory cache: no request was made",
        "service_worker" => {
            "answered by a service worker, and the answer was not recorded: the browser that recorded this session does not record them, or could not record this one"
        }
        "failed_before_response" => "failed before any response",
        "cancelled_before_response" => "cancelled before any response",
        "interrupted" => "observation ended before the outcome was known",
        "end_lost" => {
            "a service worker ended it, but its start slot was reused, so its outcome was not recorded"
        }
        "pending" => "no response or end yet",
        "preflight" => {
            "the answer to a CORS preflight, whose body the network service discards unread"
        }
        "websocket" => {
            "a WebSocket, which has no response body: get_websocket_messages has what it carried"
        }
        "renderer_answered" => {
            "answered in the renderer without a URL loader (data:, blob: and other local schemes)"
        }
        _ => "ended with no response record",
    }
}
