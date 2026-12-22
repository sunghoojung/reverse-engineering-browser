//! Tests for the dispatch-shape classification the analysis records: the
//! checked-in fixtures, the classification contract, and trace and site-order
//! invariants for JavaScript and Wasm.
use super::artifact::analyze;
use super::*;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/dispatch-shapes")
}

fn sources() -> Vec<PathBuf> {
    let mut sources = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wat"))
        .collect::<Vec<_>>();
    sources.sort();
    assert!(sources.len() >= 5, "dispatch shape WAT sources are missing");
    sources
}

fn classify(name: &str) -> Value {
    let bytes = std::fs::read(fixtures().join(name)).unwrap();
    let kind = if name.ends_with(".js") {
        "javascript"
    } else {
        "wasm"
    };
    let artifact = json!({
        "artifact_id": "7", "sha256": hex::encode(Sha256::digest(&bytes)), "kind": kind,
        "session_id": "1", "navigation_id": "1", "frame_id": "1", "url": name,
    });
    analyze(&artifact, &bytes, &[])
}

/// The checked-in binaries are exactly what the pinned assembler builds
/// from the checked-in sources. Run `make dispatch-shape-fixtures` after
/// editing a `.wat`.
#[test]
fn dispatch_shape_wasm_fixtures_match_their_wat_sources() {
    for source in sources() {
        let built = wat::parse_file(&source).unwrap();
        wasmparser::Validator::new().validate_all(&built).unwrap();
        let binary = source.with_extension("wasm");
        let checked_in = std::fs::read(&binary).unwrap_or_else(|_| {
            panic!(
                "{} is missing; run make dispatch-shape-fixtures",
                binary.display()
            )
        });
        assert!(
            built == checked_in,
            "{} drifted from its source; run make dispatch-shape-fixtures",
            binary.display()
        );
    }
}

#[test]
#[ignore = "writes fixtures; run through make dispatch-shape-fixtures"]
fn write_dispatch_shape_fixtures() {
    for source in sources() {
        let built = wat::parse_file(&source).unwrap();
        std::fs::write(source.with_extension("wasm"), built).unwrap();
    }
}

