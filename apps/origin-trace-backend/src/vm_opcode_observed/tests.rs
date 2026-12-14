//! Tests of observed claims and nested guests over real evidence stores.
//! The shared store and fixture builders, the native Wasm guest fixture and
//! its nested-guest tests live here; JavaScript and call_indirect claims
//! have their own modules.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

#[path = "tests/call_indirect.rs"]
mod call_indirect;
#[path = "tests/javascript.rs"]
mod javascript;

// Distinct identities, so the exported store can join other rendered-UI stores.
const SCOPE: [(&str, &str); 3] = [
    ("session_id", "41"),
    ("navigation_id", "42"),
    ("frame_id", "43"),
];
const MODULE: u64 = 401;

fn artifact(root: &Path, id: u64, kind: &str, bytes: &[u8], parent: u64, creator: u64) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    fs::create_dir_all(root.join("blobs")).unwrap();
    fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
    let origin = match kind {
        "javascript" => "dynamic_javascript",
        "wasm" => "webassembly_compile",
        _ => "native_wasm_guest",
    };
    let mut row = json!({"protocol_version":1,"artifact_id":id.to_string(),"parent_artifact_id":parent.to_string(),
        "creator_event_id":creator.to_string(),"execution_context_id":"1","capture_origin":origin,"kind":kind,
        "url":"fixture://observed-claims","mime_type":"application/octet-stream","byte_size":bytes.len(),
        "sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    for (key, value) in SCOPE {
        row[key] = json!(value);
    }
    row
}

/// A complete broker-written event record, as the event API serves it.
fn event(kind: &str, seq: u64, parent: u64, artifact: u64, payload: &[u8]) -> Value {
    let mut row = json!({"protocol_version":3,"artifact_id":artifact.to_string(),"sequence_number":seq.to_string(),
        "monotonic_time_ns":seq.to_string(),"process_id":41,"thread_id":5,"tab_id":0,"request_id":"0",
        "browser_context_id_high":"0","browser_context_id_low":"0","encoded_data_length":"0","decoded_body_length":"0",
        "status_code":0,"error_code":0,"resource_type":0,"initiator_request_id":0,"initiator_process_id":0,
        "category":"vm","type":kind,"parent_event_id":parent.to_string(),"flags":0,"payload_size":payload.len(),
        "payload_encoding":"hex","payload_truncated":false,"payload":hex::encode(payload)});
    for (key, value) in SCOPE {
        row[key] = json!(value);
    }
    row
}

fn put(payload: &mut [u8], at: usize, value: u64, width: usize) {
    payload[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
}

/// The shipped strict UI consumer, run on an exact backend document.
fn ui_accepts(document: &Value) -> bool {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../research-ui");
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), serde_json::to_vec(document).unwrap()).unwrap();
    let output = std::process::Command::new("node")
        .args([
            "--eval",
            r#"
const fs = require('node:fs'), path = require('node:path');
// evidence_models.js and its parts, in the order index.html loads them.
const html = fs.readFileSync(path.join(process.argv[1], 'index.html'), 'utf8');
const model = [...html.matchAll(/<script src="(evidence_models(?:_[a-z0-9_]+)?\.js)"><\/script>/g)]
  .map(match => fs.readFileSync(path.join(process.argv[1], match[1]), 'utf8')).join('\n');
const validate = new Function(model + '\nreturn isVmOpcodeWorkspaceDocument;')();
process.exit(validate(JSON.parse(fs.readFileSync(process.argv[2], 'utf8'))) ? 0 : 3);
"#,
        ])
        .arg(ui)
        .arg(file.path())
        .output()
        .expect("Node.js runs the shipped UI validator");
    assert!(
        matches!(output.status.code(), Some(0 | 3)),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.status.success()
}

fn document(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join("analysis/vm-opcode-workspace-v2.json")).unwrap())
        .unwrap()
}

