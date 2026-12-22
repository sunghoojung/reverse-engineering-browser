//! One artifact's opcode workspace: handlers recovered from JavaScript source
//! or the Wasm dispatch table, the claims the gate withholds, retained and
//! native samples, observed claims, linked snapshots and capture losses, and
//! the evidence class they support.
use super::{
    evidence_class::{machine_state, workspace_evidence_class},
    facts::{Again, Facts},
    gate::{gate_enabled, gate_handlers},
    native_guest, native_js, native_module, native_wasm, observed,
    snapshots::{SnapshotArtifacts, captured_module_preview, snapshots},
    static_handlers::static_handlers,
    wasm,
};
use crate::{
    error::Result, js_dispatch_quiet, lone_surrogates,
    session_completeness::files::SAMPLES_LEFT_TO_RECORDING, vm,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn count_label(count: u32, singular: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {singular}s")
    }
}

/// What the store and the manifest hold that a workspace joins.
#[derive(Clone, Copy)]
pub(crate) struct Evidence<'a> {
    pub snapshots: &'a SnapshotArtifacts,
    pub facts: &'a Facts,
    pub again: &'a Again<'a>,
    /// The armed dispatch sites and the contexts where they stayed quiet. Not
    /// a loss; the workspace of an armed text names them.
    pub quiet: Option<&'a (js_dispatch_quiet::Armed, js_dispatch_quiet::Report)>,
    /// The session is a complete recording that armed no Wasm sampler.
    pub samples_recorded: bool,
}

/// Whether an analysis result has an opcode workspace. A ranked Wasm table
/// may be worth inspecting without enough independent evidence for
/// likely-vm; keeping its static workspace never raises that tier.
pub(crate) fn has_workspace(runtime: &str, tier: &str, frontend: &Value) -> bool {
    tier == "likely-vm"
        || (runtime == "webassembly"
            && tier == "candidate"
            && frontend["dispatch_inventory"]["selected_byte_offset"].is_u64())
}

/// What an artifact's bytes alone give its workspace. Identical bytes recover
/// identically, so a content is recovered once however many artifacts have it.
pub(crate) struct Recovered {
    handlers: Vec<Value>,
    model: String,
    unknowns: Vec<String>,
    omissions: Vec<Value>,
    /// The Wasm dispatch summary, handler tables and static table layout.
    dispatch: Option<wasm::ModuleDispatch>,
    handler_tables: Vec<Value>,
    layout: Option<vm::wasm_tables::Tables>,
    /// Opcodes recovery found that the opcode-claim gate removed.
    withheld: BTreeSet<u32>,
    /// The owned instruction set a script declares.
    owned: Option<Value>,
}

