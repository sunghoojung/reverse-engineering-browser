//! WebAssembly dispatch-site ranking and the dispatch inventory, over
//! authored modules: every site, arm, cluster and selector is kept.
use super::*;

#[test]
fn wasm_large_table_stays_a_handler_candidate_ahead_of_an_11_arm_helper() {
    // Relationship from a static module pass: dozens of ≥100-arm tables
    // beside small helpers, no plaintext guest bytecode, no proven ISA.
    // The numbers are not a score and the bytes are not that module.
    let helper = ranked_body_with_targets(&[0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 2], 0, true);
    let large = ranked_dispatch_body(100, false);
    let indirect = vec![0x00, 0x03, 0x40, 0x41, 0x00, 0x11, 0x00, 0x00, 0x0b, 0x0b];
    let bytes = wasm_module(&[&helper, &large, &indirect], Some(&[0, 1, 0]));
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let workspace = &document["workspaces"][0];
    let inventory = &workspace["dispatch_inventory"];
    assert_eq!(inventory["candidates"][0]["arm_count"], 100);
    assert_eq!(
        inventory["candidates"][0]["evidence_class"],
        "handler-table-candidate"
    );
    let helper_site = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["arm_count"] == 11)
        .unwrap();
    assert_eq!(helper_site["evidence_class"], "cff-helper");
    assert_eq!(helper_site["classification"], "cff-helper-candidate");
    assert_ne!(
        inventory["selected_byte_offset"],
        helper_site["byte_offset"]
    );
    let indirect_site = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["kind"] == "call_indirect")
        .unwrap();
    assert_eq!(indirect_site["evidence_class"], "call-indirect-table");
    assert!(indirect_site["arm_count"].is_null());
    assert_eq!(workspace["evidence_class"], "handler-table-candidate");
    assert_ne!(workspace["evidence_class"], "guest-opcode-isa");
    assert_eq!(workspace["model"], "unknown");
    assert!(workspace.get("machine_state").is_none());
    assert_eq!(workspace["sample_count"], 0);
    assert_eq!(
        workspace["traversal"]["frontier"][0]["reason"],
        "static-module-only"
    );
    assert!(
        workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "sampler-unavailable")
    );
    let tables = workspace["handler_tables"].as_array().unwrap();
    let large_table = tables
        .iter()
        .find(|table| table["arm_count"] == 100)
        .unwrap();
    assert_eq!(large_table["evidence_class"], "handler-table-candidate");
    assert_eq!(large_table["unique_target_count"], 1);
    assert_eq!(large_table["clusters"][0]["selector_count"], 100);
    // Producers before 2.21.0 listed the first 32 selectors.
    assert_eq!(
        large_table["clusters"][0]["selectors"],
        json!((0..100).collect::<Vec<_>>())
    );
    let small_table = tables
        .iter()
        .find(|table| table["arm_count"] == 11)
        .unwrap();
    assert_eq!(small_table["evidence_class"], "cff-helper");
    assert_eq!(small_table["unique_target_count"], 3);
    assert_eq!(small_table["clusters"][0]["target"], 0);
    assert_eq!(
        small_table["clusters"][0]["selectors"],
        json!([0, 2, 4, 6, 8])
    );
    assert_eq!(
        small_table["clusters"][1]["selectors"],
        json!([1, 3, 5, 7, 9])
    );
    assert_eq!(small_table["clusters"][2]["selectors"], json!([10]));
    let element = tables
        .iter()
        .find(|table| table["kind"] == "element")
        .unwrap();
    assert_eq!(element["evidence_class"], "call-indirect-table");
    assert_eq!(element["entry_count"], 3);
    assert_eq!(element["unique_target_count"], 2);
    assert_eq!(element["clusters"][0]["target"], 0);
    assert_eq!(element["clusters"][0]["selector_count"], 2);
    assert_eq!(element["clusters"][0]["selectors"], json!([0, 2]));
    assert!(
        inventory["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|site| site["evidence_class"] != "guest-opcode-isa")
    );
    let handlers = workspace["handlers"].as_array().unwrap();
    let selected = inventory["selected_byte_offset"].as_u64().unwrap();
    assert_eq!(
        handlers
            .iter()
            .filter(|handler| handler["source"]["byte_offset"] == selected)
            .count(),
        101
    );
    assert!(
        handlers
            .iter()
            .all(|handler| handler["state"] != "observed")
    );
    assert_schema(&document);
}