/// Runs the real analyzer over one store and returns the first workspace.
fn analyze(root: &Path, artifacts: &[Value], events: &[Value]) -> Value {
    let lines = |rows: &[Value]| {
        rows.iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>()
    };
    fs::write(root.join("manifest.jsonl"), lines(artifacts)).unwrap();
    fs::write(root.join("events.jsonl"), lines(events)).unwrap();
    crate::vm::store(root, &root.join("events.jsonl")).unwrap();
    let document = document(root);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors = validator
        .iter_errors(&document)
        .map(|e| e.to_string())
        .collect::<Vec<_>>();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        ui_accepts(&document),
        "shipped UI validator rejected {document:#}"
    );
    document["workspaces"][0].clone()
}

fn omission<'a>(workspace: &'a Value, reason: &str) -> Option<&'a str> {
    workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["reason"] == reason)
        .map(|row| row["detail"].as_str().unwrap())
}

/// Owned two-level interpreter. The outer loop masks each fetched byte to
/// a selector, and its arm 2 runs a second interpreter over its own buffer.
/// `route` is a one-shot router, never an interpreter.
const NESTED: &str = r#"(module
      (memory 1)
      (func $inner (param $code i32) (param $len i32) (local $pc i32) (local $op i32)
        (block $exit (loop $dispatch
          (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
          (local.set $op (i32.load8_u (i32.add (local.get $code) (local.get $pc))))
          (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
          (block $two (block $one (block $zero
            (br_table $zero $one $two $exit (local.get $op)))
            (br $dispatch)) (br $dispatch))
          (br $dispatch))))
      (func $outer (export "run") (param $code i32) (param $len i32) (local $pc i32) (local $op i32)
        (block $exit (loop $dispatch
          (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
          (local.set $op (i32.and (i32.load8_u (i32.add (local.get $code) (local.get $pc))) (i32.const 3)))
          (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
          (block $call (block $one (block $zero
            (br_table $zero $one $call $exit (local.get $op)))
            (br $dispatch)) (br $dispatch))
          (call $inner (i32.const 64) (i32.const 3))
          (br $dispatch))))
      (func $route (export "route") (param $k i32) (result i32)
        (block $b (block $a (br_table $a $b (local.get $k))) (return (i32.const 1)))
        (i32.const 2)))"#;

struct Guest {
    root: tempfile::TempDir,
    artifacts: Vec<Value>,
    events: Vec<Value>,
}

/// Native guest records exactly as the reader admits them: one adapter per
/// dispatch site, one invocation marker per activation, one snapshot per
/// dispatch. Buffers: outer [1, 6, 3, 0] at 0, inner [0, 1, 3] at 64.
fn guest() -> Guest {
    let bytes = wat::parse_str(NESTED).unwrap();
    let mut module = super::super::native_module::Module::parse(&bytes).unwrap();
    let site = |module: &mut super::super::native_module::Module<'_>, index| {
        let tables = &module.function(index).unwrap().br_tables;
        let (offset, count) = tables.iter().next().unwrap();
        (u64::from(*offset), u64::from(*count))
    };
    let (inner_site, inner_count) = site(&mut module, 0);
    let (outer_site, outer_count) = site(&mut module, 1);
    let (route_site, route_count) = site(&mut module, 2);
    let root = tempfile::tempdir().unwrap();
    let wasm = artifact(root.path(), MODULE, "wasm", &bytes, 0, 0);
    let mut artifacts = vec![wasm.clone()];
    let mut adapter = |id: u64, function: u64, offset: u64, creator: u64| {
        let recipe = json!({"version":1,"sample_limit":16,"module_sha256":wasm["sha256"],"function_index":function,
            "dispatch_module_offset":offset,"pc":{"local_index":2,"value_type":"i32","adjustment":"-1","subtract_memory_base":false},
            "bytecode":{"memory_index":0,"base":{"kind":"local","local_index":0,"value_type":"i32"},
            "length":{"kind":"local","local_index":1,"value_type":"i32"}},"opcode":{"width":1,"endian":"little"},"import_call_offsets":[]});
        let row = artifact(
            root.path(),
            id,
            "wasm_guest_adapter",
            &crate::vm::canonical(&recipe).unwrap(),
            MODULE,
            creator,
        );
        let sha = hex::decode(row["sha256"].as_str().unwrap()).unwrap();
        artifacts.push(row);
        sha
    };
    let outer_sha = adapter(MODULE + 1, 1, outer_site, 1);
    let inner_sha = adapter(MODULE + 2, 0, inner_site, 4);
    let invocation = |seq, function, invocation, adapter_id, parent, sha: &[u8]| {
        let mut p = vec![0u8; 128];
        p[..4].copy_from_slice(&[1, 0, 128, 0]);
        put(&mut p, 4, function, 4);
        put(&mut p, 8, 7, 8);
        put(&mut p, 16, invocation, 8);
        put(&mut p, 24, adapter_id, 8);
        p[32..64].copy_from_slice(sha);
        put(&mut p, 64, parent, 8);
        event("wasm_guest_invocation", seq, 0, MODULE, &p)
    };
    let mut events = vec![invocation(1, 1, 8, MODULE + 1, 0, &outer_sha)];
    let mut dispatch = |seq: u64,
                        parent,
                        function,
                        (offset, count): (u64, u64),
                        invocation,
                        buffer: (u64, &[u8]),
                        pc: u64,
                        sha: &[u8]| {
        let opcode = u64::from(buffer.1[pc as usize]);
        let selector = if function == 1 { opcode & 3 } else { opcode };
        artifacts.push(artifact(
            root.path(),
            MODULE + 100 + seq,
            "bytecode_buffer",
            buffer.1,
            MODULE,
            seq,
        ));
        let mut p = vec![0u8; 128];
        p[..4].copy_from_slice(&[1, 0, 128, 0]);
        for (at, value, width) in [
            (4, function, 4),
            (8, offset, 4),
            (12, selector, 4),
            (16, count, 4),
            (20, seq, 4),
            (24, 7, 8),
            (32, invocation, 8),
            (40, pc, 8),
            (48, pc + 1, 8),
            (56, MODULE + 100 + seq, 8),
            (64, buffer.0, 8),
            (72, buffer.1.len() as u64, 4),
            (76, 2, 4),
            (80, u64::MAX, 8),
            (88, 0, 4),
            (92, opcode, 4),
        ] {
            put(&mut p, at, value, width);
        }
        p[96..].copy_from_slice(sha);
        event("wasm_guest_dispatch", seq, parent, MODULE, &p)
    };
    let outer_code: &[u8] = &[1, 6, 3, 0];
    let inner_code: &[u8] = &[0, 1, 3];
    let outer = (outer_site, outer_count);
    let inner = (inner_site, inner_count);
    events.push(dispatch(2, 1, 1, outer, 8, (0, outer_code), 0, &outer_sha));
    events.push(dispatch(3, 1, 1, outer, 8, (0, outer_code), 1, &outer_sha));
    events.push(invocation(4, 0, 9, MODULE + 2, 8, &inner_sha));
    events.push(dispatch(5, 4, 0, inner, 9, (64, inner_code), 0, &inner_sha));
    events.push(dispatch(6, 4, 0, inner, 9, (64, inner_code), 1, &inner_sha));
    events.push(dispatch(7, 1, 1, outer, 8, (0, outer_code), 2, &outer_sha));
    // A physical br_table execution at the one-shot router.
    let mut physical = vec![0u8; 128];
    physical[..4].copy_from_slice(&[1, 0, 128, 0]);
    put(&mut physical, 4, 2, 4);
    put(&mut physical, 8, route_site, 4);
    put(&mut physical, 16, route_count, 4);
    events.push(event("wasm_dispatch_observation", 8, 0, MODULE, &physical));
    Guest {
        root,
        artifacts,
        events,
    }
}

fn rerun(guest: &Guest) -> Value {
    analyze(guest.root.path(), &guest.artifacts, &guest.events)
}

#[test]
fn wasm_observed_claims_keep_exact_sites_and_contradictions() {
    let guest = guest();
    let workspace = rerun(&guest);
    assert_eq!(workspace["native_guest_sample_count"], 5, "{workspace:#}");
    let claims = workspace["observed_claims"].as_array().unwrap();
    let rows = claims
        .iter()
        .map(|c| {
            (
                c["site"]["function_index"].as_u64().unwrap(),
                c["selector"].as_u64().unwrap(),
                c["opcode"].as_u64().unwrap(),
                c["handler"]["arm"].as_u64().unwrap(),
                c["static_claim"]["state"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rows,
        [
            (0, 0, 0, 0, "agrees"),
            (0, 1, 1, 1, "agrees"),
            (1, 1, 1, 1, "agrees"),
            (1, 2, 6, 2, "disagrees"),
            (1, 3, 3, 3, "absent")
        ]
    );
    let contradiction = &claims[3];
    assert_eq!(contradiction["stream"], "native-guest");
    assert_eq!(contradiction["site_attribution"], "exact");
    assert_eq!(
        contradiction["events"],
        json!([{"session_id":"41","process_id":41,"sequence_number":"3"}])
    );
    assert_eq!(contradiction["static_claim"]["opcode"], 2);
    assert_eq!(claims[4]["handler"]["is_default"], true);
    // The router's physical execution is retained but claims nothing.
    assert_eq!(workspace["native_wasm_observation_count"], 1);
    assert!(claims.iter().all(|c| c["stream"] == "native-guest"));
    assert!(
        omission(&workspace, "observed-claims-not-interpreter")
            .unwrap()
            .starts_with("1 retained native dispatch record is")
    );
    // Static arm rows keep their selector labels.
    let arm = workspace["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| {
            h["source"]["byte_offset"] == contradiction["site"]["byte_offset"] && h["opcode"] == 2
        })
        .unwrap();
    assert_eq!(arm["state"], "observed");
}

#[test]
fn nested_guest_links_inner_interpreter_to_outer_handler() {
    let mut guest = guest();
    let workspace = rerun(&guest);
    // The rendered UI acceptance shows this exact store.
    super::super::export_golden_evidence(guest.root.path(), "REB_VM_OBSERVED_EVIDENCE_OUTPUT");
    let nested = workspace["nested_guests"].as_array().unwrap();
    assert_eq!(nested.len(), 1, "{workspace:#}");
    let (outer, inner) = (&nested[0]["outer"], &nested[0]["inner"]);
    assert_eq!(nested[0]["confidence"], "observed");
    assert_eq!(
        (
            outer["function_index"].as_u64(),
            outer["invocation_id"].as_str()
        ),
        (Some(1), Some("8"))
    );
    assert_eq!(outer["dispatch_event"]["sequence_number"], "3");
    assert_eq!(
        (
            outer["selector"].as_u64(),
            outer["opcode"].as_u64(),
            outer["selected_arm"].as_u64()
        ),
        (Some(2), Some(6), Some(2))
    );
    assert_eq!(outer["basis"], "contiguous-sequence");
    assert_eq!(
        (
            inner["function_index"].as_u64(),
            inner["invocation_id"].as_str(),
            inner["memory_base"].as_str()
        ),
        (Some(0), Some("9"), Some("64"))
    );
    assert_eq!(
        inner["observed_opcodes"],
        json!([{"opcode":0,"sample_count":1},{"opcode":1,"sample_count":1}])
    );
    assert_eq!(inner["sample_count"], 2);
    assert!(omission(&workspace, "nested-guest-unproven").is_none());
    // A nested guest must name the inner rows it summarizes.
    let mut forged = document(guest.root.path());
    forged["workspaces"][0]["nested_guests"][0]["inner"]["invocation_id"] = json!("8");
    assert!(!ui_accepts(&forged));
    // A lost driving dispatch still links, but only to the nearest retained one.
    let saved = guest.events.remove(2);
    let workspace = rerun(&guest);
    let outer = &workspace["nested_guests"][0]["outer"];
    assert_eq!(
        (
            outer["dispatch_event"]["sequence_number"].as_str(),
            outer["basis"].as_str()
        ),
        (Some("2"), Some("nearest-retained"))
    );
    guest.events.insert(2, saved);
    // Another thread, or a parent this capture never retained, is not nesting.
    for change in ["thread", "parent"] {
        let mut guest = super::tests::guest();
        for event in &mut guest.events[3..6] {
            if change == "thread" {
                event["thread_id"] = json!(6);
            } else if event["type"] == "wasm_guest_invocation" {
                let mut p = hex::decode(event["payload"].as_str().unwrap()).unwrap();
                put(&mut p, 64, 99, 8);
                event["payload"] = json!(hex::encode(p));
            }
        }
        let workspace = rerun(&guest);
        assert_eq!(workspace["native_guest_sample_count"], 5, "{change}");
        assert!(workspace.get("nested_guests").is_none(), "{change}");
        assert!(
            omission(&workspace, "nested-guest-unproven")
                .unwrap()
                .starts_with("1 guest activation names"),
            "{change}"
        );
    }
}

/// Rewrites the inner invocation marker as version 2 naming `dispatch`.
fn name_parent_dispatch(guest: &mut Guest, dispatch: u64) {
    let marker = &mut guest.events[3];
    assert_eq!(marker["type"], "wasm_guest_invocation");
    let mut p = hex::decode(marker["payload"].as_str().unwrap()).unwrap();
    p[0] = 2;
    put(&mut p, 72, dispatch, 8);
    marker["payload"] = json!(hex::encode(p));
}

#[test]
fn nested_guest_uses_the_exact_parent_dispatch_when_named() {
    let mut guest = guest();
    name_parent_dispatch(&mut guest, 3);
    let workspace = rerun(&guest);
    assert_eq!(workspace["native_guest_sample_count"], 5, "{workspace:#}");
    let outer = &workspace["nested_guests"][0]["outer"];
    assert_eq!(outer["dispatch_event"]["sequence_number"], "3");
    assert_eq!(outer["basis"], "exact-parent-dispatch");
    assert!(omission(&workspace, "nested-guest-unproven").is_none());
    // A named dispatch that is lost (3 removed), contradicted by a later
    // retained parent dispatch (2), or not a dispatch at all (1, the outer
    // marker) is unproven. It never falls back to the nearest retained guess.
    for named in [3, 2, 1] {
        let mut guest = super::tests::guest();
        name_parent_dispatch(&mut guest, named);
        if named == 3 {
            guest.events.remove(2);
        }
        let workspace = rerun(&guest);
        assert_eq!(
            workspace["native_guest_sample_count"],
            5 - u64::from(named == 3)
        );
        assert!(workspace.get("nested_guests").is_none(), "{named}");
        assert!(
            omission(&workspace, "nested-guest-unproven").is_some(),
            "{named}"
        );
    }
    // A version 2 parent without an exact dispatch keeps the sequence basis.
    let mut guest = super::tests::guest();
    name_parent_dispatch(&mut guest, 0);
    let outer = &rerun(&guest)["nested_guests"][0]["outer"];
    assert_eq!(outer["basis"], "contiguous-sequence");
    assert_eq!(outer["dispatch_event"]["sequence_number"], "3");
}

/// Rewrites the store as one live multi-site capture: a single version 2
/// adapter names both dispatchers (site 0 the inner function 0, site 1 the
/// outer function 1) and every marker is version 3 with its site.
fn share_one_adapter(guest: &mut Guest) {
    let recipe = |id: u64| -> Value {
        let row = guest
            .artifacts
            .iter()
            .find(|a| a["artifact_id"].as_str().and_then(|text| text.parse().ok()) == Some(id))
            .unwrap();
        serde_json::from_slice(
            &fs::read(
                guest
                    .root
                    .path()
                    .join(row["content_path"].as_str().unwrap()),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let site = |mut r: Value| {
        let map = r.as_object_mut().unwrap();
        for key in ["version", "sample_limit", "module_sha256"] {
            map.remove(key);
        }
        r
    };
    let (outer, inner) = (recipe(MODULE + 1), recipe(MODULE + 2));
    let shared = json!({"version":2,"sample_limit":16,"module_sha256":outer["module_sha256"],
        "sites":[site(inner),site(outer)]});
    let row = artifact(
        guest.root.path(),
        MODULE + 1,
        "wasm_guest_adapter",
        &crate::vm::canonical(&shared).unwrap(),
        MODULE,
        1,
    );
    let sha = hex::decode(row["sha256"].as_str().unwrap()).unwrap();
    guest
        .artifacts
        .retain(|a| a["kind"] != "wasm_guest_adapter");
    guest.artifacts.push(row);
    for event in &mut guest.events {
        let mut p = hex::decode(event["payload"].as_str().unwrap()).unwrap();
        match event["type"].as_str() {
            Some("wasm_guest_invocation") => {
                p[0] = 3;
                put(&mut p, 24, MODULE + 1, 8);
                p[32..64].copy_from_slice(&sha);
                let function = u64::from(p[4]);
                put(&mut p, 80, if function == 0 { 0 } else { 1 }, 4);
            }
            Some("wasm_guest_dispatch") => p[96..].copy_from_slice(&sha),
            _ => continue,
        }
        event["payload"] = json!(hex::encode(p));
    }
}

#[test]
fn nested_guest_links_two_sites_of_one_adapter() {
    // The inner interpreter at site 0 names the outer interpreter's exact
    // current dispatch at site 1, as a live two-site capture writes it.
    let mut guest = guest();
    name_parent_dispatch(&mut guest, 3);
    share_one_adapter(&mut guest);
    let workspace = rerun(&guest);
    assert_eq!(workspace["native_guest_sample_count"], 5, "{workspace:#}");
    let nested = workspace["nested_guests"].as_array().unwrap();
    assert_eq!(nested.len(), 1, "{workspace:#}");
    let (outer, inner) = (&nested[0]["outer"], &nested[0]["inner"]);
    assert_eq!(
        (
            outer["function_index"].as_u64(),
            outer["invocation_id"].as_str(),
            outer["dispatch_event"]["sequence_number"].as_str(),
            outer["basis"].as_str()
        ),
        (Some(1), Some("8"), Some("3"), Some("exact-parent-dispatch"))
    );
    assert_eq!(
        (
            inner["function_index"].as_u64(),
            inner["sample_count"].as_u64()
        ),
        (Some(0), Some(2))
    );
    assert!(omission(&workspace, "nested-guest-unproven").is_none());
    // A marker naming the other site of the same adapter is refused, so the
    // inner rows are not retained and nothing is linked.
    let mut wrong = super::tests::guest();
    name_parent_dispatch(&mut wrong, 3);
    share_one_adapter(&mut wrong);
    let marker = &mut wrong.events[3];
    let mut p = hex::decode(marker["payload"].as_str().unwrap()).unwrap();
    put(&mut p, 80, 1, 4);
    marker["payload"] = json!(hex::encode(p));
    let workspace = rerun(&wrong);
    assert_eq!(workspace["native_guest_sample_count"], 3);
    assert!(workspace.get("nested_guests").is_none());
}

/// The OpenAPI component carries the same definitions without descriptions.
#[test]
fn observed_contract_copies_match_the_standalone_schema() {
    fn strip(value: &Value) -> Value {
        match value {
            Value::Object(map) => map
                .iter()
                .filter(|(k, _)| *k != "description")
                .map(|(k, v)| (k.clone(), strip(v)))
                .collect(),
            Value::Array(items) => items.iter().map(strip).collect(),
            other => other.clone(),
        }
    }
    let standalone: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let openapi: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let copy = &openapi["components"]["schemas"]["VmOpcodeWorkspace"]["$defs"];
    let rewrite = |value: &Value| -> Value {
        serde_json::from_str(&serde_json::to_string(&strip(value)).unwrap().replace(
            "\"#/$defs/",
            "\"#/components/schemas/VmOpcodeWorkspace/$defs/",
        ))
        .unwrap()
    };
    for name in [
        "observedClaim",
        "nestedGuest",
        "nativeJsObservation",
        "jsDispatchArming",
    ] {
        assert_eq!(copy[name], rewrite(&standalone["$defs"][name]), "{name}");
    }
    for field in [
        "observed_claims",
        "nested_guests",
        "native_js_observations",
        "native_js_observation_count",
        "js_dispatch_arming",
    ] {
        let path = |defs: &Value| defs["workspace"]["properties"][field].clone();
        assert_eq!(path(copy), rewrite(&path(&standalone["$defs"])), "{field}");
    }
}