/// Recovers the handlers of an analyzed artifact, or None when its result has
/// no workspace. `roles` are the dispatch roles the same metered
/// classification computed for it.
pub(crate) fn recover(
    bytes: &[u8],
    result: &Value,
    roles: Option<&vm::dispatch_shape::Roles>,
) -> Option<Recovered> {
    if !has_workspace(
        result["runtime"].as_str().unwrap_or(""),
        result["tier"].as_str().unwrap_or(""),
        &result["frontend"],
    ) {
        return None;
    }
    let runtime = result["runtime"].as_str()?;
    // Roles of every classified site from the same metered classification
    // that produced the analysis: the gate never reads the listed document
    // and never runs a second classification pass.
    let roles = roles.filter(|_| gate_enabled());
    let mut withheld_opcodes = BTreeSet::new();
    let mut layout = None;
    let (mut handlers, model, unknowns, mut omissions, dispatch, handler_tables) = match runtime {
        "javascript" => {
            // U+FFFD for a lone surrogate keeps every byte offset.
            let source = &*lone_surrogates::text(bytes)?.0;
            let region = result["observations"]
                .as_array()?
                .iter()
                .find_map(|observation| {
                    (observation["rule_id"] == "js.dispatch-loop").then_some((
                        observation["function_region"]["byte_offset"].as_u64()? as usize,
                        observation["function_region"]["byte_size"].as_u64()? as usize,
                    ))
                })?;
            let end = region.0.checked_add(region.1)?;
            if end > source.len()
                || !source.is_char_boundary(region.0)
                || !source.is_char_boundary(end)
            {
                return None;
            }
            // Recovery is the unchanged path that also decides the tier.
            // The gate only removes claims from its output afterwards.
            let (handlers, model, mut unknowns) = static_handlers(source, region.0, end);
            let mut omissions = Vec::new();
            let opcodes = |rows: &[Value]| -> BTreeSet<u32> {
                rows.iter()
                    .filter_map(|row| row["opcode"].as_u64().map(|op| op as u32))
                    .collect()
            };
            let recovered = opcodes(&handlers);
            let handlers = match &roles {
                Some(roles) => {
                    let gated = gate_handlers(source, region.0, end, handlers, roles);
                    unknowns.extend(gated.unknowns);
                    if gated.withheld > 0 {
                        omissions.push(json!({"reason":"handler-withheld","detail":format!(
                                "Static recovery found {} that no switch or table tied to a cursor-loop interpreter-candidate site supports, so they are not claimed as guest opcodes. The tier is unchanged.",
                                count_label(gated.withheld as u32, "opcode candidate")
                            )}));
                    }
                    gated.handlers
                }
                None => handlers,
            };
            withheld_opcodes = &recovered - &opcodes(&handlers);
            (handlers, model, unknowns, omissions, None, Vec::new())
        }
        "webassembly" => {
            let fallback = vm::dispatch_shape::Meter::new();
            let meter = roles.map_or(&fallback, |roles| &roles.meter);
            let extracted = wasm::handlers_under(bytes, result, meter)?;
            layout = Some(extracted.tables);
            (
                extracted.handlers,
                "unknown".into(),
                extracted.unknowns,
                extracted.omissions,
                Some(extracted.dispatch),
                extracted.handler_tables,
            )
        }
        _ => return None,
    };
    // Withheld handlers are named separately: recovery did find them.
    if handlers.is_empty()
        && !omissions
            .iter()
            .any(|omission| omission["reason"] == "handler-withheld")
    {
        omissions.push(json!({"reason":"handler-unavailable","detail":"No static integer handler candidate was visible in the dispatch region."}));
    }
    let owned = if runtime == "javascript" {
        lone_surrogates::text(bytes)
            .and_then(|(source, _)| crate::vm_effects::attach_owned(&source, &mut handlers))
    } else {
        None
    };
    Some(Recovered {
        handlers,
        model,
        unknowns,
        omissions,
        dispatch,
        handler_tables,
        layout,
        withheld: withheld_opcodes,
        owned,
    })
}

