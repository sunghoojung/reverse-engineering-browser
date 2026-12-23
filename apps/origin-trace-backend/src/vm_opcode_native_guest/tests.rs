//! Tests of native guest samples over real evidence stores: the shared
//! recipe, module and event fixture, exact-site policy, one execution seen by
//! both callbacks, and the C++ encoder goldens.
use super::{super::facts::over, *};

fn collect(
    root: &Path,
    module: &Value,
    bytes: &[u8],
    wasm: Option<&mut Module<'_>>,
    artifacts: &[Value],
    events: &[Value],
) -> Samples {
    let artifacts = SnapshotArtifacts::new(artifacts.to_vec());
    over(events, |facts, _| {
        super::collect(root, module, bytes, wasm, &artifacts, &facts.guest)
    })
}
use sha2::{Digest, Sha256};
use std::fs;

#[path = "tests/admission.rs"]
mod admission;

fn wasm() -> Vec<u8> {
    hex::decode("0061736d010000000104016000000302010005030100010a1d011b01017f0340200041016a210041002d00001a41000e020000000b0b").unwrap()
}
fn artifact(root: &Path, id: u64, kind: &str, bytes: &[u8], parent: u64, creator: u64) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    fs::create_dir_all(root.join("blobs")).unwrap();
    fs::write(root.join(format!("blobs/{hash}.bin")), bytes).unwrap();
    json!({"protocol_version":1,"artifact_id":id.to_string(),"session_id":"1","navigation_id":"2","frame_id":"3","parent_artifact_id":parent.to_string(),"creator_event_id":creator.to_string(),"execution_context_id":"1","capture_origin":if parent==0{"webassembly_compile"}else{"native_wasm_guest"},"kind":kind,"url":"fixture://native-guest","mime_type":"application/octet-stream","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")})
}
fn recipe(hash: &Value) -> Value {
    json!({"version":1,"sample_limit":16,"module_sha256":hash,"function_index":0,"dispatch_module_offset":47,"pc":{"local_index":0,"value_type":"i32","adjustment":"-3","subtract_memory_base":false},"bytecode":{"memory_index":0,"base":{"kind":"constant","value":"0"},"length":{"kind":"constant","value":"2"}},"opcode":{"width":1,"endian":"little"},"import_call_offsets":[]})
}
fn event(kind: &str, seq: u64, parent: u64, p: &[u8]) -> Value {
    json!({"protocol_version":3,"session_id":"1","navigation_id":"2","frame_id":"3","artifact_id":"1","sequence_number":seq.to_string(),"monotonic_time_ns":seq.to_string(),"process_id":4,"thread_id":5,"category":"vm","type":kind,"parent_event_id":parent.to_string(),"flags":0,"payload_size":128,"payload_encoding":"hex","payload_truncated":false,"payload":hex::encode(p)})
}
fn put32(p: &mut [u8], at: usize, v: u32) {
    p[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(p: &mut [u8], at: usize, v: u64) {
    p[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
fn mutate(e: &mut Value, f: impl FnOnce(&mut Vec<u8>)) {
    let mut p = hex::decode(e["payload"].as_str().unwrap()).unwrap();
    f(&mut p);
    e["payload"] = json!(hex::encode(p));
}
struct Fixture {
    root: tempfile::TempDir,
    module: Value,
    aux: Vec<Value>,
    events: Vec<Value>,
    bytes: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_module(wasm(), 0, 47)
    }
    fn with_module(bytes: Vec<u8>, function: u32, site: u32) -> Self {
        let root = tempfile::tempdir().unwrap();
        let module = artifact(root.path(), 1, "wasm", &bytes, 0, 0);
        let mut r = recipe(&module["sha256"]);
        r["function_index"] = json!(function);
        r["dispatch_module_offset"] = json!(site);
        let a = artifact(
            root.path(),
            2,
            "wasm_guest_adapter",
            &crate::vm::canonical(&r).unwrap(),
            1,
            1,
        );
        let b = artifact(root.path(), 3, "bytecode_buffer", &[42, 5], 1, 2);
        let sha = hex::decode(a["sha256"].as_str().unwrap()).unwrap();
        let mut inv = vec![0u8; 128];
        inv[..4].copy_from_slice(&[1, 0, 128, 0]);
        put32(&mut inv, 4, function);
        put64(&mut inv, 8, 7);
        put64(&mut inv, 16, 8);
        put64(&mut inv, 24, 2);
        inv[32..64].copy_from_slice(&sha);
        let mut p = vec![0u8; 128];
        p[..4].copy_from_slice(&[1, 0, 128, 0]);
        put32(&mut p, 4, function);
        put32(&mut p, 8, site);
        put32(&mut p, 12, u32::MAX);
        put32(&mut p, 16, 2);
        put64(&mut p, 24, 7);
        put64(&mut p, 32, 8);
        put64(&mut p, 40, 1);
        put64(&mut p, 48, 4);
        put64(&mut p, 56, 3);
        put32(&mut p, 72, 2);
        put64(&mut p, 80, (-3i64) as u64);
        put32(&mut p, 92, 5);
        p[96..].copy_from_slice(&sha);
        Self {
            root,
            module,
            aux: vec![a, b],
            events: vec![
                event("wasm_guest_invocation", 1, 0, &inv),
                event("wasm_guest_dispatch", 2, 1, &p),
            ],
            bytes,
        }
    }
    fn read(&self) -> Samples {
        collect(
            self.root.path(),
            &self.module,
            &self.bytes,
            Module::parse(&self.bytes).as_mut(),
            &self.aux,
            &self.events,
        )
    }
    fn set_recipe(&mut self, r: Value) {
        self.aux[0] = artifact(
            self.root.path(),
            2,
            "wasm_guest_adapter",
            &crate::vm::canonical(&r).unwrap(),
            1,
            1,
        );
        let hash = hex::decode(self.aux[0]["sha256"].as_str().unwrap()).unwrap();
        mutate(&mut self.events[0], |p| p[32..64].copy_from_slice(&hash));
        mutate(&mut self.events[1], |p| p[96..].copy_from_slice(&hash));
    }
}
#[test]
fn native_guest_exact_site_and_empty_import_policy() {
    let f = Fixture::new();
    let s = f.read();
    let mut handlers = vec![
        json!({"opcode":null,"label":"br_table default","source":{"byte_offset":47},"sample_count":0}),
        json!({"opcode":null,"label":"br_table default","source":{"byte_offset":99},"sample_count":0}),
    ];
    s.attach(&mut handlers);
    assert_eq!(handlers[0]["native_guest_sample_count"], 1);
    assert!(handlers[1].get("native_guest_sample_count").is_none());
    let workspace = json!({"workspaces":[{"interpreter_artifact_id":"1","source_artifact_sha256":f.module["sha256"],"samples":[],"native_guest_samples":s.rows,"sample_count":1}]});
    let mut host = f.events[1].clone();
    host["category"] = json!("runtime");
    host["type"] = json!("api_call");
    host["sequence_number"] = json!("3");
    host["parent_event_id"] = json!("2");
    let runtime = crate::vm::Runtime::of(std::slice::from_ref(&host));
    let hosts = [crate::vm_host_links::Host::of(&host).unwrap()];
    let links = crate::vm_host_links::document(&workspace, &[f.module], &hosts, &runtime).unwrap();
    assert!(links["workspaces"][0]["links"][0]["guest_position"].is_null());
}
// V8 fires the physical and the guest callback for one br_table execution
// at an adapter site. The workspace must not count that execution twice.
#[test]
fn physical_and_guest_events_for_one_execution_are_not_summed() {
    let f = Fixture::new();
    let mut physical = vec![0u8; 128];
    physical[..4].copy_from_slice(&[1, 0, 128, 0]);
    put32(&mut physical, 8, 47);
    put32(&mut physical, 12, u32::MAX);
    put32(&mut physical, 16, 2);
    let observation = event("wasm_dispatch_observation", 10, 0, &physical);
    let mut events = f.events.clone();
    events.insert(1, observation);
    fs::write(
        f.root.path().join("manifest.jsonl"),
        [&f.module, &f.aux[0], &f.aux[1]]
            .iter()
            .map(|a| format!("{}\n", serde_json::to_string(a).unwrap()))
            .collect::<String>(),
    )
    .unwrap();
    let path = f.root.path().join("events.jsonl");
    fs::write(
        &path,
        events
            .iter()
            .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
            .collect::<String>(),
    )
    .unwrap();
    crate::vm::store(f.root.path(), &path).unwrap();
    let doc: Value = serde_json::from_slice(
        &fs::read(f.root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
    )
    .unwrap();
    let workspace = &doc["workspaces"][0];
    assert_eq!(workspace["native_wasm_observation_count"], 1);
    assert_eq!(workspace["native_guest_sample_count"], 1);
    assert_eq!(workspace["sample_count"], 0, "dispatch reports only");
    assert_eq!(doc["summary"]["sample_count"], 0);
    let handler = workspace["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["source"]["byte_offset"] == 47 && h["opcode"].is_null())
        .unwrap();
    assert_eq!(handler["state"], "observed");
    assert_eq!(handler["native_wasm_sample_count"], 1);
    assert_eq!(handler["native_guest_sample_count"], 1);
    assert_eq!(handler["sample_count"], 0);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        validator.is_valid(&doc),
        "{:?}",
        validator
            .iter_errors(&doc)
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
    );
}
#[test]
#[ignore = "requires actual native C++ golden encoder"]
fn native_guest_cpp_golden() {
    golden(false);
}
#[test]
#[ignore = "requires actual native encoder and pinned public QuickJS module; authored ABI fixture, not live capture"]
fn native_guest_quickjs_cpp_golden() {
    golden(true);
}
fn golden(quickjs: bool) {
    let exe = std::env::var("REB_NATIVE_GUEST_GOLDEN").expect("native encoder path");
    let root = tempfile::tempdir().unwrap();
    let mut bytes = wasm();
    bytes[24] += 2;
    bytes[26] += 2;
    bytes.splice(32..32, [0x10, 0]);
    bytes.splice(14..14, [2, 7, 1, 1, b'h', 1, b'f', 0, 0]);
    assert_eq!(
        Module::parse(&bytes).unwrap().function_at(41).map(|f| f
            .import_calls
            .iter()
            .copied()
            .collect::<Vec<_>>()),
        Some(vec![41])
    );
    if quickjs {
        bytes = fs::read(std::env::var("REB_QUICKJS_WASM").expect("pinned public QuickJS module"))
            .unwrap();
        assert!(crate::native_guest_binding::verify(&bytes).is_some());
    }
    let mut module = artifact(root.path(), 107, "wasm", &bytes, 0, 0);
    for (k, v) in [
        ("session_id", "101"),
        ("navigation_id", "0"),
        ("frame_id", "103"),
    ] {
        module[k] = json!(v);
    }
    let mut r = recipe(&module["sha256"]);
    // The widest budget, so the last index it can claim is a sample too.
    r["sample_limit"] = json!(SAMPLE_LIMIT_MAX);
    r["function_index"] = json!(1);
    r["dispatch_module_offset"] = json!(58);
    r["pc"]["adjustment"] = json!("0");
    r["pc"]["subtract_memory_base"] = json!(true);
    r["bytecode"]["base"]["value"] = json!("256");
    r["bytecode"]["length"]["value"] = json!("4");
    r["import_call_offsets"] = json!([41]);
    if quickjs {
        r["function_index"] = json!(414);
        r["dispatch_module_offset"] = json!(0x20677);
        r["pc"]["local_index"] = json!(320);
        for (name, offset) in [("base", 20), ("length", 24)] {
            r["bytecode"][name] = json!({"kind":"memory-chain","local_index":10,"value_type":"i32","memory_index":0,"offsets":[1708,offset]});
        }
        r["import_call_offsets"] = json!([26646]);
    }
    let mut a = artifact(
        root.path(),
        108,
        "wasm_guest_adapter",
        &crate::vm::canonical(&r).unwrap(),
        107,
        104,
    );
    let mut b = artifact(
        root.path(),
        109,
        "bytecode_buffer",
        &[0, 0x42, 0, 0],
        107,
        105,
    );
    for item in [&mut a, &mut b] {
        for key in ["session_id", "navigation_id", "frame_id"] {
            item[key] = module[key].clone();
        }
    }
    for mode in [
        "default",
        "wide-identities",
        "version",
        "size",
        "reserved",
        "pc-range",
        "snapshot-limit",
        "memory-overflow",
        "last-sample",
        "sample-limit",
        "digest",
        "signed-adjustment",
        "parent",
        "truncated",
        "big-endian",
        "legacy-invocation",
        "parent-dispatch",
        "parent-dispatch-order",
        "parent-dispatch-orphan",
        "legacy-reserved",
    ] {
        let output = std::process::Command::new(&exe)
            .args([
                if quickjs {
                    "--quickjs-fixture"
                } else {
                    "--host-fixture"
                },
                "--recipe-sha",
                a["sha256"].as_str().unwrap(),
                "--case",
                mode,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "encoder {mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let events = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        let accepted = matches!(
            mode,
            "default" | "wide-identities" | "last-sample" | "legacy-invocation" | "parent-dispatch"
        );
        let rows = collect(
            root.path(),
            &module,
            &bytes,
            Module::parse(&bytes).as_mut(),
            &[a.clone(), b.clone()],
            &events,
        );
        assert_eq!(rows.count, u64::from(accepted), "{mode}");
        if !accepted {
            continue;
        }
        fs::write(
            root.path().join("manifest.jsonl"),
            [&module, &a, &b]
                .iter()
                .map(|a| format!("{}\n", serde_json::to_string(a).unwrap()))
                .collect::<String>(),
        )
        .unwrap();
        let mut all = events;
        let mut host = all[1].clone();
        host["category"] = json!("runtime");
        host["type"] = json!("api_call");
        host["sequence_number"] = json!("106");
        host["parent_event_id"] = json!("105");
        host["payload_size"] = json!(0);
        host["payload"] = json!("");
        all.push(host);
        let path = root.path().join("events.jsonl");
        fs::write(
            &path,
            all.iter()
                .map(|e| format!("{}\n", serde_json::to_string(e).unwrap()))
                .collect::<String>(),
        )
        .unwrap();
        crate::vm::store(root.path(), &path).unwrap();
        let doc: Value = serde_json::from_slice(
            &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(doc["workspaces"][0]["native_guest_sample_count"], 1);
        assert_eq!(doc["workspaces"][0]["sample_count"], 0);
        let guest = &doc["workspaces"][0]["native_guest_samples"][0];
        let sampled = all
            .iter()
            .find(|e| {
                e["type"] == "wasm_guest_dispatch"
                    && e["sequence_number"] == guest["event"]["sequence_number"]
            })
            .expect("accepted guest event");
        assert_eq!(
            guest["monotonic_time_ns"], sampled["monotonic_time_ns"],
            "guest row carries the accepted event time {mode}"
        );
        let schema: Value = serde_json::from_str(include_str!(
            "../../../../protocol/vm-opcode-workspace-v2.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert!(
            validator.is_valid(&doc),
            "{:?}",
            validator
                .iter_errors(&doc)
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        );
        let links: Value = serde_json::from_slice(
            &fs::read(root.path().join("analysis/vm-host-links-v1.json")).unwrap(),
        )
        .unwrap();
        if quickjs {
            assert_eq!(
                doc["workspaces"][0]["native_guest_samples"][0]["interpretation"],
                "verified-dataflow"
            );
            assert_eq!(
                links["workspaces"][0]["links"][0]["guest_position"]["instruction_pointer"],
                1
            );
        } else {
            assert!(
                links["workspaces"][0]["links"][0]["guest_position"].is_null(),
                "Explicit adapter does not prove guest semantics"
            );
        }
        if mode == "wide-identities"
            && let Ok(out) = std::env::var("REB_NATIVE_GUEST_WORKSPACE_OUTPUT")
        {
            fs::write(&out, serde_json::to_vec(&doc).unwrap()).unwrap();
            fs::write(
                format!("{out}.host-links.json"),
                serde_json::to_vec(&links).unwrap(),
            )
            .unwrap();
        }
        if mode == "wide-identities" && !quickjs {
            super::super::export_golden_evidence(root.path(), "REB_NATIVE_GUEST_EVIDENCE_OUTPUT");
        }
    }
}