#[test]
fn wasm_module_ranking_selects_large_site_not_early_helper() {
    for (arms, signals) in [(200, true), (700, false)] {
        let helper = ranked_dispatch_body(8, true);
        let large = ranked_dispatch_body(arms, signals);
        let bytes = wasm_module(&[&helper, &large], None);
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
        let result = &analysis["results"][0];
        assert_eq!(
            result["tier"],
            if signals { "likely-vm" } else { "candidate" }
        );
        let inventory = &result["frontend"]["dispatch_inventory"];
        assert_eq!(inventory["site_count"], 2);
        assert_eq!(inventory["candidates"][0]["function_index"], 1);
        assert_eq!(inventory["candidates"][0]["arm_count"], arms);
        assert_eq!(
            inventory["candidates"][0]["classification"],
            "dispatch-candidate"
        );
        // Every explicit arm in the fixture repeats label 0, plus the same
        // default. Clustering reports one Wasm target and does not demote
        // the large table to a helper or invent a guest opcode.
        assert_eq!(inventory["candidates"][0]["unique_target_count"], 1);
        assert!(inventory["candidates"][0]["element_fanout"].is_null());
        assert_eq!(inventory["candidates"][1]["arm_count"], 8);
        assert_eq!(inventory["candidates"][1]["unique_target_count"], 1);
        assert!(inventory["candidates"][1]["element_fanout"].is_null());
        assert_eq!(
            inventory["candidates"][1]["classification"],
            "cff-helper-candidate"
        );
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["dispatch_inventory"], *inventory);
        assert_eq!(
            workspace["handlers"].as_array().unwrap().len(),
            arms as usize + 1
        );
        assert_eq!(
            workspace["handlers"][0]["source"]["byte_offset"],
            inventory["selected_byte_offset"]
        );
        assert_eq!(workspace["sample_count"], 0);
        assert!(
            workspace["handlers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["state"] != "observed")
        );
        assert_schema(&document);
    }
}

