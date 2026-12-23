//! WebAssembly workspaces built from fixture modules: native observations,
//! dispatch samples, captured module previews, related dispatch sites and
//! linked snapshots.
use super::*;

#[test]
fn native_wasm_observations_bind_only_exact_sites_and_default() {
    let bytes = wasm_fixture("two_br_tables");
    for selector in [0, 2, u32::MAX] {
        let event = native_wasm::tests::event(selector);
        let (_, _, document) = analyze_artifact(&bytes, "wasm", &[event.clone(), event]);
        assert_schema(&document);
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["sample_count"], 0);
        assert_eq!(workspace["native_wasm_observation_count"], 1);
        assert_eq!(workspace["samples"], json!([]));
        let observed = workspace["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["state"] == "observed")
            .collect::<Vec<_>>();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0]["source"]["byte_offset"], 47);
        assert_eq!(observed[0]["native_wasm_sample_count"], 1);
        assert_ne!(workspace["evidence_class"], "guest-opcode-isa");
    }
    let mut conflict = native_wasm::tests::event(1);
    conflict["flags"] = json!(1);
    let (_, _, document) =
        analyze_artifact(&bytes, "wasm", &[native_wasm::tests::event(0), conflict]);
    assert_eq!(
        document["workspaces"][0]["native_wasm_observation_count"],
        0
    );
}

#[test]
fn native_wasm_observation_requires_digest_verified_artifact() {
    let bytes = wasm_fixture("br_table");
    let (root, _, document) = analyze_artifact(&bytes, "wasm", &[native_wasm::tests::event(0)]);
    let hash = document["workspaces"][0]["source_artifact_sha256"]
        .as_str()
        .unwrap();
    let mut corrupted = bytes;
    corrupted[47] = 0x01;
    fs::write(root.path().join(format!("blobs/{hash}.bin")), corrupted).unwrap();
    crate::vm::store(root.path(), &root.path().join("events.jsonl")).unwrap();
    let rebuilt: Value = serde_json::from_slice(
        &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(rebuilt["workspaces"], json!([]));
}

#[test]
fn wasm_dispatch_workspaces_preserve_inferred_and_unknown_arms() {
    for name in ["br_table", "call_indirect"] {
        let bytes = wasm_fixture(name);
        // Validation and analysis are inert; no WebAssembly instance is created.
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
        assert_eq!(analysis["results"][0]["tier"], "likely-vm");
        assert_eq!(document["summary"]["workspace_count"], 1);
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["runtime"], "webassembly");
        assert_eq!(workspace["model"], "unknown");
        let handlers = workspace["handlers"].as_array().unwrap();
        assert_eq!(handlers.len(), if name == "br_table" { 3 } else { 1 });
        let unknown = handlers.last().unwrap();
        assert!(unknown["opcode"].is_null());
        assert_eq!(unknown["state"], "unknown");
        assert!(unknown.get("handler_index").is_none());
        assert_eq!(unknown["sample_count"], 0);
        for handler in handlers {
            let offset = handler["source"]["byte_offset"].as_u64().unwrap() as usize;
            assert_eq!(bytes[offset], if name == "br_table" { 0x0e } else { 0x11 });
        }
        if name == "br_table" {
            assert_eq!(handlers[0]["opcode"], 0);
            assert_eq!(handlers[1]["opcode"], 1);
            assert_eq!(handlers[0]["state"], "inferred");
            let snapshot = &workspace["captured_module_preview"];
            assert!(snapshot.get("origin").is_none());
            assert!(snapshot.get("sha256").is_none());
            assert_eq!(
                snapshot["artifact_id"],
                workspace["interpreter_artifact_id"]
            );
            assert!(
                handlers
                    .iter()
                    .all(|handler| handler["source"] == handlers[0]["source"])
            );
            let offset = handlers[0]["source"]["byte_offset"].as_u64().unwrap() as usize;
            let size = handlers[0]["source"]["byte_size"].as_u64().unwrap() as usize;
            let instruction = &bytes[offset..offset + size];
            assert_eq!(instruction[0], 0x0e);
            assert_eq!(snapshot["byte_offset"], offset);
            assert!(offset > 0);
            assert_eq!(snapshot["preview_hex"], hex::encode(instruction));
            assert_eq!(snapshot["truncated"], false);
            assert_eq!(snapshot["byte_count"], instruction.len());
        }
        assert_eq!(workspace["snapshots"], json!([]));
        assert!(workspace.get("bytecode_artifact_id").is_none());
        assert_eq!(workspace["coverage"]["retained_snapshot_bytes"], 0);
        assert_eq!(workspace["coverage"]["characterized_bytes"], 0);
        assert_eq!(workspace["sample_count"], 0);
        assert_eq!(workspace["traversal"]["entry_offsets"], json!([]));
        assert_eq!(workspace["traversal"]["instructions"], json!([]));
        assert_eq!(workspace["traversal"]["edges"], json!([]));
        assert_eq!(
            workspace["traversal"]["frontier"],
            json!([{
                "artifact_id": null, "byte_offset": null, "reason": "static-module-only"
            }])
        );
        let static_walk = workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|omission| omission["reason"] == "static-module-dispatch")
            .expect("static module walk");
        assert_eq!(
            static_walk["detail"],
            "Static module walk kept 1 dispatch site across 1 function. Guest-byte traversal has no runtime snapshot and does not infer a guest PC."
        );
        assert!(
            workspace["coverage"]["omissions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|omission| omission["reason"] != "reachable-frontier")
        );
        assert_eq!(document["summary"]["snapshot_count"], 0);
        assert_eq!(workspace["coverage"]["complete"], false);
        assert!(
            workspace["coverage"]["omissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|omission| omission["reason"] == "sampler-unavailable")
        );
        let module_bytes = workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|omission| omission["reason"] == "runtime-snapshot-unavailable")
            .collect::<Vec<_>>();
        assert_eq!(module_bytes.len(), 1);
        assert_eq!(
            module_bytes[0]["detail"],
            "No runtime snapshot was retained for this captured module. The handler list comes from the module bytes, not an allocating script."
        );
        assert!(document["summary"]["empty_reason"].is_null());
        assert_schema(&document);
    }
    let (_, analysis, document) = analyze_artifact(&wasm_fixture("non_vm"), "wasm", &[]);
    assert_eq!(analysis["summary"]["likely_vm_count"], 0);
    assert_eq!(document["summary"]["workspace_count"], 0);
    assert_eq!(document["summary"]["empty_reason"], "no-interpreter-found");
    assert_schema(&document);
}

