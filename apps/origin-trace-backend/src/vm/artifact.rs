//! Analysis of one artifact: dispatch classification under a meter, rule
//! ranking, handler recovery and the content cache shared by identical bytes.
use super::{
    ANTI, Runtime, dispatch_shape, document, event_node, event_value, failure, finding, input,
    js_rules::js, rank, runtime_weights, wasm_rules::wasm,
};
use crate::{error::Result, lone_surrogates};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Classify an artifact's dispatch sites under one fresh meter.
fn classify_artifact(
    runtime: &str,
    bytes: &[u8],
    meter: &dispatch_shape::Meter,
) -> Option<dispatch_shape::Classified> {
    match runtime {
        "javascript" => Some(dispatch_shape::javascript::classify(&lone_surrogates::text(bytes)?.0, meter)),
        "webassembly" => Some(dispatch_shape::wasm(bytes, meter).unwrap_or(
            dispatch_shape::Classified {
                javascript: None,
                sites: Vec::new(),
                omissions: vec![json!({"reason":"classification-unavailable","detail":"The module sections did not decode for dispatch classification."})],
            },
        )),
        _ => None,
    }
}

/// The classification document of one artifact under a given meter.
#[cfg(test)]
pub(crate) fn classification_under(
    runtime: &str,
    bytes: &[u8],
    meter: &dispatch_shape::Meter,
) -> Value {
    let classified = classify_artifact(runtime, bytes, meter).expect("classifiable artifact");
    dispatch_shape::document(&json!("1"), classified.sites, classified.omissions)
}

/// Classification of one JavaScript source and the meter that bounded it.
#[cfg(test)]
pub(crate) fn javascript_classification_work(source: &str) -> (Value, dispatch_shape::Meter) {
    let meter = dispatch_shape::Meter::new();
    let document = classification_under("javascript", source.as_bytes(), &meter);
    (document, meter)
}

/// Roles of every classified dispatch site of an artifact, recomputed under
/// a fresh meter. Production passes the roles the analysis computed instead.
#[cfg(test)]
pub(crate) fn dispatch_roles(runtime: &str, bytes: &[u8]) -> Option<dispatch_shape::Roles> {
    let meter = dispatch_shape::Meter::new();
    Some(dispatch_shape::Roles::new(
        &classify_artifact(runtime, bytes, &meter)?,
        &meter,
    ))
}

/// The structural dispatch classification of one JavaScript source, as
/// `analyze` records it.
#[cfg(test)]
pub(crate) fn javascript_classification(source: &str) -> Value {
    javascript_classification_work(source).0
}

// Pattern rank can mark JavaScript likely-vm before static handler recovery.
// Keep the workspace, but do not leave an empty handler table at that tier.
// Structural dispatch classification never changes a tier: handlers the
// classification withheld still count as recovered here.
pub(super) fn retain_handlerless_javascript_as_candidate(result: &mut Value, workspace: &Value) {
    let empty_handlers = workspace["handlers"]
        .as_array()
        .is_some_and(|handlers| handlers.is_empty());
    let withheld = workspace["coverage"]["omissions"]
        .as_array()
        .is_some_and(|omissions| {
            omissions
                .iter()
                .any(|omission| omission["reason"] == "handler-withheld")
        });
    if result["runtime"] != "javascript"
        || result["tier"] != "likely-vm"
        || !empty_handlers
        || withheld
    {
        return;
    }
    result["tier"] = json!("candidate");
    let already_recorded = result["coverage"]["omissions"]
        .as_array()
        .is_some_and(|omissions| {
            omissions
                .iter()
                .any(|omission| omission["reason"] == "handler-unavailable")
        });
    if already_recorded {
        return;
    }
    result["coverage"]["omissions"]
        .as_array_mut()
        .expect("analysis coverage omissions")
        .push(json!({
            "reason": "handler-unavailable",
            "detail": "The dispatch pattern did not yield a static handler table, so this artifact stays a candidate."
        }));
    result["status"] = json!("partial");
    result["coverage"]["complete"] = json!(false);
}
#[cfg(test)]
pub(super) fn analyze(artifact: &Value, bytes: &[u8], events: &[Value]) -> Value {
    analyze_with_roles(artifact, bytes, events).0
}

