//! Bounded discovery, not another evidence export. Never include source, bodies,
//! debugger endpoint tokens, arbitrary titles, or URL credentials/query/path.
use crate::error::{Error, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Instant};

pub const ITEMS: usize = 16;

/// Same acceptance rule as `/api/health` `instance_id` and `X-REB-Expected-Instance`.
/// A non-matching value is omitted rather than trimmed into a different identity.
fn precondition_instance(value: &Value) -> Value {
    value
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
        })
        .map(|id| json!(id))
        .unwrap_or(Value::Null)
}
/// Answers whether this process is the ready live session: live capture mode
/// with its native event broker connected. Availability only: it does not
/// authorize effects or claim capture completeness.
pub fn live_admission(capture_mode: &str, broker_connected: bool) -> &'static str {
    match capture_mode {
        "live" if broker_connected => "ready",
        "live" => "native_capture_unavailable",
        "idle" => "idle",
        _ => "not_live_capture",
    }
}
pub(crate) fn url_label(value: &Value) -> Value {
    let Some(text) = value.as_str().filter(|text| text.len() <= 65536) else {
        return Value::Null;
    };
    let Ok(url) = url::Url::parse(text) else {
        return Value::Null;
    };
    match url.scheme() {
        "http" | "https" => {
            let origin = url.origin().ascii_serialization();
            if origin.len() <= 256 {
                json!(origin)
            } else {
                Value::Null
            }
        }
        "wasm" => {
            // Only the conventional browser-generated hex module label is kept.
            let label = url.path().trim_start_matches('/');
            if url.host_str() == Some("wasm")
                && !label.is_empty()
                && label.len() <= 64
                && label.bytes().all(|byte| byte.is_ascii_hexdigit())
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
            {
                json!(format!("wasm://wasm/{label}"))
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    }
}

/// What this session's launcher passed to Brave, as labels: whether request
/// content and Canvas images are retained, whether document-start Console
/// scripts are permitted, whether the pausing debugger experiment is on, and
/// what invocation capture armed. Counts and
/// switches only; site labels and source URLs stay in get_js_invocation_sites.
pub fn capture_options(options: &crate::config::Options, invocation: &Value) -> Value {
    let live = options.capture_mode() == crate::config::CaptureMode::Live;
    json!({
        "source": if live { "launcher" } else { "not_live" },
        "request_content": live && options.session_request_content,
        "canvas_images": live && options.session_canvas_images,
        "request_stacks": live && options.session_request_stacks,
        "document_start": if live && options.session_document_start {
            "permitted"
        } else {
            "not_permitted"
        },
        // The launcher passes the debugger socket only when the session turned
        // the experiment on, so the flag is the label.
        "native_debugger": live && options.native_debugger_socket.is_some(),
        // Passed only for a session whose Brave defines the switch, beside the
        // request content it needs; a label, not a proof of completeness.
        "complete_recording": live && options.session_complete_recording,
        "light_recording": live && options.session_light_recording,
        "shields_lists": shields_lists(&options.store),
        "js_invocation": {
            "state": invocation["state"],
            "live": invocation["live"],
            "count": invocation["count"],
            "digests": invocation["digests"],
        },
        "wasm_sampling": wasm_sampling(options),
    })
}

/// Whether Shields blocked by filter lists in this session, from the launcher's
/// stored configuration, so a stored session answers as the live one did. The
/// launcher writes `loaded` only after Brave compiled the lists it was given. A
/// session without the record, or with one the launcher does not write, is
/// `unknown`, never `off`. The filters of the profile's own are null in a record
/// written before the launcher counted them.
fn shields_lists(store: &Path) -> Value {
    use crate::session_completeness::files::{Record, configuration};
    let unknown = json!({"state": "unknown", "default_list_version": null,
        "default_list_sha256": null, "components": 0,
        "custom_filters": null, "subscribed_lists": null});
    let Record::Present(configuration) = configuration(store) else {
        return unknown;
    };
    let lists = &configuration["shields_lists"];
    let text = |name: &str, valid: &dyn Fn(u8) -> bool| {
        lists[name]
            .as_str()
            .filter(|text| !text.is_empty() && text.len() <= 64 && text.bytes().all(valid))
    };
    let version = text("default_list_version", &|byte| {
        byte.is_ascii_digit() || byte == b'.'
    });
    let digest = text("default_list_sha256", &|byte| byte.is_ascii_hexdigit());
    let own = |name: &str| lists[name].as_u64();
    let (custom, subscribed) = (own("custom_filters"), own("subscribed_lists"));
    let named = version.is_some() && digest.is_some_and(|digest| digest.len() == 64);
    match (lists["state"].as_str(), lists["components"].as_u64()) {
        (Some("off"), Some(0)) => json!({"state": "off", "default_list_version": null,
            "default_list_sha256": null, "components": 0,
            "custom_filters": custom, "subscribed_lists": subscribed}),
        (Some(state @ ("loading" | "loaded" | "not_confirmed")), Some(count)) if named => {
            json!({"state": state, "default_list_version": version,
                "default_list_sha256": digest, "components": count,
                "custom_filters": custom, "subscribed_lists": subscribed})
        }
        _ => unknown,
    }
}

/// The browser's full Wasm records per stream per sample window
/// (`kNativeWasmDispatchSampleBudget`).
const WASM_RECORDS_PER_WINDOW: u32 = 1024;

/// Version 1 of the session's Wasm sampling: the streams that record, the
/// one-second window, and the policy the launcher passed, as counts. Null when
/// neither stream records or the backend is not live. An allowance the
/// launcher did not name is null: the browser's own default applies, which
/// this backend does not know for every build. `every_record` says the
/// session keeps every record the filters admit; it then has no window budget
/// or allowance, so `records_per_window` is null too. `reset` says whether
/// `reset_wasm_sample_budgets` has a reset file to write.
pub fn wasm_sampling(options: &crate::config::Options) -> Value {
    if options.capture_mode() != crate::config::CaptureMode::Live
        || !(options.session_wasm_dispatch || options.session_wasm_call_indirect)
    {
        return Value::Null;
    }
    let streams = [
        (options.session_wasm_dispatch, "br_table"),
        (options.session_wasm_call_indirect, "call_indirect"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect::<Vec<_>>();
    json!({
        "version": 1,
        "streams": streams,
        "window_ms": 1000,
        "every_record": options.session_wasm_every_record,
        "records_per_window": (!options.session_wasm_every_record).then_some(WASM_RECORDS_PER_WINDOW),
        "samples_per_function": options.session_wasm_samples_per_function,
        "samples_per_indirect_site": options.session_wasm_samples_per_indirect_site,
        "function_allow_count": options.session_wasm_function_allow_count.unwrap_or(0),
        "function_deny_count": options.session_wasm_function_deny_count.unwrap_or(0),
        "module_allowlist": options.session_wasm_module_allowlist,
        "reset": if options.wasm_budget_reset_file.is_some() {
            "available"
        } else {
            "unavailable"
        },
    })
}

/// The CDP debugger was removed. Version 1 keeps its debugger fields with
/// fixed retired values so existing clients still parse the context; no
/// target, script or debugger generation is ever reported.
pub fn retired_debugger(instance_id: &str) -> Value {
    json!({
        "instance_id": precondition_instance(&json!(instance_id)),
        "debugger_state": "unavailable",
        "generation": 0,
        "debugger_protocol_version": 1,
        "target_document_epoch": 0,
        "capture_epoch": 0,
        "target": null,
        "wasm_scripts": [],
        "wasm_scripts_omitted": 0,
        "debugger_etag": "\"debugger-0\"",
    })
}

/// The newest Wasm modules of the whole manifest, found through the artifact
/// lookup index, and how many more it holds; never reads artifact blobs or
/// launches a browser. While the index catches up the inventory says how far
/// it got. `list_artifacts` with `kind=wasm` pages the rest.
pub fn artifacts(root: &Path) -> Result<Value> {
    let wasm = crate::artifact_lookup::wasm(
        root,
        ITEMS,
        Instant::now() + crate::artifact_lookup::LOOKUP_DEADLINE,
    )
    .map_err(|error| {
        Error::new(
            500,
            format!(
                "Session context artifact manifest is unavailable: {}",
                error.message
            ),
        )
        .with_reason(error.reason)
    })?;
    let items = wasm
        .newest
        .iter()
        .map(|record| {
            json!({
                "artifact_id": record["artifact_id"], "session_id": record["session_id"],
                "url": url_label(&record["url"]), "byte_length": record["byte_size"].as_u64().filter(|n| *n <= crate::validation::MAX_SAFE_INTEGER),
                "sha256": record["sha256"], "script_id": null,
            })
        })
        .collect::<Vec<_>>();
    let scope = if wasm.stopped.is_some() {
        "stopped"
    } else if wasm.complete {
        "store"
    } else {
        "indexing"
    };
    Ok(json!({
        "items_omitted": wasm.total.saturating_sub(items.len() as u64),
        "items": items,
        "window_truncated": scope != "store",
        "scope": scope,
        "scan_end": wasm.indexed_to.to_string(),
        "store_end": wasm.file_end.to_string(),
    }))
}

pub async fn with_artifacts(
    mut context: Value,
    artifacts: impl std::future::Future<Output = Result<Value>>,
) -> Result<Value> {
    context["wasm_artifacts"] = artifacts.await?;
    context["consistency"] = json!("independent_debugger_snapshot_and_manifest_tail");
    Ok(context)
}

pub fn etag(value: &Value) -> String {
    format!(
        "\"session-context-{}\"",
        hex::encode(Sha256::digest(value.to_string().as_bytes()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(id: usize) -> Value {
        json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"9","navigation_id":"0","frame_id":"0","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://user:secret_canary@owned.example/private_secret?token=secret_canary#secret_canary","mime_type":"application/wasm","byte_size":8,"sha256":"a".repeat(64),"sensitive":false,"content_path":format!("blobs/{}.bin", "a".repeat(64))})
    }
    #[test]
    fn wasm_sampling_labels_only_a_live_session_that_records_wasm() {
        use clap::Parser;
        let parse = |arguments: &[&str]| {
            crate::config::Options::try_parse_from(
                ["origin-trace-backend", "--socket", "/tmp/broker.sock"]
                    .iter()
                    .chain(arguments)
                    .copied(),
            )
        };
        let sampling = |arguments: &[&str]| wasm_sampling(&parse(arguments).unwrap());
        assert!(sampling(&[]).is_null());
        assert!(
            wasm_sampling(
                &crate::config::Options::try_parse_from(["origin-trace-backend"]).unwrap()
            )
            .is_null()
        );
        assert_eq!(
            sampling(&["--session-wasm-dispatch"]),
            json!({"version":1,"streams":["br_table"],"window_ms":1000,"every_record":false,
                "records_per_window":1024,"samples_per_function":null,"samples_per_indirect_site":null,
                "function_allow_count":0,"function_deny_count":0,"module_allowlist":false,
                "reset":"unavailable"})
        );
        assert_eq!(
            sampling(&[
                "--session-wasm-dispatch",
                "--session-wasm-call-indirect",
                "--session-wasm-every-record",
                "--session-wasm-function-deny-count",
                "1",
            ]),
            json!({"version":1,"streams":["br_table","call_indirect"],"window_ms":1000,
                "every_record":true,"records_per_window":null,"samples_per_function":null,
                "samples_per_indirect_site":null,"function_allow_count":0,"function_deny_count":1,
                "module_allowlist":false,"reset":"unavailable"})
        );
        assert_eq!(
            sampling(&[
                "--session-wasm-dispatch",
                "--session-wasm-call-indirect",
                "--session-wasm-samples-per-function",
                "1024",
                "--session-wasm-samples-per-indirect-site",
                "2",
                "--session-wasm-function-allow-count",
                "3",
                "--session-wasm-function-deny-count",
                "32",
                "--session-wasm-module-allowlist",
                "--wasm-budget-reset-file",
                "/tmp/reset",
            ]),
            json!({"version":1,"streams":["br_table","call_indirect"],"window_ms":1000,
                "every_record":false,"records_per_window":1024,"samples_per_function":1024,
                "samples_per_indirect_site":2,
                "function_allow_count":3,"function_deny_count":32,"module_allowlist":true,
                "reset":"available"})
        );
        for arguments in [
            &["--session-wasm-samples-per-function", "0"][..],
            &["--session-wasm-samples-per-function", "1025"],
            &["--session-wasm-samples-per-indirect-site", "1025"],
            &["--session-wasm-function-allow-count", "0"],
            &["--session-wasm-function-deny-count", "33"],
            &[
                "--session-wasm-every-record",
                "--session-wasm-samples-per-function",
                "2",
            ],
            &[
                "--session-wasm-every-record",
                "--session-wasm-samples-per-indirect-site",
                "2",
            ],
        ] {
            assert!(parse(arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn filter_lists_are_read_from_the_stored_configuration_and_never_guessed() {
        let folder = tempfile::tempdir().unwrap();
        let store = folder.path().join("events.jsonl");
        let answer = |configuration: Option<Value>| {
            let path = folder.path().join("capture-configuration-v1.json");
            match configuration {
                Some(value) => std::fs::write(path, value.to_string()).unwrap(),
                None => drop(std::fs::remove_file(path)),
            }
            shields_lists(&store)
        };
        let off = json!({"state":"off","default_list_version":null,"default_list_sha256":null,
            "components":0,"custom_filters":0,"subscribed_lists":0});
        let loaded = json!({"state":"loaded","default_list_version":"1.0.24557",
            "default_list_sha256":"a".repeat(64),"components":15,
            "custom_filters":3,"subscribed_lists":1});
        for lists in [&off, &loaded] {
            assert_eq!(&answer(Some(json!({"shields_lists": lists}))), lists);
            // A record from before the profile's own filters were counted.
            let mut earlier = lists.clone();
            for own in ["custom_filters", "subscribed_lists"] {
                earlier.as_object_mut().unwrap().remove(own);
            }
            let mut uncounted = lists.clone();
            uncounted["custom_filters"] = Value::Null;
            uncounted["subscribed_lists"] = Value::Null;
            assert_eq!(answer(Some(json!({"shields_lists": earlier}))), uncounted);
        }
        assert_eq!(answer(None)["state"], "unknown");
        assert_eq!(answer(Some(json!({})))["state"], "unknown");
        for (field, value) in [
            ("state", json!("official")),
            ("default_list_version", json!("/private/path")),
            ("default_list_version", Value::Null),
            ("default_list_sha256", json!("abc")),
            ("components", json!("many")),
        ] {
            let mut changed = loaded.clone();
            changed[field] = value;
            assert_eq!(
                answer(Some(json!({"shields_lists": changed}))),
                json!({"state":"unknown","default_list_version":null,
                    "default_list_sha256":null,"components":0,
                    "custom_filters":null,"subscribed_lists":null}),
                "{field}"
            );
        }
    }

    #[test]
    fn retired_debugger_fields_are_fixed_and_admission_stays_explicit() {
        let summary = retired_debugger("12:34");
        assert_eq!(summary["instance_id"], "12:34");
        assert_eq!(summary["debugger_state"], "unavailable");
        assert!(summary["target"].is_null());
        assert_eq!(summary["wasm_scripts"], json!([]));
        assert!(retired_debugger("instance-1")["instance_id"].is_null());
        assert_eq!(live_admission("live", true), "ready");
        assert_eq!(live_admission("live", false), "native_capture_unavailable");
        assert_eq!(live_admission("idle", true), "idle");
        assert_eq!(live_admission("idle", false), "idle");
        assert_eq!(live_admission("demo", true), "not_live_capture");
        assert!(url_label(&json!("data:text/plain,secret_canary")).is_null());
        assert!(url_label(&json!("wasm://wasm/abcd?token=secret_canary")).is_null());
    }
    #[test]
    fn artifact_inventory_covers_the_whole_manifest_and_never_reads_blobs() {
        let root = tempfile::tempdir().unwrap();
        let rows: String = (0..40).map(|id| format!("{}\n", record(id))).collect();
        std::fs::write(root.path().join("manifest.jsonl"), rows).unwrap();
        let value = artifacts(root.path()).unwrap();
        assert_eq!(value["items"].as_array().unwrap().len(), ITEMS);
        assert_eq!(value["items_omitted"], 24);
        assert_eq!(value["items"][0]["artifact_id"], "39");
        assert_eq!(value["items"][0]["url"], "https://owned.example");
        assert!(value["items"][0]["script_id"].is_null());
        assert!(!value.to_string().contains("secret_canary"));
        assert_eq!(value["window_truncated"], false);
        assert_eq!(value["scope"], "store");
        // A Wasm module ahead of far more than the old 256 KiB tail is listed,
        // and every module behind it counted.
        let mut text = format!("{}\n", record(1));
        let mut id = 1;
        while text.len() < 4 << 20 {
            id += 1;
            let mut script = record(id);
            script["kind"] = json!("javascript");
            script["mime_type"] = json!("text/javascript");
            text.push_str(&format!("{script}\n"));
        }
        std::fs::write(root.path().join("manifest.jsonl"), &text).unwrap();
        let early = artifacts(root.path()).unwrap();
        assert_eq!(early["items"][0]["artifact_id"], "1", "{early}");
        assert_eq!(early["items_omitted"], 0);
        assert_eq!(early["window_truncated"], false);
        assert_eq!(early["store_end"], text.len().to_string());
        // A repeated record and a line that is none hide only themselves; the
        // session summary names their bytes.
        std::fs::write(
            root.path().join("manifest.jsonl"),
            format!(
                "{}\nsecret_canary\n{}\n{}\n",
                record(1),
                record(1),
                record(2)
            ),
        )
        .unwrap();
        let damaged = artifacts(root.path()).unwrap();
        assert_eq!(damaged["items"].as_array().unwrap().len(), 2, "{damaged}");
        assert_eq!(damaged["scope"], "store");
        assert!(!damaged.to_string().contains("secret_canary"));
    }
}