/// The workspace of one artifact: its recovered handlers joined with the
/// runtime evidence that names it.
pub(crate) fn workspace(
    root: &Path,
    artifact: &Value,
    bytes: &[u8],
    result: &Value,
    roles: Option<&vm::dispatch_shape::Roles>,
    recovered: &Recovered,
    evidence: Evidence<'_>,
) -> Result<Value> {
    let Evidence {
        snapshots: snapshot_artifacts,
        facts,
        again,
        quiet,
        samples_recorded,
    } = evidence;
    let runtime = result["runtime"].as_str().unwrap_or("");
    let roles = roles.filter(|_| gate_enabled());
    let mut handlers = recovered.handlers.clone();
    let mut unknowns = recovered.unknowns.clone();
    let mut omissions = recovered.omissions.clone();
    let owned = recovered.owned.as_ref();
    let samples = facts.samples.accepted(artifact);
    // One lazily decoded index serves both native streams for this artifact.
    let mut module = (artifact["kind"] == "wasm")
        .then(|| native_module::Module::parse(bytes))
        .flatten();
    let observations = native_wasm::collect(artifact, module.as_mut(), &facts.dispatch, again)?;
    let javascript_rows = native_js::collect(artifact, bytes, &facts.javascript, again)?;
    let indirect =
        native_wasm::collect_indirect(artifact, module.as_mut(), &facts.indirect, again)?;
    let guest_samples = native_guest::collect(
        root,
        artifact,
        bytes,
        module.as_mut(),
        snapshot_artifacts,
        &facts.guest,
    );
    let budget_dropped = facts.budget_losses.of(artifact);
    if samples.reported > 0 {
        omissions.push(json!({"reason":"caller-samples-unverified", "detail":
            "Caller-supplied dispatch reports were retained, not independently observed by a native sampler. They cannot confirm handlers, PC units, invocation identity or host-call causality."}));
    }
    let physical_undecodable = observations.undecodable + indirect.undecodable;
    let undecodable = physical_undecodable + guest_samples.undecodable;
    if undecodable > 0 {
        omissions.push(json!({"reason":"native-wasm-module-undecodable","detail":format!(
            "The captured module's sections did not decode, so {} native Wasm observations and {} native guest samples could not be checked against an exact site.",
            physical_undecodable, guest_samples.undecodable
        )}));
    }
    if javascript_rows.invalid > 0 {
        omissions.push(json!({"reason":"native-js-observation-invalid","detail":format!(
            "Rejected {} malformed native JavaScript dispatch records of this script text, or records whose positions are not UTF-16 boundaries of it.",
            javascript_rows.invalid
        )}));
    }
    omissions.extend(javascript_rows.limit_omission());
    if runtime == "javascript"
        && let Some(omission) = facts.javascript_gaps.omission(artifact)
    {
        omissions.push(omission);
    }
    if runtime == "javascript"
        && let Some((armed, report)) = quiet
        && let Some(omission) = js_dispatch_quiet::omission(armed, report, artifact, bytes)
    {
        omissions.push(omission);
    }
    if samples.native.is_empty()
        && observations.count == 0
        && indirect.count == 0
        && guest_samples.count == 0
        && javascript_rows.count == 0
        && budget_dropped == 0
        && undecodable == 0
    {
        omissions.push(json!({"reason":"sampler-unavailable", "detail":
            "No native dispatch samples were retained. Rebuild with native guest capture, enable an exact matching adapter, and inspect capture omissions. Static dispatch, Canvas calls and snapshots alone do not prove a guest PC."}));
        if samples_recorded && artifact["kind"] == "wasm" {
            omissions.last_mut().expect("just pushed")["detail"] = json!(SAMPLES_LEFT_TO_RECORDING);
        }
    }
    if samples.count > samples.rows.len() as u64 {
        omissions.push(json!({"reason":"sample-limit", "detail":"Only the first 4096 accepted sample records are retained; counts include all accepted samples."}));
    }
    if budget_dropped > 0 {
        omissions.push(json!({"reason":"dispatch-sample-budget", "detail": format!(
            "The 16-sample dispatch budget omitted {budget_dropped} observations for this interpreter. Retained samples are a capped trace, not a complete guest dispatch."
        )}));
    }
    let mut opcode_sites = BTreeMap::<u32, usize>::new();
    for handler in &handlers {
        if let Some(opcode) = handler["opcode"].as_u64() {
            *opcode_sites.entry(opcode as u32).or_default() += 1;
        }
    }
    for handler in &mut handlers {
        let Some(opcode) = handler["opcode"].as_u64().map(|value| value as u32) else {
            continue;
        };
        // A repeated selector is local to its br_table. One sample must not
        // mark every site observed or the handler counts exceed the samples.
        if opcode_sites.get(&opcode).copied().unwrap_or(0) > 1 {
            continue;
        }
        if let Some(count) = samples.opcodes.get(&opcode) {
            handler["sample_count"] = json!(count);
            if samples.native.contains(&opcode) {
                handler["state"] = json!("observed");
            }
        }
    }
    observations.attach(&mut handlers);
    guest_samples.attach(&mut handlers);
    if guest_samples.invalid > 0 {
        omissions.push(json!({"reason":"native-guest-sample-invalid","detail":format!("Rejected {} malformed or mismatched native guest samples.",guest_samples.invalid)}));
    }
    if guest_samples.count > guest_samples.rows.len() as u64 {
        omissions.push(json!({"reason":"native-guest-sample-limit","detail":"Only the first 4096 native guest samples are retained."}));
    }
    if observations.invalid > 0 {
        omissions.push(json!({"reason":"native-wasm-observation-invalid","detail":format!("Rejected {} malformed, mismatched or out-of-scope native Wasm observations.", observations.invalid)}));
    }
    if observations.count > observations.rows.len() as u64 {
        omissions.push(json!({"reason":"native-wasm-observation-limit","detail":"Only the first 4096 native Wasm observations are retained; counts include all accepted observations."}));
    }
    if observations.count > 0 {
        unknowns.push("Native br_table observations prove physical Wasm site and selector execution, not a guest PC, guest opcode ISA, invocation or host-call causality.".into());
    }
    if indirect.invalid > 0 {
        omissions.push(json!({"reason":"native-wasm-indirect-observation-invalid","detail":format!("Rejected {} malformed, mismatched or out-of-scope native call_indirect observations.", indirect.invalid)}));
    }
    if indirect.count > indirect.rows.len() as u64 {
        omissions.push(json!({"reason":"native-wasm-indirect-observation-limit","detail":"Only the first 4096 native call_indirect observations are retained; counts include all accepted observations."}));
    }
    if indirect.count > 0 {
        unknowns.push("Native call_indirect observations prove the physical site, table slot and resolved callee of one call, not a guest PC, guest opcode ISA, invocation or host-call causality.".into());
    }
    if opcode_sites
        .iter()
        .any(|(opcode, count)| *count > 1 && samples.opcodes.contains_key(opcode))
    {
        unknowns.push(
            "A reported opcode matches more than one static dispatch site, so it stays unbound."
                .into(),
        );
    }
    for opcode in samples.opcodes.keys() {
        if !handlers
            .iter()
            .any(|handler| handler["opcode"].as_u64() == Some(u64::from(*opcode)))
        {
            unknowns.push(format!(
                "Reported opcode {opcode} has no static handler candidate in the dispatch region."
            ));
        }
    }
    // Counted before coverage, which is complete only without unknowns.
    if runtime == "webassembly"
        && let Some(roles) = &roles
    {
        let routed = handlers
            .iter()
            .filter_map(|handler| handler["source"]["byte_offset"].as_u64())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|offset| {
                roles
                    .get(*offset as usize)
                    .is_some_and(|role| role != vm::dispatch_shape::Role::InterpreterCandidate)
            })
            .count();
        if routed > 0 {
            unknowns.push(format!(
                "{} {} not a cursor-loop interpreter. Those arms are Wasm branch selectors, not guest opcodes.",
                count_label(routed as u32, "retained dispatch site"),
                if routed == 1 { "is" } else { "are" }
            ));
        }
    }
    // Runtime rows supply observed claims beside, never inside, the handlers.
    let observed = observed::derive(observed::Inputs {
        runtime,
        roles,
        classification: result["frontend"].get("dispatch_classification"),
        handlers: &handlers,
        withheld: &recovered.withheld,
        samples: &samples.rows,
        physical: &observations.rows,
        guest: &guest_samples.rows,
        javascript: &javascript_rows.rows,
        indirect: &indirect.rows,
        // Slot claims read the same layout the element handler tables list.
        tables: recovered.layout.as_ref(),
        facts,
    });
    unknowns.extend(observed.unknowns);
    omissions.extend(observed.omissions);
    let (snapshots, snapshot_omissions) = snapshots(root, artifact, snapshot_artifacts);
    omissions.extend(snapshot_omissions);
    // Source instruction bytes are display evidence, not a zero-based guest image.
    // They must never supply snapshot identity, traversal, or coverage bytes.
    let module_preview = (runtime == "webassembly")
        .then(|| captured_module_preview(artifact, bytes, &handlers))
        .flatten();
    if snapshots.is_empty() {
        let module = runtime == "webassembly";
        if let Some(snapshot) = result.get("bytecode_snapshot")
            && snapshot["snapshot_hex"].is_string()
        {
            omissions.push(json!({
                "reason": "static-initializer-only",
                "detail": if module {
                    "A bounded static initializer exists in vm-analysis-v1, but no runtime snapshot was retained for this captured module. The handler list comes from the module bytes."
                } else {
                    "A bounded static initializer exists in vm-analysis-v1, but no runtime snapshot names this allocating script in the same session, navigation, and frame."
                }
            }));
        } else if module {
            omissions.push(json!({"reason":"runtime-snapshot-unavailable", "detail":
                "No runtime snapshot was retained for this captured module. The handler list comes from the module bytes, not an allocating script."}));
        } else {
            omissions.push(json!({"reason":"runtime-snapshot-unavailable", "detail":
                "No runtime snapshot names this captured allocating script in the same session, navigation, and frame. The allocating script may not have been captured."}));
        }
    }
    // Every distinct unknown is kept; producers before 2.21.0 kept 256.
    unknowns.sort();
    unknowns.dedup();
    let entry = owned
        .and_then(|declaration| declaration["entry_offset"].as_u64())
        .and_then(|offset| u32::try_from(offset).ok());
    let mut traversal = crate::vm_reachability::walk(&snapshots, &handlers, entry);
    // Module bytes are not a guest snapshot. Name that static-only stop
    // instead of an empty snapshot frontier when the dispatch sites exist.
    let static_module = runtime == "webassembly" && snapshots.is_empty() && !handlers.is_empty();
    if static_module {
        traversal["entry_offsets"] = json!([]);
        traversal["instructions"] = json!([]);
        traversal["edges"] = json!([]);
        traversal["frontier"] = json!([{
            "artifact_id": null,
            "byte_offset": null,
            "reason": "static-module-only"
        }]);
        traversal["complete"] = json!(false);
    }
    if traversal["complete"] != true {
        if static_module {
            let dispatch = recovered.dispatch.as_ref().expect("wasm dispatch summary");
            omissions.push(json!({
                "reason": "static-module-dispatch",
                "detail": format!(
                    "Static module walk kept {} across {}. Guest-byte traversal has no runtime snapshot and does not infer a guest PC.",
                    count_label(dispatch.sites, "dispatch site"),
                    count_label(dispatch.functions, "function")
                ),
            }));
        } else {
            omissions.push(json!({"reason":"reachable-frontier","detail":"The bounded instruction walk has unresolved entries or edges."}));
        }
    }
    let evidence_class = workspace_evidence_class(
        &samples.rows,
        &handlers,
        owned,
        result
            .get("frontend")
            .and_then(|frontend| frontend.get("dispatch_inventory")),
        roles.filter(|_| runtime == "webassembly"),
    );
    let machine = machine_state(&handlers);
    let attributions = crate::vm_reachability::attributions(&traversal, &handlers);
    let coverage = crate::vm_byte_coverage::coverage(
        &snapshots,
        handlers.len(),
        &attributions,
        &unknowns,
        omissions,
    );
    let mut workspace = json!({
        "interpreter_artifact_id": artifact["artifact_id"],
        "source_artifact_sha256": artifact["sha256"],
        "runtime": result["runtime"],
        "capture_mode": "unknown",
        // Physical and guest callbacks fire for the same br_table execution at
        // an adapter site, so each native stream keeps its own count below.
        "sample_count": samples.count,
        "finding_id": result["finding_id"],
        "model": recovered.model,
        "coverage": coverage,
        "unknowns": unknowns,
        "traversal": traversal,
    });
    // The long lists are moved into the document: a copy of thousands of rows
    // would double what the workspace takes.
    workspace["samples"] = Value::Array(samples.rows);
    workspace["handlers"] = Value::Array(handlers);
    workspace["snapshots"] = Value::Array(snapshots);
    if runtime == "webassembly" {
        workspace["native_guest_samples"] = Value::Array(guest_samples.rows);
        workspace["native_guest_sample_count"] = json!(guest_samples.count);
        workspace["native_wasm_observations"] = Value::Array(observations.rows);
        workspace["native_wasm_observation_count"] = json!(observations.count);
        workspace["native_wasm_indirect_observations"] = Value::Array(indirect.rows);
        workspace["native_wasm_indirect_observation_count"] = json!(indirect.count);
    }
    if runtime == "javascript" {
        workspace["native_js_observation_count"] = json!(javascript_rows.count);
        workspace["native_js_contexts"] = javascript_rows.contexts_json();
        workspace["native_js_observations"] = Value::Array(javascript_rows.rows);
        if let Some(arming) = roles.and_then(|roles| native_js::arming(artifact, bytes, roles)) {
            workspace["js_dispatch_arming"] = arming;
        }
    }
    if runtime == "webassembly"
        && let Some(inventory) = result["frontend"].get("dispatch_inventory")
    {
        workspace["dispatch_inventory"] = inventory.clone();
    }
    if let Some(classification) = result["frontend"].get("dispatch_classification") {
        workspace["dispatch_classification"] = classification.clone();
    }
    if let Some(class) = evidence_class {
        workspace["evidence_class"] = json!(class);
    }
    if !observed.claims.is_empty() {
        workspace["observed_claims"] = Value::Array(observed.claims);
    }
    if !observed.nested.is_empty() {
        workspace["nested_guests"] = Value::Array(observed.nested);
    }
    if let Some(state) = machine {
        workspace["machine_state"] = state;
    }
    if !recovered.handler_tables.is_empty() {
        workspace["handler_tables"] = json!(recovered.handler_tables);
    }
    if let Some(preview) = module_preview {
        workspace["captured_module_preview"] = preview;
    }
    if let Some(snapshot) = workspace["snapshots"]
        .as_array()
        .and_then(|items| items.first())
    {
        workspace["bytecode_artifact_id"] = snapshot["artifact_id"].clone();
    }
    Ok(workspace)
}