#[test]
fn dispatch_shape_fixtures_classify_as_expected() {
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(fixtures().join("expected.json")).unwrap())
            .unwrap();
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-dispatch-classification-v1.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let analysis_schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    let result_validator = jsonschema::validator_for(
        &json!({"$ref":"#/$defs/result","$defs":analysis_schema["$defs"]}),
    )
    .unwrap();
    let mut mismatches = Vec::new();
    for fixture in expected["fixtures"].as_array().unwrap() {
        let name = fixture["artifact"].as_str().unwrap();
        let result = classify(name);
        result_validator.validate(&result).unwrap();
        let classification = &result["frontend"]["dispatch_classification"];
        validator.validate(classification).unwrap();
        let sites = classification["sites"].as_array().unwrap();
        let wanted = fixture["sites"].as_array().unwrap();
        // Every fixture mismatch is reported, not only the first.
        let mut failed =
            sites.len() != wanted.len() || classification["site_count"] != wanted.len();
        for (site, want) in sites.iter().zip(wanted) {
            for (key, value) in want.as_object().unwrap() {
                let actual = match key.as_str() {
                    "function_index" | "line" => &site["location"][key],
                    "through_helper" => &site["selector"][key],
                    _ => &site[key],
                };
                failed |= actual != value;
            }
            assert_eq!(site["confidence"], "structural");
            assert_eq!(site["artifact_id"], "7");
            assert!(!site["selector"]["expression"].as_str().unwrap().is_empty());
        }
        if failed {
            let summary = sites
                .iter()
                .map(|site| {
                    format!(
                        "{} {} {}/{}/{} {}",
                        site["location"]["function_index"],
                        site["instruction"],
                        site["dispatch_kind"],
                        site["selector_source"],
                        site["repeats"],
                        site["role"]
                    )
                })
                .collect::<Vec<_>>();
            mismatches.push(format!("{name}: {summary:?}"));
        }
        // Classification never raises the structural tier.
        let observations = result["observations"].as_array().unwrap();
        let rules = observations
            .iter()
            .map(|o| o["rule_id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            result["finding_id"],
            finding(result["artifact_sha256"].as_str().unwrap(), &rules)
        );
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The native JavaScript dispatch probe anchors a switch at its keyword
/// and an indexed call at the `[` of its callee's computed member, found
/// from the AST. An aliased call is anchored at the read its temporary holds.
/// Optional chains have none.
#[test]
fn javascript_sites_record_the_native_probe_anchor() {
    let source = "\u{feff}// \u{3a9}\u{1d535}\nfunction run(c,t,s){var p=0;while(p<c.length){switch(c[p++]){case 0:(t) /* [ */ [c[p++]](s);t[c[p++]].call(null,s);t[c[p++]]?.(s);t?.[c[p++]](s);const h=t[c[p++]];h(s);break;}}}";
    let classification = javascript_classification(source);
    let sites = classification["sites"].as_array().unwrap();
    let anchors = sites
        .iter()
        .map(|site| {
            (
                site["instruction"].as_str().unwrap(),
                site["location"]["byte_offset"].as_u64().unwrap() as usize,
                site["location"]["anchor_offset"]
                    .as_u64()
                    .map(|v| v as usize),
            )
        })
        .collect::<Vec<_>>();
    let find = |needle: &str| source.find(needle).unwrap();
    let expected = [
        ("switch", find("switch"), Some(find("switch"))),
        ("indexed call", find("(t)"), Some(find("[c[p++]](s);t["))),
        (
            "indexed call",
            find("t[c[p++]].call"),
            Some(find("t[c[p++]].call") + 1),
        ),
        ("indexed call", find("t[c[p++]]?.("), None),
        ("indexed call", find("t?.["), None),
        (
            "aliased call",
            find("h(s)"),
            Some(find("h=t[c[p++]]") + "h=t".len()),
        ),
    ];
    for want in expected {
        assert!(anchors.contains(&want), "{want:?} not in {anchors:?}");
    }
    // Anchors are artifact bytes: the mark and multibyte comment precede them.
    assert!(anchors.iter().all(|(_, offset, _)| *offset > 10));
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-dispatch-classification-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&classification)
        .unwrap();
}

/// Every embedded copy of the classification contract matches the
/// standalone versioned schema after reference rewriting. The OpenAPI copies
/// may add content marks, which the standalone schemas never carry.
#[test]
fn dispatch_classification_contract_copies_match_the_standalone_schema() {
    let standalone: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-dispatch-classification-v1.schema.json"
    ))
    .unwrap();
    assert_eq!(
        standalone["properties"]["omissions"]["items"]["properties"]["reason"]["enum"],
        json!(dispatch_shape::OMISSION_REASONS)
    );
    let copy = |prefix: &str| {
        let mut body = standalone.clone();
        for key in ["$schema", "$id", "title", "$defs"] {
            body.as_object_mut().unwrap().remove(key);
        }
        let text = serde_json::to_string(&body).unwrap().replace(
            "\"#/$defs/site\"",
            &format!("\"{prefix}/dispatchClassificationSite\""),
        );
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let analysis: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    let workspace: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-opcode-workspace-v2.schema.json"
    ))
    .unwrap();
    let openapi: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    let openapi = crate::validation::without_content_marks(&openapi["components"]["schemas"]);
    for (defs, prefix) in [
        (&analysis["$defs"], "#/$defs".to_owned()),
        (&workspace["$defs"], "#/$defs".to_owned()),
        (
            &openapi["VmAnalysis"]["$defs"],
            "#/components/schemas/VmAnalysis/$defs".to_owned(),
        ),
        (
            &openapi["VmOpcodeWorkspace"]["$defs"],
            "#/components/schemas/VmOpcodeWorkspace/$defs".to_owned(),
        ),
    ] {
        assert_eq!(defs["dispatchClassification"], copy(&prefix), "{prefix}");
        assert_eq!(
            defs["dispatchClassificationSite"], standalone["$defs"]["site"],
            "{prefix}"
        );
    }
}

/// A loop that reloads a state field and writes constants back is a
/// state machine. Only a slot stored back as `slot + n` is an advancing
/// program position.
#[test]
fn field_state_machine_loops_are_not_interpreter_candidates() {
    let bytes = wat::parse_str(
        r#"(module
              (memory 1)
              (func (export "drive") (param $obj i32) (result i32)
                (local $state i32)
                (block $exit
                  (loop $again
                    (local.set $state (i32.load offset=4 (local.get $obj)))
                    (block $two (block $one (block $zero
                      (br_table $zero $one $two $exit (local.get $state)))
                      (i32.store offset=4 (local.get $obj) (i32.const 2)) (br $again))
                      (i32.store offset=4 (local.get $obj) (i32.const 0)) (br $again))
                    (i32.store offset=4 (local.get $obj) (i32.const 3))
                    (br $again)))
                (local.get $state)))"#,
    )
    .unwrap();
    let sites = dispatch_shape::wasm(&bytes, &dispatch_shape::Meter::new()).unwrap();
    let document = dispatch_shape::document(&json!("9"), sites.sites, sites.omissions);
    let site = &document["sites"][0];
    assert_eq!(site["selector_source"], "frame_slot");
    assert_eq!(site["repeats"], "unknown");
    assert_eq!(site["role"], "other");
}