/// Workspace extraction spends the same artifact budget. Its exhaustion
/// must remain visible even when extraction cannot return a workspace.
/// Names on a classification document that the artifact's work budget ran
/// out after it was listed.
pub(super) fn work_limited(classification: &mut Value) {
    if let Some(omissions) = classification["omissions"].as_array_mut()
        && !omissions
            .iter()
            .any(|o| o["reason"] == "classification-work-limit")
    {
        omissions.push(json!({"reason":"classification-work-limit","detail":"The shared artifact work or memory budget prevented completion of 1 downstream claim-gate or table-layout pass. Unsupported claims were withheld."}));
    }
}

pub(crate) fn finish_classification(
    result: &mut Value,
    workspace: Option<&mut Value>,
    meter: &dispatch_shape::Meter,
) {
    if !meter.exhausted() {
        return;
    }
    work_limited(&mut result["frontend"]["dispatch_classification"]);
    if let Some(workspace) = workspace {
        workspace["dispatch_classification"] =
            result["frontend"]["dispatch_classification"].clone();
        workspace["coverage"]["omissions"].as_array_mut().expect("workspace omissions").push(json!({"reason":"classification-work-limit","detail":"The shared artifact work or memory budget prevented completion of the claim gate or table layout."}));
        workspace["coverage"]["complete"] = json!(false);
    }
}

/// The analysis result and the roles of every classified dispatch site, which
/// the opcode-claim gate reads without classifying the artifact again.
#[cfg(test)]
pub(crate) fn analyze_with_roles(
    artifact: &Value,
    bytes: &[u8],
    events: &[Value],
) -> (Value, Option<dispatch_shape::Roles>) {
    analyze_with_meter(artifact, bytes, events, &dispatch_shape::Meter::new())
}

#[cfg(test)]
pub(crate) fn analyze_with_meter(
    artifact: &Value,
    bytes: &[u8],
    events: &[Value],
    meter: &dispatch_shape::Meter,
) -> (Value, Option<dispatch_shape::Roles>) {
    analyze_in(artifact, bytes, &Runtime::of(events), meter)
}

/// One artifact's analysis, correlated with the records of its frame.
#[cfg(test)]
fn analyze_in(
    artifact: &Value,
    bytes: &[u8],
    context: &Runtime,
    meter: &dispatch_shape::Meter,
) -> (Value, Option<dispatch_shape::Roles>) {
    match analyze_content(artifact, bytes, meter) {
        Ok((content, roles)) => (artifact_result(artifact, &content, context), roles),
        Err(message) => (failure(artifact, "malformed-artifact", &message), None),
    }
}

/// What an artifact's bytes alone decide: structure, score, tier, static
/// relevance, classification and bytecode snapshot. Identical bytes decide
/// identically, so a session pass analyzes each content once and
/// `artifact_result` adds what names the artifact and correlates its frame.
#[derive(Clone)]
pub(super) struct Content {
    runtime: &'static str,
    tier: &'static str,
    score: u64,
    finding_id: String,
    observations: Vec<Value>,
    anti: Vec<Value>,
    pub(super) frontend: Value,
    omissions: Vec<Value>,
    bytecode_snapshot: Option<Value>,
    byte_count: usize,
}
impl Content {
    pub(super) fn has_workspace(&self) -> bool {
        crate::vm_opcode::has_workspace(self.runtime, self.tier, &self.frontend)
    }
}

/// Distinct contents whose analysis the session pass keeps for reuse. A
/// session loads far fewer contents than artifacts; past this many, the
/// oldest is analyzed again if it reappears.
pub(super) const CONTENT_CACHE: usize = 1024;