#[test]
fn wasm_workspace_keeps_dispatch_samples_for_its_module() {
    let bytes = wasm_fixture("br_table");
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[event(0)]);
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["runtime"], "webassembly");
    assert_eq!(workspace["sample_count"], 1);
    assert_eq!(workspace["samples"][0]["opcode"], 0);
    assert_eq!(workspace["samples"][0]["interpreter_artifact_id"], "1");
    assert_eq!(
        workspace["samples"][0]["instruction_pointer_units"],
        "unknown"
    );
    assert!(
        workspace["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|handler| handler["opcode"] == 0 && handler["state"] == "observed")
    );
    assert!(
        workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|omission| omission["reason"] != "sampler-unavailable")
    );
    assert_eq!(workspace["coverage"]["complete"], false);
    assert_schema(&document);
}

#[test]
fn captured_module_preview_coexists_without_retargeting_runtime_snapshot() {
    let bytes = wasm_fixture("br_table");
    let (_, _, document) = analyze_artifact_with_snapshot(&bytes, "wasm", &[], Some(&[0xaa, 0xbb]));
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["captured_module_preview"]["artifact_id"], "1");
    assert_eq!(workspace["snapshots"].as_array().unwrap().len(), 1);
    assert_eq!(workspace["snapshots"][0]["artifact_id"], "2");
    assert_eq!(workspace["snapshots"][0]["origin"], "runtime-typed-array");
    assert_eq!(workspace["snapshots"][0]["preview_hex"], "aabb");
    assert_eq!(workspace["bytecode_artifact_id"], "2");
    assert_eq!(workspace["coverage"]["retained_snapshot_bytes"], 2);
    assert_eq!(document["summary"]["snapshot_count"], 1);
    assert_schema(&document);
}

#[test]
fn captured_module_preview_preserves_offsets_and_bounds_without_runtime_identity() {
    let artifact = json!({"artifact_id":"5"});
    let bytes = (0..5000)
        .map(|index| (index % 256) as u8)
        .collect::<Vec<_>>();
    let handler = |offset, size| json!({"source":{"byte_offset":offset,"byte_size":size}});
    let handlers = [handler(20, 3), handler(10, 3)];
    let preview = captured_module_preview(&artifact, &bytes, &handlers).unwrap();
    assert_eq!(preview["byte_offset"], 10);
    assert_eq!(preview["byte_count"], 3);
    assert_eq!(preview["preview_hex"], hex::encode(&bytes[10..13]));
    assert_eq!(preview["truncated"], false);
    // Producers before 2.21.0 kept the first 4096 bytes and set truncated.
    let preview = captured_module_preview(&artifact, &bytes, &[handler(20, 4500)]).unwrap();
    assert_eq!(preview["byte_offset"], 20);
    assert_eq!(preview["byte_count"], 4500);
    assert_eq!(preview["preview_hex"], hex::encode(&bytes[20..4520]));
    assert_eq!(preview["truncated"], false);
    assert!(captured_module_preview(&artifact, &bytes, &[handler(5000, 1)]).is_none());
    assert!(captured_module_preview(&artifact, &bytes, &[handler(0, 0)]).is_none());
    assert!(captured_module_preview(&artifact, &bytes, &[]).is_none());
}