#[test]
fn javascript_saved_positions_must_advance_to_repeat() {
    let classify = |source: &str| {
        let document = javascript_classification(source);
        let site = document["sites"][0].clone();
        (
            site["selector_source"].as_str().unwrap().to_owned(),
            site["repeats"].as_str().unwrap().to_owned(),
            site["role"].as_str().unwrap().to_owned(),
        )
    };
    let machine = "function drive(m){while(true){switch(m.state){case 0: m.state = 1; break; case 1: m.state = 2; break; case 2: return;}}}";
    assert_eq!(
        classify(machine),
        ("frame_slot".into(), "unknown".into(), "other".into())
    );
    let saved = "function run(f, code){while(true){switch(code[f.pc++]){case 0: break; case 1: return; case 2: f.pc = 0;}}}";
    assert_eq!(
        classify(saved),
        (
            "frame_slot".into(),
            "loop".into(),
            "interpreter-candidate".into()
        )
    );
}

/// Review regression: without validator arity a call's effect is
/// unknown, so its argument never becomes the selector.
#[test]
fn untyped_call_results_do_not_become_call_arguments() {
    let bytes = wat::parse_str(
        r#"(module
              (func $f (param i32) (result i32) (local.get 0))
              (func (export "g") (param $x i32) (result i32)
                (drop (i64.add (i32.const 1) (i32.const 2)))
                (block $b (block $a
                  (br_table $a $b (call $f (local.get $x)))))
                (i32.const 0)))"#,
    )
    .unwrap();
    assert!(wasmparser::Validator::new().validate_all(&bytes).is_err());
    let sites = dispatch_shape::wasm(&bytes, &dispatch_shape::Meter::new()).unwrap();
    let document = dispatch_shape::document(&json!("9"), sites.sites, sites.omissions);
    let site = &document["sites"][0];
    assert_eq!(site["selector_source"], "unknown", "{site}");
    assert_eq!(site["role"], "other");
}

/// Review regression: a cyclic local trace must not cache a provisional
/// unknown, so a site's classification is independent of query order.
#[test]
fn cyclic_local_traces_do_not_depend_on_query_order() {
    let function = |first: &str, second: &str| {
        format!(
            r#"(func (param $code i32) (param $len i32)
                  (local $pc i32) (local $a i32) (local $b i32)
                  (block $exit
                    (loop $again
                      (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
                      (local.set $a (i32.load8_u (i32.add (local.get $code) (local.get $pc))))
                      (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
                      (local.set $b (local.get $a))
                      (block $y (block $x (br_table $x $y (local.get ${first}))))
                      (block $w (block $v (br_table $v $w (local.get ${second}))))
                      (local.set $a (local.get $b))
                      (br $again))))"#
        )
    };
    let bytes = wat::parse_str(format!(
        "(module (memory 1) {} {})",
        function("a", "b"),
        function("b", "a")
    ))
    .unwrap();
    let sites = dispatch_shape::wasm(&bytes, &dispatch_shape::Meter::new()).unwrap();
    let document = dispatch_shape::document(&json!("9"), sites.sites, sites.omissions);
    let by_local = |function: u64, expression: &str| {
        document["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|site| {
                site["location"]["function_index"] == function
                    && site["selector"]["expression"]
                        .as_str()
                        .unwrap()
                        .starts_with(expression)
            })
            .map(|site| (site["selector_source"].clone(), site["repeats"].clone()))
            .unwrap()
    };
    assert_eq!(by_local(0, "local4"), by_local(1, "local4"));
    assert_eq!(by_local(0, "local3"), by_local(1, "local3"));
    assert_eq!(by_local(0, "local4").0, "cursor_index");
}

/// Review regression: every dispatch_kind the schema allows is counted.
#[test]
fn kind_counts_cover_every_dispatch_kind() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-dispatch-classification-v1.schema.json"
    ))
    .unwrap();
    let kinds = schema["$defs"]["site"]["properties"]["dispatch_kind"]["enum"]
        .as_array()
        .unwrap()
        .clone();
    let counted = schema["properties"]["kind_counts"]["required"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(kinds, counted);
    let document = dispatch_shape::document(&json!("9"), Vec::new(), Vec::new());
    for kind in &kinds {
        assert_eq!(document["kind_counts"][kind.as_str().unwrap()], 0);
    }
}