/// Results as they are produced: spooled whole, with the counts the summary
/// reports and the findings a mixed finding joins.
pub(super) struct Results {
    pub(super) spool: document::Spool,
    pub(super) analyzed: u64,
    pub(super) candidates: u64,
    pub(super) likely_vm: u64,
    pub(super) failed: u64,
    pub(super) worker_failures: BTreeMap<String, u64>,
    pub(super) findings: Vec<Value>,
}

impl Results {
    pub(super) fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            spool: document::Spool::new(root)?,
            analyzed: 0,
            candidates: 0,
            likely_vm: 0,
            failed: 0,
            worker_failures: BTreeMap::new(),
            findings: Vec::new(),
        })
    }

    pub(super) fn push(&mut self, result: Value) -> Result<()> {
        self.analyzed += 1;
        self.failed += u64::from(result["status"] == "failed");
        for omission in result["frontend"]["dispatch_classification"]["omissions"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if omission["reason"] == "analysis-worker-failed" {
                *self
                    .worker_failures
                    .entry(omission["detail"].as_str().unwrap_or("protocol").to_owned())
                    .or_default() += omission["omitted_records"].as_u64().unwrap_or(1);
            }
        }
        self.spool.push(&result)?;
        match result["tier"].as_str() {
            Some("candidate") => self.candidates += 1,
            Some("likely-vm") => self.likely_vm += 1,
            _ => return Ok(()),
        }
        self.findings.push(result);
        Ok(())
    }
}

