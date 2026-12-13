//! Tests for pack validation, ranking overlays and offline workspace comparison.
use super::*;
use sha2::{Digest, Sha256};

fn fixture(name: &str) -> Value {
    read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../tools/fixtures/vm-analysis-packs/{name}")),
    )
    .unwrap()
}
fn seal(document: &mut Value) {
    document.as_object_mut().unwrap().remove("document_digest");
    document["document_digest"] = json!(vm::digest(document).unwrap());
}
fn compare_fixture(left: &Value, right: &Value) -> Value {
    compare(&fixture("pack.json"), left, "1", right, "1").unwrap()
}
fn analysis(source: &str) -> Value {
    let root = tempfile::tempdir().unwrap();
    let hash = hex::encode(Sha256::digest(source.as_bytes()));
    std::fs::create_dir(root.path().join("blobs")).unwrap();
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), source).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"javascript","url":"https://owned.test/fixture.js","mime_type":"text/javascript","byte_size":source.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(root.path().join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    let events = root.path().join("events.jsonl");
    std::fs::write(&events, "").unwrap();
    vm::store(root.path(), &events).unwrap()
}

#[test]
fn vm_pack_http_adapter_matches_cli_and_refuses_malformed_identity() {
    // The route's path: the body parses as it is read, then runs.
    let http = |bytes: &[u8], comparison| request(parse_reader(bytes)?, comparison);
    let pack = fixture("pack.json");
    let left = fixture("build-a.workspace.json");
    let right = fixture("build-b.workspace.json");
    let body =
        json!({"pack":pack,"left":left,"left_artifact":"1","right":right,"right_artifact":"1"});
    let encoded = serde_json::to_vec(&body).unwrap();
    assert_eq!(
        http(&encoded, true).unwrap(),
        compare_fixture(&left, &right)
    );
    assert!(http(&encoded, false).is_err());
    for (field, value) in [
        ("left_artifact", json!("2")),
        ("right_artifact", json!("01")),
        ("left_artifact", json!(1)),
        ("right_artifact", json!("18446744073709551616")),
    ] {
        let mut bad = body.clone();
        bad[field] = value;
        assert!(http(&serde_json::to_vec(&bad).unwrap(), true).is_err());
    }
    let mut tampered = body.clone();
    tampered["left"]["document_digest"] = json!("0".repeat(64));
    assert!(http(&serde_json::to_vec(&tampered).unwrap(), true).is_err());
    let mut extra = body.clone();
    extra["execute"] = json!(true);
    assert!(http(&serde_json::to_vec(&extra).unwrap(), true).is_err());
    assert!(http(br#"{"pack":{},"pack":{},"analysis":{}}"#, false).is_err());
    let mut oversized = body.clone();
    oversized["pack"]["rules"] =
        json!([{"rule_id":"antibot.test","weight":1,"label":"x".repeat(65537)}]);
    assert!(http(&serde_json::to_vec(&oversized).unwrap(), true).is_err());
    let generic = analysis("function owned(x) { return x + 1; }");
    let defaults: Value =
        serde_json::from_str(include_str!("../../assets/anti-bot-pack-v1.json")).unwrap();
    let apply_body = json!({"pack":defaults,"analysis":generic});
    assert_eq!(
        http(&serde_json::to_vec(&apply_body).unwrap(), false).unwrap(),
        apply(&defaults, &generic).unwrap()
    );
    let mut padded = serde_json::to_vec(&apply_body).unwrap();
    padded.resize(padded.len() + (17 << 20), b' ');
    assert_eq!(
        http(&padded, false).unwrap(),
        apply(&defaults, &generic).unwrap()
    );
}

#[test]
fn vm_pack_default_weights_reproduce_generic_scores_without_erasing_evidence() {
    let pack: Value =
        serde_json::from_str(include_str!("../../assets/anti-bot-pack-v1.json")).unwrap();
    let definitions = vm::current_rule_definitions();
    let relevance = definitions
        .iter()
        .filter(|rule| rule["family"] == "relevance")
        .collect::<Vec<_>>();
    assert_eq!(relevance.len(), pack["rules"].as_array().unwrap().len());
    for rule in &relevance {
        assert!(
            pack["rules"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["rule_id"] == rule["rule_id"]
                    && entry["weight"] == rule["weight"])
        );
    }
    for (source, expected) in [
        ("const answer = 42;", 0),
        ("navigator; canvas;", 50),
        ("navigator; canvas; webdriver; crypto; fetch;", 100),
    ] {
        let generic = analysis(source);
        let report = apply(&pack, &generic).unwrap();
        assert_eq!(report["generic_analysis"], generic);
        assert_eq!(report["rankings"][0]["anti_bot_score"], expected);
        assert_eq!(report["rankings"][0]["generic_anti_bot_score"], expected);
        assert_eq!(report["rankings"][0]["generic_weight_fallbacks"], json!([]));
        assert_eq!(report["omissions"], json!([]));
    }
    // The same additive/capped rule applies to retained runtime evidence too.
    let mut generic = analysis("canvas;");
    let prototype = generic["results"][0]["anti_bot_observations"][0].clone();
    generic["results"][0]["anti_bot_observations"] = json!(
        relevance
            .iter()
            .map(|rule| {
                let mut observation = prototype.clone();
                observation["rule_id"] = rule["rule_id"].clone();
                observation["weight"] = rule["weight"].clone();
                observation
            })
            .collect::<Vec<_>>()
    );
    generic["results"][0]["anti_bot_score"] = json!(100);
    seal(&mut generic);
    assert_eq!(
        apply(&pack, &generic).unwrap()["rankings"][0]["anti_bot_score"],
        100
    );
    let mut overlay = pack.clone();
    overlay["rules"] = json!([{"rule_id":"antibot.canvas-webgl","weight":3,"label":"관찰"}]);
    let base = analysis("navigator; canvas;");
    let report = apply(&overlay, &base).unwrap();
    assert_eq!(report["rankings"][0]["anti_bot_score"], 28);
    assert_eq!(
        report["rankings"][0]["generic_weight_fallbacks"],
        json!(["antibot.navigator-device"])
    );
    assert_eq!(report["generic_analysis"], base);
    assert_eq!(report["pack_digest"], vm::digest(&overlay).unwrap());
}

#[test]
fn vm_pack_comparison_reports_moved_unchanged_changed_and_retains_unknowns() {
    let left = fixture("build-a.workspace.json");
    let mut right = fixture("build-b.workspace.json");
    right["workspaces"][0]["handlers"][0]["effects"][0]["effect_id"] = json!("different_local_id");
    right["workspaces"][0]["handlers"][0]["effects"][0]["evidence_class"] = json!("observed");
    seal(&mut right);
    let report = compare_fixture(&left, &right);
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    for (status, opcode) in [("moved", 1), ("unchanged", 2), ("changed", 4)] {
        let row = rows.iter().find(|row| row["status"] == status).unwrap();
        assert_eq!(row["left"]["opcode"], opcode);
        assert_eq!(
            row["left"],
            left["workspaces"][0]["handlers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| h["opcode"] == opcode)
                .unwrap()
                .clone()
        );
    }
    assert_eq!(
        rows.iter().find(|row| row["status"] == "moved").unwrap()["right"]["opcode"],
        9
    );
    assert_eq!(
        rows.iter().filter(|row| row["status"] == "unknown").count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|row| row["status"] == "contradicted")
            .count(),
        2
    );
    assert_eq!(
        report["residual_unknowns"]["left"],
        left["workspaces"][0]["unknowns"]
    );
    assert_eq!(
        report["coverage"]["right"],
        right["workspaces"][0]["coverage"]
    );
    assert_eq!(report["left"]["workspace_digest"], left["document_digest"]);
    assert_eq!(
        report["left"]["source_artifact_sha256"],
        left["workspaces"][0]["source_artifact_sha256"]
    );
    assert_eq!(report["behavioral_equivalence_proven"], false);
    assert_eq!(
        report["family_binding"],
        "pack-declaration-not-authentication"
    );
    let mut unsigned = report.clone();
    unsigned.as_object_mut().unwrap().remove("document_digest");
    assert_eq!(report["document_digest"], vm::digest(&unsigned).unwrap());
}

#[test]
fn vm_pack_repeated_shapes_and_incomplete_effects_remain_unmatched() {
    let mut left = fixture("build-a.workspace.json");
    let right = fixture("build-b.workspace.json");
    let mut repeated = left["workspaces"][0]["handlers"][0].clone();
    repeated["opcode"] = json!(10);
    left["workspaces"][0]["handlers"]
        .as_array_mut()
        .unwrap()
        .push(repeated);
    left["workspaces"][0]["coverage"]["handler_count"] = json!(6);
    left["summary"]["handler_count"] = json!(6);
    seal(&mut left);
    let report = compare_fixture(&left, &right);
    assert_eq!(
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["status"] == "ambiguous")
            .count(),
        3
    );
    assert!(
        !report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["status"] == "moved")
    );
    for incomplete in [json!(null), json!(1)] {
        let mut left = fixture("build-a.workspace.json");
        left["workspaces"][0]["handlers"][0]["effects"][0]["instruction_size"] = incomplete;
        left["workspaces"][0]["handlers"][0]["effects"][0]["operand_layout"] =
            json!([{"name":"value","kind":"immediate","byte_offset":null,"byte_size":null}]);
        seal(&mut left);
        assert!(
            compare_fixture(&left, &right)["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["status"] == "unknown" && row["left"]["opcode"] == 1)
        );
    }
}

#[test]
fn vm_pack_refuses_tampered_identity_missing_families_and_wrong_versions() {
    let pack = fixture("pack.json");
    let left = fixture("build-a.workspace.json");
    let right = fixture("build-b.workspace.json");
    let mut tampered = right.clone();
    tampered["workspaces"][0]["handlers"][0]["opcode"] = json!(10);
    assert!(compare(&pack, &left, "1", &tampered, "1").is_err());
    tampered["workspaces"][0]["source_artifact_sha256"] = json!("0".repeat(64));
    seal(&mut tampered);
    assert!(compare(&pack, &left, "1", &tampered, "1").is_err());
    assert!(compare(&pack, &left, "wrong", &right, "1").is_err());
    let mut wrong_family = pack.clone();
    wrong_family["families"][1]["program_family"] = json!("other-family");
    assert!(compare(&wrong_family, &left, "1", &right, "1").is_err());
    let mut old = left.clone();
    old["contract_version"] = json!(1);
    seal(&mut old);
    assert!(compare(&pack, &old, "1", &right, "1").is_err());
    let mut duplicate = left.clone();
    duplicate["workspaces"][0]["handlers"][1]["opcode"] = json!(1);
    seal(&mut duplicate);
    assert!(compare(&pack, &duplicate, "1", &right, "1").is_err());
    let mut generic = analysis("canvas;");
    generic["results"][0]["anti_bot_score"] = json!(99);
    assert!(apply(&pack, &generic).is_err());
}

#[test]
fn vm_pack_is_strict_data_and_unicode_digest_matches_canonical_form() {
    let pack = fixture("pack.json");
    for (key, value) in [
        ("code", json!("eval('source')")),
        ("url", json!("https://example.test/decoder")),
        ("contract_version", json!(2)),
    ] {
        let mut invalid = pack.clone();
        invalid[key] = value;
        assert!(validate_pack(&invalid).is_err());
    }
    for rule in [
        json!({"rule_id":"antibot.unknown","weight":1,"label":"unknown"}),
        json!({"rule_id":"antibot.canvas-webgl","weight":1,"label":"eval(source)"}),
        json!({"rule_id":"antibot.canvas-webgl","weight":1,"label":"Canvas","function":"decode"}),
    ] {
        let mut invalid = pack.clone();
        invalid["rules"] = json!([rule]);
        assert!(validate_pack(&invalid).is_err());
    }
    let mut float = pack.clone();
    float["rules"] = json!([{"rule_id":"antibot.canvas-webgl","weight":1.0,"label":"Canvas"}]);
    assert!(validate_pack(&float).is_err());
    let mut duplicate_rule = pack.clone();
    let rule = json!({"rule_id":"antibot.canvas-webgl","weight":1,"label":"Canvas"});
    duplicate_rule["rules"] = json!([rule, rule]);
    assert!(validate_pack(&duplicate_rule).is_err());
    let mut duplicate = pack.clone();
    duplicate["families"]
        .as_array_mut()
        .unwrap()
        .push(pack["families"][0].clone());
    assert!(validate_pack(&duplicate).is_err());
    for bytes in [
        br#"{"x":1,"x":2}"#.as_slice(),
        br#"{"x":{"a":1,"\u0061":2}}"#,
        br#"{"x":1.0}"#,
        br#"{"x":1e2}"#,
        br#"{}{}"#,
    ] {
        assert!(parse(bytes).is_err());
    }
    let nested = |depth: usize| format!("{{\"x\":{}0{}}}", "[".repeat(depth), "]".repeat(depth));
    assert!(parse(nested(64).as_bytes()).is_ok());
    assert!(parse(nested(100_000).as_bytes()).is_err());
    // No size or string-length bound: 17 MiB in one string and one key.
    let long = "x".repeat(17 << 20);
    let document = parse(format!("{{\"{long}\":\"{long}\"}}").as_bytes()).unwrap();
    assert_eq!(document[long.as_str()].as_str().unwrap().len(), 17 << 20);
    let mut left = fixture("build-a.workspace.json");
    left["workspaces"][0]["handlers"][0]["label"] = json!("연구 🧪");
    seal(&mut left);
    let serialized = serde_json::to_vec(&left).unwrap();
    let reparsed = parse(&serialized).unwrap();
    assert_eq!(reparsed, left);
    assert!(
        String::from_utf8(vm::canonical(&left).unwrap())
            .unwrap()
            .contains("\\uc5f0\\uad6c \\ud83e\\uddea")
    );
    compare_fixture(&reparsed, &fixture("build-b.workspace.json"));
}
#[test]
fn vm_pack_conflicting_meanings_and_relationally_invalid_effects_never_match() {
    let original =
        fixture("build-a.workspace.json")["workspaces"][0]["handlers"][0]["effects"][0].clone();
    let mut invalid = Vec::new();
    let mut effect = original.clone();
    effect["operand_layout"] =
        json!([{"name":"a","kind":"immediate","byte_offset":1,"byte_size":1}]);
    invalid.push(effect); // Operand extends past a one-byte instruction.
    for name in ["a", "b"] {
        let mut effect = original.clone();
        effect["instruction_size"] = json!(3);
        effect["operand_layout"] = json!([
            {"name":"a","kind":"immediate","byte_offset":1,"byte_size":1},
            {"name":name,"kind":"immediate","byte_offset":if name=="a" {2} else {1},"byte_size":1}
        ]);
        invalid.push(effect); // Duplicate name or overlapping range.
    }
    let mut effect = original.clone();
    effect["flow"]["kind"] = json!("halt");
    invalid.push(effect); // Constant operation cannot declare halt flow.
    let mut effect = original.clone();
    effect["operation"] = json!("jump");
    effect["flow"] = json!({"kind":"jump","target_operand":"missing","target_offset":null});
    invalid.push(effect);
    let mut effect = original.clone();
    effect["writes"][0]["operand"] = json!("missing");
    invalid.push(effect);
    for field in ["index", "value"] {
        let mut effect = original.clone();
        effect["writes"][0][field] = json!("18446744073709551616");
        invalid.push(effect);
        let mut boundary = original.clone();
        boundary["writes"][0][field] = json!("18446744073709551615");
        assert!(consistent_effect(&boundary));
    }
    for field in ["atomic_group", "superoperator"] {
        let mut effect = original.clone();
        effect[field] = json!({"byte_offset":65535,"byte_size":2});
        invalid.push(effect);
        let mut boundary = original.clone();
        boundary[field] = json!({"byte_offset":65535,"byte_size":1});
        assert!(consistent_effect(&boundary));
    }
    for effect in invalid {
        let mut left = fixture("build-a.workspace.json");
        let mut right = fixture("build-b.workspace.json");
        for document in [&mut left, &mut right] {
            document["workspaces"][0]["handlers"][0]["effects"] = json!([effect]);
            seal(document);
        }
        let report = compare_fixture(&left, &right);
        assert!(
            report["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["status"] == "unknown" && row["left"]["opcode"] == 1)
        );
        assert!(
            !report["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["status"] == "moved")
        );
    }
    for (kind, expected) in [
        ("duplicate-id", "unknown"),
        ("conflict", "ambiguous"),
        ("equivalent", "moved"),
    ] {
        let mut second = original.clone();
        if kind != "duplicate-id" {
            second["effect_id"] = json!("other-evidence");
        }
        if kind == "conflict" {
            second["writes"][0]["value"] = json!("99");
        }
        let mut left = fixture("build-a.workspace.json");
        let mut right = fixture("build-b.workspace.json");
        for document in [&mut left, &mut right] {
            document["workspaces"][0]["handlers"][0]["effects"] = json!([original, second]);
            seal(document);
        }
        let report = compare_fixture(&left, &right);
        let row = report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["left"]["opcode"] == 1)
            .unwrap();
        assert_eq!(row["status"], expected);
        assert_eq!(row["left"], left["workspaces"][0]["handlers"][0]);
    }
}

#[test]
fn vm_pack_fixture_sources_and_summary_counts_are_checked() {
    let left = fixture("build-a.workspace.json");
    let right = fixture("build-b.workspace.json");
    for (document, source) in [
        (
            &left,
            include_str!("../../../../tools/fixtures/vm-analysis-packs/build-a.js"),
        ),
        (
            &right,
            include_str!("../../../../tools/fixtures/vm-analysis-packs/build-b.js"),
        ),
    ] {
        assert_eq!(
            document["workspaces"][0]["source_artifact_sha256"],
            hex::encode(Sha256::digest(source.as_bytes()))
        );
    }
    for field in [
        "workspace_count",
        "handler_count",
        "snapshot_count",
        "sample_count",
        "unknown_count",
    ] {
        let mut bad = left.clone();
        bad["summary"][field] = json!(999);
        seal(&mut bad);
        assert!(compare(&fixture("pack.json"), &bad, "1", &right, "1").is_err());
    }
    let report = compare_fixture(&left, &right);
    for (side, document) in [("left", left), ("right", right)] {
        for original in document["workspaces"][0]["handlers"].as_array().unwrap() {
            assert_eq!(
                report["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|row| &row[side] == original)
                    .count(),
                1
            );
        }
    }
}
#[test]
fn vm_pack_preserves_analyzer_wasm_selectors_at_distinct_sites_without_alignment() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../../tools/fixtures/vm-dynamic-debug/wasm-dispatch.json"
    ))
    .unwrap();
    let bytes = hex::decode(fixtures["two_br_tables"].as_str().unwrap()).unwrap();
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let root = tempfile::tempdir().unwrap();
    let hash = hex::encode(Sha256::digest(&bytes));
    std::fs::create_dir(root.path().join("blobs")).unwrap();
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let artifact = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","execution_context_id":"1","capture_origin":"webassembly_compile","kind":"wasm","url":"fixture://two-br-tables","mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(root.path().join("manifest.jsonl"), format!("{artifact}\n")).unwrap();
    let events = root.path().join("events.jsonl");
    std::fs::write(&events, "").unwrap();
    let analysis = vm::store(root.path(), &events).unwrap();
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    let mut document = read(&root.path().join("analysis/vm-opcode-workspace-v2.json")).unwrap();
    let pack = json!({"contract_version":1,"document_kind":"vm-analysis-pack","pack_id":"owned-wasm","version":"1.0.0","rules":[],"families":[{"source_artifact_sha256":hash,"program_family":"owned-wasm"}]});
    let handlers = document["workspaces"][0]["handlers"].as_array().unwrap();
    assert_eq!(handlers.len(), 6);
    assert_eq!(handlers[0]["opcode"], handlers[3]["opcode"]);
    assert_ne!(handlers[0]["source"], handlers[3]["source"]);
    for annotate in [false, true] {
        if annotate {
            // An effect declaration alone is not a WASM guest-selector binding.
            document["workspaces"][0]["handlers"][0]["effects"] = fixture("build-a.workspace.json")
                ["workspaces"][0]["handlers"][0]["effects"]
                .clone();
            seal(&mut document);
        }
        let report = compare(&pack, &document, "1", &document, "1").unwrap();
        let rows = report["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 12);
        assert!(rows.iter().all(|row| row["status"] == "unknown"
            && row["match_basis"] == "wasm-guest-binding-unavailable"));
        for side in ["left", "right"] {
            for original in document["workspaces"][0]["handlers"].as_array().unwrap() {
                assert_eq!(rows.iter().filter(|row| &row[side] == original).count(), 1);
            }
        }
    }
    let duplicate = document["workspaces"][0]["handlers"][0].clone();
    document["workspaces"][0]["handlers"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    document["workspaces"][0]["coverage"]["handler_count"] = json!(7);
    document["summary"]["handler_count"] = json!(7);
    seal(&mut document);
    assert!(compare(&pack, &document, "1", &document, "1").is_err());
}
