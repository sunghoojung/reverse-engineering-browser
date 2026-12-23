//! Builds the analysis documents for one store: reads the manifest and events,
//! analyzes each artifact through the content cache, and assembles the
//! analysis, opcode workspace and host links.
use super::{
    Documents, Phase, Progress,
    artifact::{
        Analyzed, CONTENT_CACHE, Results, analyze_content, artifact_result,
        retain_handlerless_javascript_as_candidate, work_limited,
    },
    capture_mode, current_producer, current_profile, digest, dispatch_shape, finding,
    finish_classification, input,
};
use crate::{count_text::plural, error::Result, evidence, js_dispatch_quiet};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

pub(super) fn build_documents(
    root: &Path,
    event_store: &Path,
    progress: &Progress,
) -> Result<Documents> {
    let capture_provenance = capture_mode::Provenance::read(root)?;
    let manifest_path = root.join("manifest.jsonl");
    let manifest = input::manifest(&manifest_path, &capture_provenance, progress)?;
    // An unreadable site file is the session summary's to report.
    let armed = js_dispatch_quiet::Armed::load(event_store, root)
        .ok()
        .flatten();
    let event_input = input::events(
        event_store,
        &capture_provenance,
        &manifest.creators,
        progress,
        armed.as_ref(),
    )?;
    let quiet = armed.map(|armed| {
        let report = js_dispatch_quiet::report(&armed, &event_input.quiet);
        (armed, report)
    });
    let mut omissions = manifest.omissions.clone();
    omissions.extend(event_input.omissions);
    let capture_mode = if omissions.is_empty() {
        capture_mode::aggregate(manifest.modes.iter().chain(&event_input.modes).copied())
    } else {
        "unknown"
    };
    let snapshot_artifacts = manifest.snapshot_artifacts;
    let link_index = crate::vm_request_links::Index::new(event_input.links.iter());
    let mut dispatch_budget_losses = Vec::new();
    let mut native_js_gaps = Vec::new();
    for gap in &event_input.gaps {
        // A vm gap that names an interpreter artifact is also a dispatch-budget
        // loss. The opcode workspace sums that weight so a capped trace stays
        // incomplete. Other gaps stay capture-gap markers only.
        if let Some(loss) = crate::vm_opcode::dispatch_budget_loss(gap) {
            dispatch_budget_losses.push(loss);
        }
        if let Some(gap) = crate::vm_opcode::native_js::gap(gap) {
            native_js_gaps.push(gap);
        }
    }
    if !event_input.gaps.is_empty() {
        // This counts markers, not dropped events: queue reports and sequence
        // gaps can overlap and must never be added into a fabricated loss total.
        omissions.add_count("capture-gap", event_input.gaps.len() as u64, None);
    }
    let omissions = omissions.values();
    let events = event_input
        .records
        .into_iter()
        .map(|(_, event)| event)
        .collect::<Vec<_>>();
    let runtime_context = event_input.runtime;
    // Script text is keyed only when native JavaScript records exist to join.
    let has_native_js = events
        .iter()
        .any(|event| event["type"] == "js_dispatch_observation");
    let native_js_sources = std::cell::RefCell::new(BTreeSet::new());
    let profile = current_profile();
    let mut results = Results::new(root)?;
    let samples_recorded =
        crate::session_completeness::files::samples_left_to_recording(event_store);
    for failure in manifest.failures {
        results.push(failure)?;
    }
    let mut opcode_workspaces = Vec::new();
    // Kept past the pass: the artifacts a workspace or a mixed finding names.
    let mut artifacts = Vec::new();
    // A session loads the same scripts in navigation after navigation, so
    // its artifacts share far fewer contents than they have records. The
    // oldest content leaves first, so memory stays bounded when they do not.
    let mut contents = HashMap::<[String; 4], Analyzed>::new();
    let mut content_order = std::collections::VecDeque::new();
    progress.start(Phase::Artifacts, manifest.analyzed);
    input::analyzed_artifacts(&manifest_path, manifest.length, |artifact| {
        progress.advance(1);
        if !["javascript", "wasm"].contains(&artifact["kind"].as_str().unwrap_or("")) {
            return Ok(());
        }
        // Bytes are read, verified and analyzed once per content. A content
        // with an opcode workspace is analyzed for each artifact, as the
        // workspace joins that artifact's own samples under its own meter.
        let key = [
            &artifact["kind"],
            &artifact["sha256"],
            &artifact["content_path"],
            &artifact["byte_size"],
        ]
        .map(Value::to_string);
        let mut fresh = None;
        if !contents.contains_key(&key) {
            let analyzed = match evidence::content(root, &artifact, usize::MAX) {
                Err(e) => Some(Analyzed {
                    source: None,
                    outcome: Err((
                        if e.status == 400 {
                            "artifact-byte-limit"
                        } else {
                            "artifact-integrity"
                        },
                        e.message,
                    )),
                }),
                Ok(bytes) => {
                    let source = (has_native_js && artifact["kind"] == "javascript")
                        .then(|| crate::vm_opcode::native_js::source_key(&bytes))
                        .flatten()
                        .map(|key| (key.sha256, key.length));
                    let meter = dispatch_shape::Meter::new();
                    match analyze_content(&artifact, &bytes, &meter) {
                        Err(message) => Some(Analyzed {
                            source,
                            outcome: Err(("malformed-artifact", message)),
                        }),
                        Ok((content, roles)) if content.has_workspace() => {
                            fresh = Some((bytes, content, roles, source));
                            None
                        }
                        Ok((mut content, roles)) => {
                            // Without a workspace the classification work is
                            // all done, so its meter is the content's alone.
                            if roles.is_some_and(|roles| roles.meter.exhausted()) {
                                work_limited(&mut content.frontend["dispatch_classification"]);
                            }
                            Some(Analyzed {
                                source,
                                outcome: Ok(content),
                            })
                        }
                    }
                }
            };
            if let Some(analyzed) = analyzed {
                if contents.len() == CONTENT_CACHE
                    && let Some(oldest) = content_order.pop_front()
                {
                    contents.remove(&oldest);
                }
                content_order.push_back(key.clone());
                contents.insert(key.clone(), analyzed);
            }
        }
        let (mut result, source, workspace_input) = match fresh {
            Some((bytes, content, roles, source)) => (
                artifact_result(&artifact, &content, &runtime_context),
                source,
                Some((bytes, roles)),
            ),
            None => {
                let analyzed = &contents[&key];
                (
                    analyzed.result(&artifact, &runtime_context),
                    analyzed.source,
                    None,
                )
            }
        };
        if let Some((sha256, length)) = source {
            // A document's record names its frame, a worker's leaves it empty.
            for frame in [artifact["frame_id"].as_str().unwrap_or(""), ""] {
                native_js_sources.borrow_mut().insert((
                    artifact["session_id"].as_str().unwrap_or("").to_owned(),
                    frame.to_owned(),
                    sha256,
                    length,
                ));
            }
        }
        if result["status"] != "failed" {
            // Resolved before normalization so conflicting identities remain
            // tombstones; an ID that also names an invalid record links nothing.
            let id = artifact["artifact_id"].as_str().unwrap();
            result["exact_request_links"] = json!(if manifest.invalid_ids.contains(id) {
                Vec::new()
            } else {
                link_index.links(&artifact)
            });
        }
        if result["status"] != "failed" && !omissions.is_empty() {
            result["status"] = json!("partial");
            result["coverage"]["complete"] = json!(false);
            result["coverage"]["omissions"]
                .as_array_mut()
                .unwrap()
                .extend(omissions.iter().cloned());
        }
        let mut keep = artifact["kind"] == "wasm"
            || ["candidate", "likely-vm"].contains(&result["tier"].as_str().unwrap_or(""));
        if let Some((bytes, roles)) = workspace_input {
            let mut workspace = crate::vm_opcode::workspace(
                root,
                &artifact,
                &bytes,
                crate::vm_opcode::Analysis {
                    result: &result,
                    roles: roles.as_ref(),
                },
                &snapshot_artifacts,
                &events,
                crate::vm_opcode::Losses {
                    budget: &dispatch_budget_losses,
                    native_js: &native_js_gaps,
                    quiet: quiet.as_ref(),
                    samples_recorded,
                },
            );
            if let Some(roles) = &roles {
                finish_classification(&mut result, workspace.as_mut(), &roles.meter);
            }
            if let Some(mut workspace) = workspace {
                workspace["capture_mode"] = json!(capture_provenance.mode(&artifact["session_id"]));
                retain_handlerless_javascript_as_candidate(&mut result, &workspace);
                opcode_workspaces.push(workspace);
                keep = true;
            }
        }
        if keep {
            artifacts.push(artifact);
        }
        results.push(result)
    })?;
    progress.start(Phase::Documents, 3);
    let native_js_sources = native_js_sources.into_inner();
    let mut omissions = omissions;
    // An operational worker failure is retryable, never derived evidence.
    // Return before writing any document; App only caches successful calls.
    let worker_failures = &results.worker_failures;
    if !worker_failures.is_empty() {
        return Err(crate::error::Error::new(
            503,
            format!(
                "analysis-worker-failed: {}. Analysis was not saved; retry the request.",
                worker_failures
                    .iter()
                    .map(|(detail, count)| format!(
                        "{detail} ({})",
                        plural(*count, "omitted artifact", "omitted artifacts")
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
        .with_reason(crate::error::Reason::at(
            crate::error::Code::DependencyUnavailable,
            crate::error::Phase::Worker,
        )));
    }
    // A native JavaScript record names its script by text. One no analyzed
    // artifact of its session and frame has supplies no claim anywhere.
    let unmatched = events
        .iter()
        .filter(|event| event["type"] == "js_dispatch_observation")
        .filter_map(crate::vm_opcode::native_js::event_key)
        .filter(|key| !native_js_sources.contains(key))
        .count();
    if unmatched > 0 {
        omissions.push(json!({"reason":"native-js-observation-unmatched","observed_records":unmatched,
            "detail":"Native JavaScript dispatch records name script text that no analyzed JavaScript artifact of the same session, and for a document the same frame, has. They supply no observed claim."}));
    }
    let mut mixed = Vec::new();
    for wasm in results.findings.iter().filter(|r| {
        r["runtime"] == "webassembly"
            && ["candidate", "likely-vm"].contains(&r["tier"].as_str().unwrap_or(""))
    }) {
        let parent = artifacts
            .iter()
            .find(|a| a["artifact_id"] == wasm["artifact_id"])
            .map(|a| a["parent_artifact_id"].clone())
            .unwrap_or(Value::Null);
        if let Some(js) = results.findings.iter().find(|r| {
            r["artifact_id"] == parent
                && r["runtime"] == "javascript"
                && ["candidate", "likely-vm"].contains(&r["tier"].as_str().unwrap_or(""))
        }) {
            let rules = js["observations"]
                .as_array()
                .unwrap()
                .iter()
                .chain(wasm["observations"].as_array().unwrap())
                .map(|o| o["rule_id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            mixed.push(json!({"finding_id":finding(&format!("{}:{}",js["artifact_sha256"].as_str().unwrap(),wasm["artifact_sha256"].as_str().unwrap()),&rules),"runtime":"mixed","tier":if js["tier"]=="likely-vm" || wasm["tier"]=="likely-vm" {"likely-vm"} else {"candidate"},"artifact_ids":[parent,wasm["artifact_id"]],"vm_score":js["vm_score"].as_u64().unwrap()+wasm["vm_score"].as_u64().unwrap(),"anti_bot_score":js["anti_bot_score"],"evidence_families":js["evidence_families"].as_array().unwrap().iter().chain(wasm["evidence_families"].as_array().unwrap()).map(|v|v.as_str().unwrap()).collect::<BTreeSet<_>>(),"boundary":{"state":"observed","reason":"The WASM artifact manifest names the JavaScript artifact as its creator."}}));
        }
    }
    let document = json!({"contract_version":1,"document_kind":"vm-analysis","producer":current_producer(),"profile_digest":digest(&profile)?,"profile":profile,"inputs":{"artifact_manifest_digest":manifest.digest,"event_store_digest":event_input.digest,"capture_provenance_digest":capture_provenance.digest},"capture_mode":capture_mode,"input_coverage":{"complete":omissions.is_empty(),"omissions":omissions},"summary":{"analyzed_artifacts":results.analyzed,"candidate_count":results.candidates,"likely_vm_count":results.likely_vm,"failed_count":results.failed,"mixed_count":mixed.len()},"mixed_findings":mixed});
    let document = results.spool.finish(document)?;
    progress.advance(1);
    let opcode_workspace = crate::vm_opcode::document(document.head(), opcode_workspaces);
    progress.advance(1);
    let host_links = opcode_workspace
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|workspace| {
            crate::vm_host_links::document(workspace, &artifacts, &events, &runtime_context)
        });
    progress.advance(1);
    Ok(Documents {
        analysis: document,
        opcode_workspace,
        host_links,
    })
}