fn classify_module(bytes: &[u8]) -> Value {
    let classified = dispatch_shape::wasm(bytes, &dispatch_shape::Meter::new()).unwrap();
    dispatch_shape::document(&json!("9"), classified.sites, classified.omissions)
}

/// Fetch helpers and threaded handler cycles in Wasm: a helper whose
/// result is a load at a global or frame-slot position it advances, and
/// a tail-call cycle whose next index is such a fetch, are interpreter
/// candidates. A per-call local cursor or a dispatch outside any loop or
/// cycle is not.
#[test]
fn wasm_fetch_helpers_and_threaded_cycles_classify_structurally() {
    for (name, text, instruction, role, helper) in review_inputs::WASM_STATIC_SHAPES {
        let classification = classify_module(&wat::parse_str(text).unwrap());
        let site = classification["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|site| site["instruction"] == *instruction)
            .unwrap_or_else(|| panic!("{name}: {classification}"));
        assert_eq!(
            (&site["role"], &site["selector"]["through_helper"]),
            (&json!(role), &json!(helper)),
            "{name}: {site}"
        );
    }
}

/// JavaScript threaded dispatch: a self call tied to a table whose
/// handlers return a cursor fetch, and handlers that dispatch their own
/// table again, directly or through a shared helper, are threaded
/// interpreter candidates. A chain of constant indexes and a router
/// forwarding its argument are not, nor is a self call whose variable a
/// loop head also writes; a reassigned table is structurally
/// threaded but its binding proof fails, so it claims nothing.
#[test]
fn javascript_threaded_chains_and_cycles_classify_structurally() {
    for (name, role, source_kind) in [
        (
            "threaded-returned-handler",
            "interpreter-candidate",
            "cursor_index",
        ),
        (
            "threaded-tail-call",
            "interpreter-candidate",
            "cursor_index",
        ),
        (
            "threaded-shared-next",
            "interpreter-candidate",
            "cursor_index",
        ),
        ("threaded-callback-chain", "other", "handler_address"),
        ("threaded-router", "other", "call_argument"),
        ("threaded-loop-head-write", "other", "handler_address"),
        (
            "threaded-reassigned-table",
            "interpreter-candidate",
            "cursor_index",
        ),
    ] {
        let (_, source, _) = review_inputs::STATIC_SHAPES
            .iter()
            .find(|(shape, _, _)| *shape == name)
            .unwrap();
        let classification = javascript_classification(source);
        let site = classification["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|site| site["dispatch_kind"] == "threaded")
            .unwrap_or_else(|| panic!("{name}: {classification}"));
        assert_eq!(
            (&site["role"], &site["selector_source"]),
            (&json!(role), &json!(source_kind)),
            "{name}: {site}"
        );
    }
}

/// Review regression: a trace cap never yields a confident different
/// source. Constant writes before the loop must not crowd out the loop's
/// fetch, and a large function must not run out of symbolic nodes.
#[test]
fn trace_caps_never_yield_a_confident_wrong_source() {
    for (name, bytes) in review_inputs::wasm() {
        let document = classify_module(&bytes);
        let site = &document["sites"][0];
        assert_eq!(
            (
                site["selector_source"].as_str().unwrap(),
                site["repeats"].as_str().unwrap(),
                site["role"].as_str().unwrap()
            ),
            ("cursor_index", "loop", "interpreter-candidate"),
            "{name}: {site}"
        );
    }
}

/// Review regression: a selector with more reaching writes than one
/// query may trace is an honest unknown with a counted omission.
#[test]
fn exhausted_trace_budget_is_an_honest_counted_unknown() {
    let writes = (0..5000)
        .map(|i| {
            format!("(local.set $op (i32.load8_u (i32.add (local.get $code) (i32.const {i}))))")
        })
        .collect::<String>();
    let bytes = wat::parse_str(format!(
        r#"(module (memory 1)
              (func (param $code i32) (local $op i32)
                {writes}
                (block $b (block $a (br_table $a $b (local.get $op))))))"#
    ))
    .unwrap();
    let document = classify_module(&bytes);
    assert_eq!(document["sites"][0]["selector_source"], "unknown");
    assert!(
        document["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |omission| omission["reason"] == "classification-trace-limit"
                    && omission["omitted_records"] == 1
            ),
        "{}",
        document["omissions"]
    );
}

/// Review regression: a memoized trace must cost the same depth and
/// steps as computing it, so a site's result does not depend on whether
/// another site traced part of its chain first.
#[test]
fn trace_results_do_not_depend_on_site_order() {
    let chain = (1..=10)
        .map(|i| format!("(local.set $a{i} (local.get $a{}))", i - 1))
        .collect::<String>();
    let locals = (0..=10)
        .map(|i| format!("(local $a{i} i32)"))
        .collect::<String>();
    let function = |first: usize, second: usize| {
        format!(
            r#"(func (param $code i32) (param $len i32) (local $pc i32) {locals}
                  (block $exit (loop $again
                    (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
                    (local.set $a0 (i32.load8_u (i32.add (local.get $code) (local.get $pc))))
                    (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
                    {chain}
                    (block $y (block $x (br_table $x $y (local.get $a{first}))))
                    (block $w (block $v (br_table $v $w (local.get $a{second}))))
                    (br $again))))"#
        )
    };
    let bytes = wat::parse_str(format!(
        "(module (memory 1) {} {})",
        function(5, 10),
        function(10, 5)
    ))
    .unwrap();
    let document = classify_module(&bytes);
    let result = |function: u64, local: &str| {
        document["sites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|site| {
                site["location"]["function_index"] == function
                    && site["selector"]["expression"]
                        .as_str()
                        .unwrap()
                        .starts_with(local)
            })
            .map(|site| {
                (
                    site["selector_source"].clone(),
                    site["repeats"].clone(),
                    site["role"].clone(),
                )
            })
            .unwrap()
    };
    // local8 is $a5 and local13 is $a10, after code, len and pc.
    assert_eq!(result(0, "local8"), result(1, "local8"));
    assert_eq!(result(0, "local13"), result(1, "local13"));
}

#[test]
fn module_without_dispatch_records_export_per_role() {
    let bytes = wat::parse_str(
        r#"(module
              (func (export "init") (param i32) (result i32) (i32.add (local.get 0) (i32.const 1)))
              (func (export "step") (param i32) (result i32) (i32.mul (local.get 0) (i32.const 3))))"#,
    )
    .unwrap();
    let sites = dispatch_shape::wasm(&bytes, &dispatch_shape::Meter::new()).unwrap();
    let document = dispatch_shape::document(&json!("9"), sites.sites, sites.omissions);
    assert_eq!(document["site_count"], 1);
    let site = &document["sites"][0];
    assert_eq!(site["dispatch_kind"], "export_per_role");
    assert_eq!(site["role"], "other");
    assert_eq!(site["arm_count"], 2);
}

