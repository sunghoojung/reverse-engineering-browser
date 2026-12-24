use crate::{
    durable,
    error::{Error, Result},
};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path, sync::LazyLock};
#[path = "vm_capture_mode.rs"]
pub(crate) mod capture_mode;
#[path = "vm_dispatch_shape.rs"]
pub(crate) mod dispatch_shape;
#[path = "vm_document.rs"]
pub mod document;
#[path = "vm_identity.rs"]
pub(crate) mod identity;
#[path = "vm_input.rs"]
mod input;
pub(crate) use reb_js_lexer as js_lexer;
#[cfg(test)]
#[path = "vm_review_inputs.rs"]
pub(crate) mod review_inputs;
#[path = "vm_store.rs"]
mod vm_store;
#[path = "vm_wasm_control.rs"]
pub(crate) mod wasm_control;
#[path = "vm_wasm_dispatch.rs"]
mod wasm_dispatch;
#[path = "vm_wasm_tables.rs"]
pub(crate) mod wasm_tables;
pub use document::Analysis;
pub(crate) use input::Runtime;

mod artifact;
mod build;
mod contents;
#[cfg(unix)]
mod follow;
mod js_rules;
mod progress;
mod publish;
pub(crate) mod service;
mod wasm_rules;

pub(crate) use artifact::finish_classification;
#[cfg(test)]
pub(crate) use artifact::{
    analyze_with_meter, analyze_with_roles, classification_under, dispatch_roles,
    javascript_classification,
};
use build::Kept;
use build::build_documents;
#[cfg(unix)]
pub use follow::follow;
pub(crate) use js_rules::{closings, mask};
use progress::Progress;
use publish::publish;

const PROFILE: &str = "anti-bot-vm-detection-v1";
static CONFIG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/vm-profile.json")).expect("VM profile")
});
static JS_RULES: LazyLock<Vec<(&str, &str, Vec<Regex>)>> = LazyLock::new(|| {
    [
        (
            "js.instruction-pointer",
            "A program-counter-like binding is advanced or assigned.",
            vec![r"\b(?:pc|ip|instructionPointer|offset|cursor)\b\s*(?:\+\+|--|[+\-]?=)"],
        ),
        (
            "js.indexed-bytecode-read",
            "A byte-oriented candidate guest program is read by index.",
            vec![
                r"(?i)\b(?:program|bytecode|code|instructions|opcodes|bytes)\s*\[[^\]]+\]",
                r"\b(?:Uint8Array|DataView)\b",
            ],
        ),
        (
            "js.state-effects",
            "Stack, register, accumulator, or memory-like state is mutated.",
            vec![
                r"\.(?:push|pop|shift|unshift)\s*\(",
                r"(?i)\b(?:stack|registers?|accumulator|memory)\b\s*(?:\[|[+\-^|&]?=)",
            ],
        ),
        (
            "js.handler-selection",
            "Opcode cases or an indexed handler collection selects behavior.",
            vec![
                r#"(?i)\bcase\s+(?:0x[0-9a-f]+|\d+|['"][^'"]+['"])?\s*:"#,
                r"(?i)\b(?:handlers?|opcodes?)\s*\[[^\]]+\]",
            ],
        ),
        (
            "js.bounded-exit",
            "A dispatch candidate contains an explicit exit or unknown-opcode frontier.",
            vec![r"\b(?:return|break|throw)\b"],
        ),
    ]
    .into_iter()
    .map(|(id, detail, patterns)| {
        (
            id,
            detail,
            patterns
                .into_iter()
                .map(|p| Regex::new(p).expect("VM rule"))
                .collect(),
        )
    })
    .collect()
});
static ANTI: LazyLock<Vec<(&str, u64, Regex)>> = LazyLock::new(|| {
    [
    ("antibot.canvas-webgl",25,r"(?i)\b(?:canvas|getImageData|toDataURL|webgl|readPixels|getParameter)\b"),
    ("antibot.navigator-device",25,r"(?i)\b(?:navigator|screen|hardwareConcurrency|deviceMemory|platform|timezone|language)\b"),
    ("antibot.automation",20,r"(?i)\b(?:webdriver|automation|headless|permissions\.query)\b"),
    ("antibot.encoding-crypto",15,r"(?i)\b(?:crypto|subtle|digest|base64|btoa|encode|hash)\b"),
    ("antibot.request",15,r"(?i)\b(?:fetch|XMLHttpRequest|sendBeacon|WebSocket)\b"),
].into_iter().map(|(id,weight,p)|(id,weight,Regex::new(p).expect("Anti-bot rule"))).collect()
});
pub(crate) fn current_producer() -> Value {
    json!({"id":"origin-trace-vm-detector","version":"1.18.0"})
}

