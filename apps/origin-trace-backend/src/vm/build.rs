//! Builds the analysis documents for one store: reads the manifest and events,
//! analyzes each artifact through the content cache, and assembles the
//! analysis, opcode workspace and host links.
use super::{
    Documents,
    artifact::{Results, cut_short, retain_handlerless_javascript_as_candidate},
    capture_mode,
    contents::Contents,
    current_producer, current_profile, digest, finding, finish_classification,
    identity::id,
    input,
    progress::{Phase, Progress},
    vm_store::Store,
};
use crate::{
    count_text::plural,
    error::Result,
    evidence, js_dispatch_quiet,
    vm_opcode::{self, SnapshotArtifacts},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

/// What one analysis leaves for the next one of the same stores.
#[derive(Default)]
pub(crate) struct Kept {
    store: Option<Store>,
    contents: Contents,
}

#[cfg(test)]
impl Kept {
    /// How many contents were read and analyzed for these stores.
    pub(super) fn contents_read(&self) -> u64 {
        self.contents.read()
    }
}

pub(super) fn build_documents(
    kept: &mut Kept,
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
    let store = Store::read(kept.store.take(), event_store, armed.as_ref(), progress)?;
    let store = &*kept.store.insert(store);
    progress.start(Phase::Artifacts, manifest.analyzed);
    let quiet = armed.map(|armed| {
        let report = js_dispatch_quiet::report(&armed, &store.quiet);
        (armed, report)
    });
    let mut omissions = manifest.omissions.clone();
    omissions.extend(store.omissions.clone());
    let capture_mode = if omissions.is_empty() {
        let modes = store
            .sessions
            .iter()
            .map(|session| capture_provenance.mode(&json!(session)));
        capture_mode::aggregate(manifest.modes.iter().copied().chain(modes))
    } else {
        "unknown"
    };
    let snapshot_artifacts = SnapshotArtifacts::new(manifest.snapshot_artifacts);
    if store.gaps > 0 {
        // This counts markers, not dropped events: queue reports and sequence
        // gaps can overlap and must never be added into a fabricated loss total.
        omissions.add_count("capture-gap", store.gaps, None);
    }
    let omissions = omissions.values();
    // Script text is keyed only when native JavaScript records exist to join.
    let has_native_js = store.facts.has_javascript();
    let mut native_js_sources = BTreeSet::new();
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
    kept.contents.begin();
    let contents = &mut kept.contents;
    store.again(event_store, |again| {
        input::analyzed_artifacts(&manifest_path, manifest.length, |artifact| {
            progress.advance()?;
            if !["javascript", "wasm"].contains(&artifact["kind"].as_str().unwrap_or("")) {
                return Ok(());
            }
            let content = contents.of(root, &artifact, has_native_js);
            let mut result = content.result(&artifact, &store.runtime);
            if let Some((sha256, length)) = content.source {
                // A document's record names its frame, a worker's leaves it empty.
                if let Some(session) = id(&artifact["session_id"]) {
                    for frame in [id(&artifact["frame_id"]), None] {
                        native_js_sources.insert((session, frame, sha256, length));
                    }
                }
            }
            if result["status"] != "failed" {
                // Resolved before normalization so conflicting identities remain
                // tombstones; an ID that also names an invalid record links nothing.
                let id = artifact["artifact_id"].as_str().unwrap();
                result["exact_request_links"] = json!(if manifest.invalid_ids.contains(id) {
                    Vec::new()
                } else {
                    store.links.links(&artifact)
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
            if let Some(detail) = evidence::cut_short(&artifact) {
                cut_short(&mut result, detail);
            }
            let mut keep = artifact["kind"] == "wasm"
                || ["candidate", "likely-vm"].contains(&result["tier"].as_str().unwrap_or(""));
            if let Some(shared) = &content.workspace {
                let mut workspace = shared
                    .recovered
                    .as_ref()
                    .map(|recovered| {
                        let evidence = vm_opcode::Evidence {
                            snapshots: &snapshot_artifacts,
                            facts: &store.facts,
                            again,
                            quiet: quiet.as_ref(),
                            samples_recorded,
                        };
                        vm_opcode::workspace(
                            root,
                            &artifact,
                            &shared.bytes,
                            &result,
                            shared.roles.as_ref(),
                            recovered,
                            evidence,
                        )
                    })
                    .transpose()?;
                if let Some(roles) = &shared.roles {
                    finish_classification(&mut result, workspace.as_mut(), &roles.meter);
                }
                if let Some(mut workspace) = workspace {
                    workspace["capture_mode"] =
                        json!(capture_provenance.mode(&artifact["session_id"]));
                    retain_handlerless_javascript_as_candidate(&mut result, &workspace);
                    if let Some(detail) = evidence::cut_short(&artifact) {
                        cut_short(&mut workspace, detail);
                    }
                    opcode_workspaces.push(workspace);
                    keep = true;
                }
            }
            if keep {
                artifacts.push(artifact);
            }
            results.push(result)
        })
    })?;
    let mut omissions = omissions;
    // An operational worker failure is retryable, never derived evidence.
    // Return before writing any document; App only caches successful calls.
    let worker_failures = &results.worker_failures;
    if !worker_failures.is_empty() {
        // The retry has to analyze those contents again.
        kept.contents = Contents::default();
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
    let unmatched = store.facts.unmatched_javascript(&native_js_sources);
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
    progress.start(Phase::Documents, 3);
    let document = json!({"contract_version":1,"document_kind":"vm-analysis","producer":current_producer(),"profile_digest":digest(&profile)?,"profile":profile,"inputs":{"artifact_manifest_digest":manifest.digest,"event_store_digest":store.digest,"capture_provenance_digest":capture_provenance.digest},"capture_mode":capture_mode,"input_coverage":{"complete":omissions.is_empty(),"omissions":omissions},"summary":{"analyzed_artifacts":results.analyzed,"candidate_count":results.candidates,"likely_vm_count":results.likely_vm,"failed_count":results.failed,"mixed_count":mixed.len()},"mixed_findings":mixed});
    let document = results.spool.finish(document)?;
    progress.advance()?;
    let opcode_workspace = vm_opcode::document(document.head(), opcode_workspaces);
    progress.advance()?;
    let host_links = opcode_workspace
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|workspace| {
            crate::vm_host_links::document(workspace, &artifacts, &store.hosts, &store.runtime)
        });
    progress.advance()?;
    Ok(Documents {
        analysis: document,
        opcode_workspace,
        host_links,
        unwritten: None,
    })
}