#[test]
fn threaded_and_cff_loops_are_not_interpreter_candidates() {
    let bytes = wat::parse_str(
        r#"(module
              (type $step (func (param i32) (result i32)))
              (table 4 funcref)
              (func $next (type $step) (local.get 0))
              (elem (i32.const 0) func $next)
              (func (export "threaded") (param $h i32) (result i32)
                (local $handler i32)
                (local.set $handler (local.get $h))
                (block $exit
                  (loop $again
                    (br_if $exit (i32.eqz (local.get $handler)))
                    (local.set $handler (call_indirect (type $step) (local.get $handler) (local.get $handler)))
                    (br $again)))
                (local.get $handler))
              (func (export "flattened") (result i32)
                (local $state i32) (local $acc i32)
                (local.set $state (i32.const 0))
                (block $exit
                  (loop $again
                    (block $two (block $one (block $zero
                      (br_table $zero $one $two $exit (local.get $state)))
                      (local.set $state (i32.const 2)) (br $again))
                      (local.set $state (i32.const 3)) (br $again))
                    (local.set $acc (i32.const 7))
                    (local.set $state (i32.const 1))
                    (br $again)))
                (local.get $acc)))"#,
    )
    .unwrap();
    let sites = dispatch_shape::wasm(&bytes, &dispatch_shape::Meter::new()).unwrap();
    let document = dispatch_shape::document(&json!("9"), sites.sites, sites.omissions);
    let listed = document["sites"].as_array().unwrap();
    let threaded = listed
        .iter()
        .find(|site| site["instruction"] == "call_indirect")
        .unwrap();
    assert_eq!(threaded["dispatch_kind"], "threaded");
    assert_eq!(threaded["selector_source"], "handler_address");
    assert_eq!(threaded["repeats"], "loop");
    assert_eq!(threaded["role"], "other");
    let flattened = listed
        .iter()
        .find(|site| site["instruction"] == "br_table")
        .unwrap();
    assert_eq!(flattened["selector_source"], "constant");
    assert_eq!(flattened["repeats"], "loop");
    assert_eq!(flattened["role"], "other");
    assert_eq!(document["role_counts"]["interpreter-candidate"], 0);
}