#[test]
fn wasm_selectors_are_scoped_to_each_dispatch_site() {
    let bytes = wasm_fixture("two_br_tables");
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let handlers = document["workspaces"][0]["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 6);
    assert_eq!(handlers[0]["opcode"], 0);
    assert_eq!(handlers[3]["opcode"], 0);
    assert_ne!(handlers[0]["source"], handlers[3]["source"]);
    assert_schema(&document);
}

/// A complete recording takes no samples, so a workspace with none says the
/// recording has the branches, and never that the browser lacks a sampler.
#[test]
fn a_complete_recording_workspace_says_its_samples_were_left_to_the_recording() {
    let selected = [
        0x01, 0x01, 0x7f, 0x03, 0x40, 0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d,
        0x00, 0x00, 0x1a, 0x10, 0x00, 0x41, 0x00,
    ]
    .into_iter()
    .chain(br_table(2))
    .chain([0x0b, 0x0b])
    .collect::<Vec<_>>();
    let bytes = wasm_module(&[&selected], None);
    let (root, _, sampled) = analyze_artifact(&bytes, "wasm", &[]);
    let detail = |document: &Value| {
        document["workspaces"][0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|omission| omission["reason"] == "sampler-unavailable")
            .unwrap()["detail"]
            .clone()
    };
    let missing = detail(&sampled);
    let missing = missing.as_str().unwrap();
    assert!(
        missing.contains("start a session with Wasm dispatch sampling on"),
        "{missing}"
    );
    for (complete, dispatch, left) in [
        (true, false, true),
        (true, true, false),
        (false, false, false),
    ] {
        fs::write(
            root.path().join("capture-configuration-v1.json"),
            json!({"complete_recording": complete,
                "captures": {"wasm_dispatch": dispatch, "wasm_call_indirect": false}})
            .to_string(),
        )
        .unwrap();
        crate::vm::store(root.path(), &root.path().join("events.jsonl")).unwrap();
        let document: Value = serde_json::from_slice(
            &fs::read(root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            detail(&document) == crate::session_completeness::files::SAMPLES_LEFT_TO_RECORDING,
            left,
            "complete {complete}, dispatch {dispatch}"
        );
    }
}

#[test]
fn wasm_related_br_tables_join_the_workspace_and_unrelated_ones_stay_out() {
    // f0 is the ranked interpreter: loop, advancing local, memory read, call.
    let selected = [
        0x01, 0x01, 0x7f, 0x03, 0x40, 0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d,
        0x00, 0x00, 0x1a, 0x10, 0x01, 0x41, 0x00,
    ]
    .into_iter()
    .chain(br_table(2))
    .chain([0x0b, 0x0b])
    .collect::<Vec<_>>();
    // f1 has no dispatch site. It only reaches f2.
    let wrapper = vec![0x00, 0x10, 0x02, 0x0b];
    let related = [0x00, 0x03, 0x40, 0x41, 0x00]
        .into_iter()
        .chain(br_table(4))
        .chain([0x0b, 0x0b])
        .collect::<Vec<_>>();
    let unrelated = [0x00, 0x03, 0x40, 0x41, 0x00]
        .into_iter()
        .chain(br_table(2))
        .chain([0x0b, 0x0b])
        .collect::<Vec<_>>();
    let bytes = wasm_module(&[&selected, &wrapper, &related, &unrelated], None);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    let workspace = &document["workspaces"][0];
    let handlers = workspace["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 8);
    let sources = handlers
        .iter()
        .map(|handler| {
            (
                handler["source"]["byte_offset"].as_u64().unwrap(),
                handler["source"]["byte_size"].as_u64().unwrap(),
            )
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(sources.len(), 2);
    for (offset, _) in &sources {
        assert_eq!(bytes[*offset as usize], 0x0e);
    }
    assert!(
        handlers
            .iter()
            .filter(|handler| handler["label"]
                .as_str()
                .unwrap()
                .starts_with("br_table selector"))
            .count()
            >= 2
    );
    assert!(
        handlers
            .iter()
            .any(|handler| handler["label"] == "br_table f2 selector 0")
    );
    assert!(
        handlers
            .iter()
            .any(|handler| handler["label"] == "br_table f2 selector 3")
    );
    assert!(handlers.iter().all(|handler| {
        handler["notes"].as_str().unwrap().contains("unproven")
            && handler["state"] != "observed"
            && handler["sample_count"] == 0
            && handler["effects"] == json!([])
    }));
    assert!(
        handlers
            .iter()
            .any(|handler| handler["opcode"].is_null() && handler["state"] == "unknown")
    );
    let preview = &workspace["captured_module_preview"];
    let related_source = handlers
        .iter()
        .find(|handler| handler["label"] == "br_table f2 selector 0")
        .unwrap()["source"]
        .clone();
    assert_eq!(preview["artifact_id"], workspace["interpreter_artifact_id"]);
    assert_eq!(preview["byte_offset"], related_source["byte_offset"]);
    assert_eq!(preview["byte_count"], related_source["byte_size"]);
    assert!(preview.get("origin").is_none());
    assert!(preview.get("sha256").is_none());
    let start = preview["byte_offset"].as_u64().unwrap() as usize;
    let size = preview["byte_count"].as_u64().unwrap() as usize;
    assert_eq!(
        preview["preview_hex"],
        hex::encode(&bytes[start..start + size])
    );
    assert_eq!(preview["truncated"], false);
    assert_eq!(workspace["snapshots"], json!([]));
    assert_eq!(workspace["coverage"]["characterized_bytes"], 0);
    assert_eq!(workspace["coverage"]["retained_snapshot_bytes"], 0);
    assert_eq!(workspace["sample_count"], 0);
    assert!(workspace.get("bytecode_artifact_id").is_none());
    let reasons = workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|omission| omission["reason"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(reasons.contains(&"sampler-unavailable"));
    assert!(reasons.contains(&"runtime-snapshot-unavailable"));
    assert!(reasons.contains(&"snapshot-bytes-unavailable"));
    assert!(reasons.contains(&"static-module-dispatch"));
    assert!(reasons.contains(&"dispatch-neighborhood"));
    assert!(!reasons.contains(&"reachable-frontier"));
    assert_eq!(
        workspace["traversal"]["frontier"][0]["reason"],
        "static-module-only"
    );
    assert!(workspace["traversal"]["frontier"][0]["byte_offset"].is_null());
    let static_walk = workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|omission| omission["reason"] == "static-module-dispatch")
        .unwrap();
    assert_eq!(
        static_walk["detail"],
        "Static module walk kept 2 dispatch sites across 2 functions. Guest-byte traversal has no runtime snapshot and does not infer a guest PC."
    );
    let neighborhood = workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|omission| omission["reason"] == "dispatch-neighborhood")
        .unwrap();
    assert!(
        neighborhood["detail"]
            .as_str()
            .unwrap()
            .starts_with("1 in-loop")
    );
    assert!(neighborhood["detail"].as_str().unwrap().len() <= 240);
    assert_schema(&document);
}

#[test]
fn wasm_call_indirect_table_functions_contribute_br_tables() {
    let selected = [
        0x01, 0x01, 0x7f, 0x03, 0x40, 0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d,
        0x00, 0x00, 0x1a, 0x41, 0x00, 0x11, 0x00, 0x00, 0x0b, 0x0b,
    ];
    let related = [0x00, 0x03, 0x40, 0x41, 0x00]
        .into_iter()
        .chain(br_table(3))
        .chain([0x0b, 0x0b])
        .collect::<Vec<_>>();
    let unrelated = [0x00, 0x03, 0x40, 0x41, 0x00]
        .into_iter()
        .chain(br_table(2))
        .chain([0x0b, 0x0b])
        .collect::<Vec<_>>();
    let bytes = wasm_module(&[&selected, &related, &unrelated], Some(&[1]));
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    let workspace = &document["workspaces"][0];
    let handlers = workspace["handlers"].as_array().unwrap();
    assert!(
        handlers
            .iter()
            .any(|handler| handler["label"] == "call_indirect target"
                && handler["opcode"].is_null()
                && handler["state"] == "unknown")
    );
    assert!(
        handlers
            .iter()
            .any(|handler| handler["label"] == "br_table f1 selector 0"
                && handler["state"] == "inferred"
                && handler["opcode"] == 0)
    );
    assert!(
        handlers
            .iter()
            .any(|handler| handler["label"] == "br_table f1 selector 2")
    );
    assert!(
        !handlers
            .iter()
            .any(|handler| handler["label"].as_str().unwrap().contains("f2"))
    );
    let cited = handlers
        .iter()
        .map(|handler| handler["source"]["byte_offset"].as_u64().unwrap() as usize)
        .collect::<BTreeSet<_>>();
    assert!(
        cited
            .iter()
            .all(|offset| bytes[*offset] == 0x0e || bytes[*offset] == 0x11)
    );
    assert_eq!(workspace["coverage"]["characterized_bytes"], 0);
    assert_eq!(workspace["sample_count"], 0);
    assert_eq!(
        workspace["traversal"]["frontier"][0]["reason"],
        "static-module-only"
    );
    assert_schema(&document);
}

#[test]
fn repeated_wasm_selectors_do_not_absorb_one_dispatch_sample() {
    let bytes = wasm_fixture("two_br_tables");
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[event(0)]);
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["sample_count"], 1);
    assert_eq!(workspace["samples"][0]["opcode"], 0);
    assert_ne!(workspace["evidence_class"], "guest-opcode-isa");
    assert!(
        workspace["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|handler| { handler["state"] != "observed" && handler["sample_count"] == 0 })
    );
    assert!(
        workspace["unknowns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|unknown| unknown
                .as_str()
                .unwrap()
                .contains("more than one static dispatch site"))
    );
    assert!(
        workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|omission| omission["reason"] != "sampler-unavailable")
    );
    assert_eq!(workspace["coverage"]["characterized_bytes"], 0);
    assert_schema(&document);
}

#[test]
fn wasm_handlers_keep_every_arm_and_selected_function_boundary() {
    let mut bytes = wasm_fixture("br_table");
    let code = bytes.iter().position(|byte| *byte == 0x0a).unwrap();
    let body_start = code + 4;
    let dispatch = bytes[body_start..]
        .iter()
        .position(|byte| *byte == 0x0e)
        .unwrap()
        + body_start;
    let mut body = bytes[body_start..dispatch].to_vec();
    // 1025 targets, all loop label 0, followed by default label 0.
    body.extend_from_slice(&[0x0e, 0x81, 0x08]);
    body.extend(std::iter::repeat_n(0, 1026));
    body.extend_from_slice(&[0x0b, 0x0b]);
    fn leb(mut value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            bytes.push(byte | if value > 0 { 0x80 } else { 0 });
            if value == 0 {
                return bytes;
            }
        }
    }
    let mut section = vec![1];
    section.extend(leb(body.len()));
    section.extend(body);
    bytes.truncate(code + 1);
    bytes.extend(leb(section.len()));
    bytes.extend(section);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let workspace = &document["workspaces"][0];
    // 1025 targets and the default; producers before 2.21.0 kept 1024.
    assert_eq!(workspace["handlers"].as_array().unwrap().len(), 1026);
    assert!(
        !workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "handler-limit")
    );
    assert_schema(&document);

    // A detector-selected body must match the exact module coordinates.
    let result = json!({"observations":[{"rule_id":"wasm.dispatch-loop",
        "coordinate":{"function_body_offset":0,"function_body_size":1}}]});
    assert!(wasm::handlers(&bytes, &result).is_none());
}