// The catalog and generated documents share this exact profile projection.
// Keep bibliography revisions outside it so citations never rewrite analysis identity.
pub(crate) fn current_profile() -> Value {
    let mut limits = serde_json::Map::new();
    for (key, value) in CONFIG.as_object().unwrap() {
        if let Some(name) = key.strip_prefix("MAX_")
            && name != "JS_FUNCTION_SIGNATURE_CHARACTERS"
        {
            limits.insert(format!("max_{}", name.to_ascii_lowercase()), value.clone());
        }
    }
    json!({"profile_id":PROFILE,"javascript_scoring_version":3,"javascript_likely_vm_requires_handlers":true,"candidate_threshold":20,"likely_vm_threshold":60,"likely_vm_required_families":3,"rule_weights":CONFIG["RULE_WEIGHTS"],"runtime_evidence_version":2,"runtime_rule_weights":runtime_weights(),"limits":limits})
}

pub(crate) fn current_rule_definitions() -> Vec<Value> {
    let mut rules = Vec::new();
    for (id, weight) in CONFIG["RULE_WEIGHTS"].as_object().unwrap() {
        let detail = JS_RULES.iter().find(|(rule, _, _)| *rule == id)
            .map(|(_, detail, _)| *detail).unwrap_or_else(|| match id.as_str() {
                "js.dispatch-loop" => "A loop and a switch, indexed call or called alias of an indexed read, or a threaded cycle of a table literal's functions dispatching it again, occur in one approximate function region.",
                "wasm.dispatch-loop" => "Decoded br_table or call_indirect occurs inside a loop.",
                "wasm.instruction-pointer" => "A decoded variable is both read and written, with arithmetic in the function.",
                "wasm.linear-memory" => "A decoded instruction accesses linear memory.",
                "wasm.handler-table" => "An indirect call or module table/element section is present.",
                "wasm.bytecode-region" => "A data section is a possible bytecode region, not identified guest instructions.",
                "wasm.bounded-exit" => "A decoded return or trap is present.",
                _ => unreachable!("Every structural rule needs a catalog definition"),
            });
        rules.push(json!({"rule_id":id,"family":CONFIG["RULE_FAMILIES"][id],"weight":weight,
            "scope":if id.starts_with("js.") {"javascript-structure"} else {"wasm-structure"},"summary":detail}));
    }
    for (id, weight, _) in ANTI.iter() {
        rules.push(json!({"rule_id":id,"family":"relevance","weight":weight,"scope":"javascript-lexical-relevance",
            "summary":"An unmasked source-text pattern matches this relevance category; comments and literals can match."}));
    }
    for (id, weight) in runtime_weights().as_object().unwrap() {
        rules.push(json!({"rule_id":id,"family":"relevance","weight":weight,"scope":"retained-runtime-relevance",
            "summary":"A retained browser-surface event is attributed to this artifact or correlated by capture context."}));
    }
    rules.sort_by(|a, b| a["rule_id"].as_str().cmp(&b["rule_id"].as_str()));
    rules
}

fn observation(id: &str, start: usize, end: usize, detail: &str) -> Value {
    json!({"rule_id":id,"family":CONFIG["RULE_FAMILIES"][id],"weight":CONFIG["RULE_WEIGHTS"][id],"coordinate":{"byte_offset":start,"byte_size":end.saturating_sub(start).max(1)},"detail":detail})
}
fn rank(observations: &[Value]) -> (u64, usize) {
    (
        observations
            .iter()
            .map(|o| o["weight"].as_u64().unwrap())
            .sum(),
        observations
            .iter()
            .map(|o| o["family"].as_str().unwrap())
            .collect::<BTreeSet<_>>()
            .len(),
    )
}