/// One content as the session pass keeps it for the next artifact with the
/// same bytes: its analysis or failure, and its native JavaScript source key.
pub(super) struct Analyzed {
    pub(super) source: Option<([u8; 32], u32)>,
    pub(super) outcome: std::result::Result<Content, (&'static str, String)>,
}
impl Analyzed {
    pub(super) fn result(&self, artifact: &Value, context: &Runtime) -> Value {
        match &self.outcome {
            Ok(content) => artifact_result(artifact, content, context),
            Err((code, message)) => failure(artifact, code, message),
        }
    }
}

/// The content analysis of an artifact's bytes, or why they do not parse.
pub(super) fn analyze_content(
    artifact: &Value,
    bytes: &[u8],
    meter: &dispatch_shape::Meter,
) -> std::result::Result<(Content, Option<dispatch_shape::Roles>), String> {
    let runtime = if artifact["kind"] == "javascript" {
        "javascript"
    } else {
        "webassembly"
    };
    // Each lone surrogate is analyzed as the U+FFFD it is shown as, which keeps
    // every byte offset, and is counted in `replacement_character_count`.
    let (source, lone) = if runtime == "javascript" {
        lone_surrogates::text(bytes).ok_or_else(|| "Artifact is not UTF-8 JavaScript".to_owned())?
    } else {
        (std::borrow::Cow::Borrowed(""), 0)
    };
    let (observations, mut frontend, omissions) = if runtime == "javascript" {
        let (obs, omissions) = js(&source).map_err(|e| e.message)?;
        (obs, json!({"replacement_character_count": lone}), omissions)
    } else {
        let (obs, frontend) = wasm(bytes).map_err(|e| e.message)?;
        (obs, frontend, Vec::new())
    };
    // Classification is interpretation over the same bytes, metered on its
    // own and never an input to the observations, score or tier above. Its
    // listed sites name the artifact, which `artifact_result` fills in.
    let classified = classify_artifact(runtime, bytes, meter);
    let roles = classified
        .as_ref()
        .map(|classified| dispatch_shape::Roles::new(classified, meter));
    if let Some(classified) = classified {
        frontend["dispatch_classification"] =
            dispatch_shape::document(&json!("0"), classified.sites, classified.omissions);
    }
    let rules = observations
        .iter()
        .map(|o| o["rule_id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let (score, family_count) = rank(&observations);
    let has_dispatch = rules.contains(&format!(
        "{}.dispatch-loop",
        if runtime == "javascript" {
            "js"
        } else {
            "wasm"
        }
    ));
    let tier = if has_dispatch && score >= 60 && family_count >= 3 {
        "likely-vm"
    } else if score >= 20 {
        "candidate"
    } else {
        "none"
    };
    let mut anti = Vec::new();
    for (id, weight, pattern) in ANTI.iter() {
        if let Some(m) = pattern.find(&source) {
            anti.push(json!({"rule_id":id,"weight":weight,"coordinate":{"byte_offset":m.start(),"byte_size":m.len()},"detail":"Static anti-bot relevance signal. It does not establish VM structure."}));
        }
    }
    let content = Content {
        runtime,
        tier,
        score,
        finding_id: finding(artifact["sha256"].as_str().unwrap(), &rules),
        observations,
        anti,
        frontend,
        omissions,
        bytecode_snapshot: (runtime == "javascript" && tier != "none")
            .then(|| crate::vm_bytecode::snapshot(&source, "0")),
        byte_count: bytes.len(),
    };
    Ok((content, roles))
}

/// An artifact's result: its content analysis, named for the artifact and
/// correlated with the records of its frame.
pub(super) fn artifact_result(artifact: &Value, content: &Content, context: &Runtime) -> Value {
    let mut frontend = content.frontend.clone();
    for site in frontend["dispatch_classification"]["sites"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        site["artifact_id"] = artifact["artifact_id"].clone();
    }
    let mut anti = content.anti.clone();
    let mut omissions = content.omissions.clone();
    let id = &content.finding_id;
    let artifact_node = format!("artifact:{}", artifact["artifact_id"].as_str().unwrap());
    let finding_node = format!("finding:{id}");
    let mut nodes = vec![
        json!({"id":artifact_node,"kind":"artifact","label":artifact["url"]}),
        json!({"id":finding_node,"kind":"vm-candidate","label":id}),
    ];
    let mut edges = vec![
        json!({"from":artifact_node,"to":finding_node,"state":"inferred","reason":"Deterministic static analysis produced this candidate."}),
    ];
    // Frame correlation is a count and a get_events filter: every artifact
    // of a frame shares its records, so none of them is copied per artifact.
    // A zero frame ID means attribution is unavailable (for example a
    // worker), not a shared frame; only records naming the artifact count.
    let frame = input::frame_of(artifact);
    let available = artifact["frame_id"] != "0";
    let frame_context = frame
        .as_ref()
        .filter(|_| available)
        .and_then(|frame| context.frame(frame));
    let own = frame
        .as_ref()
        .zip(artifact["artifact_id"].as_str().filter(|id| *id != "0"))
        .and_then(|(frame, id)| context.attributed(frame, id));
    let empty = BTreeMap::new();
    let own_rules = own.unwrap_or(&empty);
    let mut representatives = BTreeMap::<&str, (&Value, bool)>::new();
    for (rule, stats) in own_rules {
        if let Some(first) = &stats.first {
            representatives.insert(rule, (first, true));
        }
    }
    for (rule, stats) in frame_context
        .map(|frame| &frame.rules)
        .into_iter()
        .flatten()
    {
        if let Some(first) = &stats.first {
            representatives.entry(rule).or_insert((first, false));
        }
    }
    let own_total = own_rules.values().map(|rule| rule.count).sum::<u64>();
    let unavailable = if available {
        0
    } else {
        frame
            .as_ref()
            .and_then(|frame| context.frame(frame))
            .map_or(0, |frame| {
                (frame.requests + frame.rules.values().map(|rule| rule.count).sum::<u64>())
                    .saturating_sub(own_total)
            })
    };
    let weights = runtime_weights();
    for (rule, (event, observed)) in &representatives {
        // Runtime evidence has an event coordinate, never an invented source
        // byte range. It changes relevance only, not structural VM scoring.
        anti.push(json!({"rule_id":rule,"weight":weights[*rule],"event":event_value(event),"event_sequence":event["sequence_number"],"state":if *observed {"observed"} else {"correlated"},"detail":if *observed {"A captured browser-signal event explicitly names this artifact. API use alone does not establish fingerprinting or anti-bot behavior."} else {"A captured browser-signal event shares this artifact's session, navigation metadata, and nonzero frame. Script attribution and causality are unknown; API use alone does not establish fingerprinting or anti-bot behavior."}}));
    }
    // Each scoring representative has a graph node, so every relevance
    // explanation is in the graph; the rest of the frame is counted.
    for (event, observed) in representatives.values().copied() {
        let node = event_node("event", event);
        nodes.push(json!({"id":node,"kind":"browser-signal","label":format!("{} {}",event["category"].as_str().unwrap(),event["type"].as_str().unwrap()),"event":event_value(event),"event_sequence":event["sequence_number"]}));
        edges.push(json!({"from":node,"to":finding_node,"state":if observed {"observed"} else {"correlated"},"reason":if observed {"Captured nonzero artifact attribution; no value flow is claimed."} else {"Matching session, navigation metadata, and nonzero frame; script attribution and causality remain unknown."}}));
    }
    let mut signals = BTreeMap::<&str, (u64, u64)>::new();
    for (rule, stats) in own_rules {
        signals.entry(rule).or_default().0 = stats.count;
    }
    for (rule, stats) in frame_context
        .map(|frame| &frame.rules)
        .into_iter()
        .flatten()
    {
        let entry = signals.entry(rule).or_default();
        entry.1 = stats.count.saturating_sub(entry.0);
    }
    let runtime_context = json!({
        "session_id": artifact["session_id"],
        "navigation_id": artifact["navigation_id"],
        "frame_id": artifact["frame_id"],
        "frame_attribution": if available {"available"} else {"unavailable"},
        "request_records": frame_context.map_or(0, |frame| frame.requests),
        "signal_records": signals.iter().map(|(rule, (observed, correlated))| json!({"rule_id": rule, "observed": observed, "correlated": correlated})).collect::<Vec<_>>(),
        // get_events parameters that list the frame's records, or the
        // artifact's own records when the frame is unknown.
        "events_filter": if available {
            json!({"session_id": artifact["session_id"], "navigation_id": artifact["navigation_id"], "frame_id": artifact["frame_id"]})
        } else {
            json!({"session_id": artifact["session_id"], "artifact_id": artifact["artifact_id"]})
        },
    });
    if unavailable > 0 {
        omissions.push(
            json!({"reason":"runtime-frame-attribution-unavailable","omitted_records":unavailable}),
        );
    }
    let observations = &content.observations;
    let mut result = json!({"artifact_id":artifact["artifact_id"],"artifact_sha256":artifact["sha256"],"runtime":content.runtime,"status":if omissions.is_empty() {"complete"} else {"partial"},"finding_id":id,"tier":content.tier,"vm_score":content.score,"vm_threshold":60,"required_family_count":3,"evidence_families":observations.iter().map(|o|o["family"].as_str().unwrap()).collect::<BTreeSet<_>>(),"observations":observations,"anti_bot_score":anti.iter().map(|o|o["weight"].as_u64().unwrap()).sum::<u64>().min(100),"anti_bot_observations":anti,"runtime_context":runtime_context,"graph":{"nodes":nodes,"edges":edges},"coverage":{"complete":omissions.is_empty(),"observed_bytes":content.byte_count,"total_bytes":content.byte_count,"omissions":omissions,"residual_unknowns":["Static evidence does not confirm guest dispatch at runtime.","Frame context is correlation, not exact value provenance."]},"frontend":frontend});
    if let Some(snapshot) = &content.bytecode_snapshot {
        let mut snapshot = snapshot.clone();
        snapshot["artifact_id"] = artifact["artifact_id"].clone();
        result["bytecode_snapshot"] = snapshot;
    }
    result
}