#[test]
fn wasm_nested_small_table_loses_to_larger_in_loop_table() {
    // A deeper small table still has the structural signals. A later larger
    // table has fewer signals and a shallower loop. Arm scale selects the
    // larger table. No guest opcode is observed.
    let mut helper = ranked_dispatch_body(16, true);
    helper.splice(3..3, [0x03, 0x40]);
    helper.insert(helper.len() - 1, 0x0b);
    let large = ranked_dispatch_body(200, false);
    let bytes = wasm_module(&[&helper, &large], None);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
    assert_eq!(analysis["results"][0]["tier"], "candidate");
    let inventory = &document["workspaces"][0]["dispatch_inventory"];
    assert_eq!(inventory["candidates"][0]["function_index"], 1);
    assert_eq!(inventory["candidates"][0]["arm_count"], 200);
    assert_eq!(inventory["candidates"][0]["unique_target_count"], 1);
    assert!(inventory["candidates"][0]["element_fanout"].is_null());
    assert_eq!(
        inventory["candidates"][0]["classification"],
        "dispatch-candidate"
    );
    assert_eq!(inventory["candidates"][1]["arm_count"], 16);
    assert_eq!(inventory["candidates"][1]["unique_target_count"], 1);
    assert!(inventory["candidates"][1]["element_fanout"].is_null());
    assert_eq!(
        inventory["candidates"][1]["classification"],
        "cff-helper-candidate"
    );
    assert!(
        inventory["candidates"][1]["loop_depth"].as_u64().unwrap()
            > inventory["candidates"][0]["loop_depth"].as_u64().unwrap()
    );
    let handlers = document["workspaces"][0]["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 201);
    assert_eq!(
        handlers[0]["source"]["byte_offset"],
        inventory["selected_byte_offset"]
    );
    assert!(
        handlers
            .iter()
            .all(|handler| handler["state"] != "observed")
    );
    assert_eq!(document["workspaces"][0]["sample_count"], 0);
    assert_schema(&document);
}

#[test]
fn wasm_indirect_element_fanout_ranks_without_inventing_arm_count() {
    let helper = ranked_dispatch_body(8, true);
    let indirect = vec![0x00, 0x03, 0x40, 0x41, 0x00, 0x11, 0x00, 0x00, 0x0b, 0x0b];
    let large = ranked_dispatch_body(200, false);
    let mut owned = vec![helper, indirect];
    owned.extend(std::iter::repeat_n(vec![0x00, 0x0b], 38));
    owned.push(large);
    let bodies = owned.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let element = (0..40).collect::<Vec<_>>();
    let bytes = wasm_module(&bodies, Some(&element));
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
    assert_eq!(analysis["results"][0]["tier"], "candidate");
    let inventory = &document["workspaces"][0]["dispatch_inventory"];
    let sites = inventory["candidates"].as_array().unwrap();
    assert_eq!(sites.len(), 3);
    assert_eq!(sites[0]["function_index"], 40);
    assert_eq!(sites[0]["arm_count"], 200);
    assert_eq!(sites[0]["unique_target_count"], 1);
    assert!(sites[0]["element_fanout"].is_null());
    assert_eq!(sites[0]["classification"], "dispatch-candidate");
    assert_eq!(sites[1]["kind"], "call_indirect");
    assert!(sites[1]["arm_count"].is_null());
    assert!(sites[1]["unique_target_count"].is_null());
    assert_eq!(sites[1]["element_fanout"], 40);
    assert_eq!(sites[1]["loop_depth"], 1);
    assert_eq!(sites[1]["classification"], "indirect-handler-candidate");
    assert_eq!(sites[2]["arm_count"], 8);
    assert_eq!(sites[2]["unique_target_count"], 1);
    assert!(sites[2]["element_fanout"].is_null());
    assert_eq!(sites[2]["classification"], "cff-helper-candidate");
    assert_eq!(inventory["selected_byte_offset"], sites[0]["byte_offset"]);
    let handlers = document["workspaces"][0]["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 201);
    assert!(handlers.iter().all(|handler| {
        handler["notes"].as_str().unwrap().contains("unproven")
            && handler["state"] != "observed"
            && handler["sample_count"] == 0
    }));
    assert_eq!(document["workspaces"][0]["sample_count"], 0);
    assert_schema(&document);
}

#[test]
fn wasm_repeated_branch_targets_cluster_without_collapsing_arms() {
    // loop { block { block { br_table [0, 1, 0, 1] default 0 } } }
    let body = [
        0x00, 0x03, 0x40, 0x02, 0x40, 0x02, 0x40, 0x41, 0x00, 0x0e, 0x04, 0x00, 0x01, 0x00, 0x01,
        0x00, 0x0b, 0x0b, 0x0b, 0x0b,
    ];
    let bytes = wasm_module(&[&body], None);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let inventory = &document["workspaces"][0]["dispatch_inventory"];
    let site = &inventory["candidates"][0];
    assert_eq!(site["kind"], "br_table");
    assert_eq!(site["arm_count"], 4);
    assert_eq!(site["unique_target_count"], 2);
    assert!(site["element_fanout"].is_null());
    assert_eq!(site["classification"], "cff-helper-candidate");
    assert_eq!(site["loop_depth"], 1);
    let handlers = document["workspaces"][0]["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 5);
    let depths = handlers
        .iter()
        .map(|handler| handler["notes"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(depths.iter().any(|note| note.contains("label depth 0")));
    assert!(depths.iter().any(|note| note.contains("label depth 1")));
    assert!(depths.iter().all(|note| note.contains("unproven")));
    assert_eq!(document["workspaces"][0]["sample_count"], 0);
    assert_schema(&document);
}

#[test]
fn wasm_ranking_uses_ip_patterns_loop_depth_body_size_and_stable_offsets() {
    let plain = ranked_dispatch_body(200, false);
    let signaled = ranked_dispatch_body(200, true);
    let mut larger = signaled.clone();
    larger.splice(
        larger.len() - 1..larger.len() - 1,
        std::iter::repeat_n(0x01, 500),
    );
    let mut nested = signaled.clone();
    nested.splice(3..3, [0x03, 0x40]);
    nested.insert(nested.len() - 1, 0x0b);
    for (left, right, selected) in [
        (&plain, &signaled, 1),
        (&signaled, &larger, 1),
        (&larger, &nested, 1),
        (&signaled, &signaled, 0),
    ] {
        let bytes = wasm_module(&[left, right], None);
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
        assert_eq!(
            document["workspaces"][0]["dispatch_inventory"]["candidates"][0]["function_index"],
            selected
        );
        for (name, value) in [("VmAnalysis", &analysis), ("VmOpcodeWorkspace", &document)] {
            let spec: Value =
                serde_json::from_str(include_str!("../../../../../protocol/openapi.json")).unwrap();
            let schema = json!({"$ref":format!("#/components/schemas/{name}"),"components":spec["components"]});
            jsonschema::validator_for(&schema)
                .unwrap()
                .validate(value)
                .unwrap();
        }
        assert_schema(&document);
    }
}

#[test]
fn wasm_ranking_is_site_local_and_keeps_every_arm() {
    for (small, large) in [(8, 200), (2048, 4096)] {
        let mut body = ranked_dispatch_body(small, true);
        body.pop();
        body.extend([0x03, 0x40, 0x41, 0x00]);
        body.extend(br_table(large));
        body.extend([0x0b, 0x0b]);
        let bytes = wasm_module(&[&body], None);
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
        let workspace = &document["workspaces"][0];
        let inventory = &workspace["dispatch_inventory"];
        assert_eq!(inventory["site_count"], 2);
        assert_eq!(inventory["candidates"][0]["arm_count"], large);
        assert_eq!(
            workspace["handlers"][0]["source"]["byte_offset"],
            inventory["selected_byte_offset"]
        );
        // Producers before 2.21.0 kept the first 1024 arms.
        assert_eq!(
            workspace["handlers"].as_array().unwrap().len(),
            (small + large + 2) as usize
        );
        assert_schema(&document);
    }
}

#[test]
fn wasm_large_site_stress_keeps_every_arm_of_every_site() {
    // Producers before 2.21.0 kept 1024 handlers and 1024 dispatch sites;
    // the second case put the selected instruction past that site cap.
    for (sites, arms) in [(128, 64), (1100, 1)] {
        let mut body = ranked_dispatch_body(arms, true);
        body.pop();
        for _ in 1..sites {
            body.extend([0x03, 0x40, 0x41, 0x00]);
            body.extend(br_table(arms));
            body.push(0x0b);
        }
        body.extend([0x03, 0x40, 0x41, 0x00]);
        body.extend(br_table(4096));
        body.extend([0x0b, 0x0b]);
        let bytes = wasm_module(&[&body], None);
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["dispatch_inventory"]["site_count"], sites + 1);
        assert_eq!(
            workspace["dispatch_inventory"]["candidates"][0]["arm_count"],
            4096
        );
        assert_eq!(
            workspace["handlers"].as_array().unwrap().len(),
            (sites * (arms + 1) + 4097) as usize
        );
        assert_eq!(
            workspace["handlers"][0]["source"]["byte_offset"],
            workspace["dispatch_inventory"]["selected_byte_offset"]
        );
        let omissions = workspace["coverage"]["omissions"].as_array().unwrap();
        assert!(
            !omissions.iter().any(|o| {
                o["reason"] == "handler-limit" || o["reason"] == "dispatch-site-limit"
            })
        );
        assert_schema(&document);
    }
}

/// A ranked dispatch loop whose `br_table` jumps to `targets` label depths
/// through as many nested blocks as the deepest one needs.
fn nested_dispatch_body(targets: &[u32], default: u32) -> Vec<u8> {
    let depth = targets.iter().copied().max().unwrap_or(0).max(default) as usize;
    let mut body = vec![0x01, 0x01, 0x7f, 0x03, 0x40];
    body.extend([
        0x20, 0x00, 0x41, 0x01, 0x6a, 0x21, 0x00, 0x41, 0x00, 0x2d, 0x00, 0x00, 0x1a,
    ]);
    body.extend([0x02, 0x40].repeat(depth));
    body.extend([0x41, 0x00]);
    body.extend(br_table_targets(targets, default));
    body.extend([0x0b].repeat(depth + 2));
    body
}

/// More arm clusters, selectors per cluster, and handler tables than
/// producers before 2.21.0 kept (1024, 32, and 8) are kept whole, and the
/// schema and shipped viewer accept them.
#[test]
fn large_wasm_dispatch_keeps_every_cluster_selector_and_table() {
    let wide = nested_dispatch_body(&(0..1100).collect::<Vec<_>>(), 0);
    let shared = nested_dispatch_body(&[0; 100], 1);
    let small = (0..12u32)
        .map(|k| nested_dispatch_body(&(0..40 + k).map(|n| n % 3).collect::<Vec<_>>(), 0))
        .collect::<Vec<_>>();
    let mut bodies = vec![wide.as_slice(), shared.as_slice()];
    bodies.extend(small.iter().map(Vec::as_slice));
    let bytes = wasm_module(&bodies, None);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (root, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["handlers"].as_array().unwrap().len(), 1101);
    let tables = workspace["handler_tables"].as_array().unwrap();
    assert_eq!(tables.len(), 14);
    let widest = tables
        .iter()
        .map(|table| table["clusters"].as_array().unwrap().len())
        .max()
        .unwrap();
    assert_eq!(widest, 1100);
    let selectors = tables
        .iter()
        .flat_map(|table| table["clusters"].as_array().unwrap())
        .map(|cluster| cluster["selectors"].as_array().unwrap().len())
        .max()
        .unwrap();
    assert_eq!(selectors, 100);
    assert!(
        tables
            .iter()
            .all(|table| table["omitted_cluster_count"] == 0)
    );
    let omissions = workspace["coverage"]["omissions"].as_array().unwrap();
    assert!(
        !omissions
            .iter()
            .any(|row| row["reason"].as_str().unwrap().ends_with("-limit")),
        "{omissions:?}"
    );
    assert_schema(&document);
    assert_ui_accepts(root.path());
}

#[test]
fn wasm_inventory_includes_nonloop_and_indirect_sites_without_claiming_targets() {
    let selected = ranked_dispatch_body(8, true);
    let mut nonloop = vec![0x00, 0x02, 0x40, 0x41, 0x00];
    nonloop.extend(br_table(700));
    nonloop.extend([0x0b, 0x41, 0x00, 0x11, 0x00, 0x00, 0x0b]);
    let bytes = wasm_module(&[&selected, &nonloop], Some(&[0]));
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let inventory = &document["workspaces"][0]["dispatch_inventory"];
    assert_eq!(inventory["site_count"], 3);
    assert_eq!(inventory["br_table_count"], 2);
    assert_eq!(inventory["call_indirect_count"], 1);
    assert_eq!(inventory["candidates"][0]["function_index"], 0);
    let indirect = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["kind"] == "call_indirect")
        .unwrap();
    assert!(indirect["arm_count"].is_null());
    assert!(indirect["unique_target_count"].is_null());
    assert_eq!(indirect["element_fanout"], 1);
    assert_eq!(indirect["classification"], "indirect-handler-candidate");
    assert_eq!(indirect["loop_depth"], 0);
    let large = inventory["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| site["arm_count"] == 700)
        .unwrap();
    assert_eq!(large["unique_target_count"], 1);
    assert!(large["element_fanout"].is_null());
    assert_eq!(large["classification"], "dispatch-candidate");
    assert_eq!(large["loop_depth"], 0);
    assert_schema(&document);
}

#[test]
fn wasm_inventory_ranks_and_lists_every_site() {
    // Producers before 1.13.0 listed 256 of these 300 sites, counted 44
    // as omitted and marked the coverage incomplete.
    let body = ranked_dispatch_body(8, true);
    let bytes = wasm_module(&vec![body.as_slice(); 300], None);
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
    let inventory = &document["workspaces"][0]["dispatch_inventory"];
    assert_eq!(inventory["site_count"], 300);
    assert_eq!(inventory["candidates"].as_array().unwrap().len(), 300);
    assert_eq!(inventory["omitted_site_count"], 0);
    assert_eq!(inventory["candidates"][0]["function_index"], 0);
    assert_eq!(analysis["results"][0]["coverage"]["complete"], true);
    assert!(
        !document["workspaces"][0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reason"] == "dispatch-inventory-limit")
    );
    assert_schema(&document);
}