pub fn canonical(value: &Value) -> Result<Vec<u8>> {
    let raw = serde_json::to_string(value)?;
    let mut encoded = String::new();
    for ch in raw.chars() {
        if ch.is_ascii() {
            encoded.push(ch);
        } else {
            for unit in ch.encode_utf16(&mut [0; 2]) {
                use std::fmt::Write;
                let _ = write!(encoded, "\\u{unit:04x}");
            }
        }
    }
    Ok(encoded.into_bytes())
}
pub(crate) fn digest(value: &Value) -> Result<String> {
    Ok(hex::encode(Sha256::digest(canonical(value)?)))
}
fn finding(hash: &str, rules: &[String]) -> String {
    let mut rules = rules.to_vec();
    rules.sort();
    hex::encode(Sha256::digest(format!(
        "{PROFILE}:{hash}:{}",
        rules.join(",")
    )))[..24]
        .into()
}
fn failure(artifact: &Value, code: &str, message: &str) -> Value {
    json!({"artifact_id":artifact["artifact_id"],"artifact_sha256":artifact["sha256"],"runtime":if artifact["kind"]=="javascript" {"javascript"} else {"webassembly"},"status":"failed","error":{"code":code,"message":message},"coverage":{"complete":false,"omissions":[{"reason":code}]}})
}
fn event_value(event: &Value) -> Value {
    json!({"session_id":event["session_id"],"process_id":event["process_id"],"sequence_number":event["sequence_number"]})
}
fn event_node(prefix: &str, event: &Value) -> String {
    format!(
        "{prefix}:{}:{}:{}",
        event["session_id"].as_str().unwrap(),
        event["process_id"].as_u64().unwrap(),
        event["sequence_number"].as_str().unwrap()
    )
}
fn runtime_rule(event: &Value) -> Option<&'static str> {
    match (event["category"].as_str()?, event["type"].as_str()?) {
        ("canvas" | "webgl", "api_call" | "property_read") => Some("antibot.runtime-canvas-webgl"),
        ("navigator", "api_call" | "property_read") => Some("antibot.runtime-navigator-device"),
        ("web_audio", "api_call") => Some("antibot.runtime-web-audio"),
        _ => None,
    }
}
fn runtime_weights() -> Value {
    json!({"antibot.runtime-canvas-webgl":25,"antibot.runtime-navigator-device":25,"antibot.runtime-web-audio":25})
}

pub(crate) struct Documents {
    pub analysis: Analysis,
    pub opcode_workspace: Result<Value>,
    pub host_links: Result<Value>,
    /// Why they are here only: the store is read-only. They are whole.
    pub unwritten: Option<Error>,
}

impl Documents {
    /// Whether all three were made and written, as the CLI promises.
    fn published(self) -> Result<Analysis> {
        if let Some(error) = self.unwritten {
            return Err(error);
        }
        self.opcode_workspace?;
        self.host_links?;
        Ok(self.analysis)
    }
}

pub(crate) fn store_documents(root: &Path, event_store: &Path) -> Result<Documents> {
    let progress = Progress::default();
    analyze_again(&mut Kept::default(), root, event_store, &progress)
}

/// Analyzes the stores as they are now, going on from what `kept` holds of
/// the last analysis, and publishes the documents, unless the store is
/// read-only.
fn analyze_again(
    kept: &mut Kept,
    root: &Path,
    event_store: &Path,
    progress: &Progress,
) -> Result<Documents> {
    let mut documents = build_documents(kept, root, event_store, progress)?;
    let first = root.join(publish::CHAIN[0]);
    // Asked before anything is replaced: a folder that takes no file can still
    // hold files that can be opened for writing.
    match first.parent().and_then(durable::read_only) {
        Some(error) => {
            documents.unwritten = Some(durable::refused(&first, "written", error));
        }
        None => publish(root, &mut documents, &mut durable::write_private_from)?,
    }
    Ok(documents)
}

/// Publishes the documents and returns the analysis, held by reference.
pub fn store_analysis(root: &Path, event_store: &Path) -> Result<Analysis> {
    store_documents(root, event_store)?.published()
}

pub fn store(root: &Path, event_store: &Path) -> Result<Value> {
    store_analysis(root, event_store)?.document()
}

#[cfg(all(test, unix))]
mod chain_tests;

#[cfg(test)]
mod continuation_tests;

#[cfg(test)]
mod profile_tests;

#[cfg(test)]
mod dispatch_shape_tests;