#[test]
fn wasm_and_javascript_list_every_linked_snapshot() {
    let bytes = wasm_fixture("br_table");
    let (root, analysis, _) = analyze_artifact(&bytes, "wasm", &[]);
    let interpreter: Value =
        serde_json::from_str(&fs::read_to_string(root.path().join("manifest.jsonl")).unwrap())
            .unwrap();
    let hash = hex::encode(Sha256::digest([1u8]));
    fs::write(root.path().join(format!("blobs/{hash}.bin")), [1u8]).unwrap();
    let snapshots = (0..17)
        .map(|index| {
            json!({
                "artifact_id": (index + 2).to_string(), "parent_artifact_id":"1",
                "session_id":"1", "navigation_id":"1", "frame_id":"1", "sensitive":false,
                "sha256":hash, "byte_size":1, "content_path":format!("blobs/{hash}.bin")
            })
        })
        .collect::<Vec<_>>();
    let workspace = workspace(
        root.path(),
        &interpreter,
        &bytes,
        Analysis {
            result: &analysis["results"][0],
            roles: vm::dispatch_roles(analysis["results"][0]["runtime"].as_str().unwrap(), &bytes)
                .as_ref(),
        },
        &snapshots,
        &[],
        Losses::default(),
    )
    .unwrap();
    // Producers before 2.21.0 listed 16 and named the rest `snapshot-limit`.
    assert_eq!(workspace["snapshots"].as_array().unwrap().len(), 17);
    assert!(
        !workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "snapshot-limit")
    );
}
