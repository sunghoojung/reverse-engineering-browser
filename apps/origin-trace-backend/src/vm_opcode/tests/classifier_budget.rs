//! Classification work and memory bounds: every site is classified, meter
//! exhaustion is counted, and work and retained memory scale linearly.
use super::*;

/// Every site is classified: the former 4096-site cap and artifact
/// budget are gone, and a work bound is only reached when a caller sets
/// one (`meter_exhaustion_stops_and_counts_every_site`).
#[test]
fn javascript_classification_classifies_every_site() {
    let body = (0..8000)
        .map(|i| format!("var v{i}=1;t[v{i}](x);"))
        .collect::<String>();
    let source = format!("function run(t,x){{{body}}}");
    let classification = vm::javascript_classification(&source);
    let omissions = classification["omissions"].as_array().expect("omissions");
    assert!(
        omissions
            .iter()
            .all(|omission| omission["reason"] != "classification-work-limit"),
        "{omissions:?}"
    );
    assert_eq!(classification["site_count"], 8000);
}

/// Fourth review: exhausting the artifact meter stops classification
/// within its limit and records a counted omission. Sites found but not
/// classified are omitted records; regions or functions never examined
/// are counted in the detail, so classified plus omitted never exceeds a
/// full run.
#[test]
fn meter_exhaustion_stops_and_counts_every_site() {
    let inputs = [
        (
            "javascript",
            vm::review_inputs::starve(200, 400).into_bytes(),
        ),
        ("webassembly", vm::review_inputs::wasm_starve(200, 400)),
    ];
    for (runtime, bytes) in inputs {
        let full = vm::classification_under(runtime, &bytes, &vm::dispatch_shape::Meter::new());
        let total = full["site_count"].as_u64().unwrap();
        assert!(total > 100, "{runtime}: {total} sites");
        let mut exhausted_runs = 0;
        for limit in [1_000, 10_000, 30_000, 100_000, 300_000] {
            let meter = vm::dispatch_shape::Meter::with_limits(limit, u64::MAX);
            let document = vm::classification_under(runtime, &bytes, &meter);
            assert!(meter.used() <= limit, "{runtime} {limit}: {}", meter.used());
            let omissions = document["omissions"].as_array().unwrap();
            let omitted = omissions
                .iter()
                .filter(|omission| omission["reason"] == "classification-work-limit")
                .filter_map(|omission| omission["omitted_records"].as_u64())
                .sum::<u64>();
            let classified = document["site_count"].as_u64().unwrap();
            if meter.exhausted() {
                exhausted_runs += 1;
                assert!(
                    omissions
                        .iter()
                        .any(|omission| omission["reason"] == "classification-work-limit"),
                    "{runtime} {limit}: {omissions:?}"
                );
                assert!(
                    classified + omitted <= total,
                    "{runtime} {limit}: {classified} + {omitted} > {total}"
                );
            }
        }
        assert!(exhausted_runs > 0, "{runtime}: no limit was reached");
    }
}

#[test]
fn proven_table_bindings_keep_their_handlers() {
    for (name, source) in vm::review_inputs::proven_bindings() {
        let (_, workspace, meter) = pipeline_work("javascript", source.as_bytes());
        let workspace = workspace.expect(name);
        assert_eq!(
            workspace["handlers"].as_array().unwrap().len(),
            3,
            "{name}: {workspace}"
        );
        assert!(!meter.exhausted(), "{name}");
    }
}

#[test]
fn shallow_sibling_syntax_never_accumulates_depth() {
    let interpreter = vm::review_inputs::CONTROL_VM;
    let catalogue = (0..9000)
        .map(|i| format!("'locale_{i}':'A localized value {i}',"))
        .collect::<String>();
    let objects = (0..10000)
        .map(|i| format!("k{i}:{{value:{i},label:'text'}},"))
        .collect::<String>();
    let cases = (0..10000)
        .map(|i| format!("case {i}: "))
        .collect::<String>();
    for noise in [
        format!("const catalogue={{{catalogue}}};"),
        format!("const objects={{{objects}}};"),
        format!("function lookup(x){{switch(x){{{cases}return 1;}}}}"),
    ] {
        let source = format!("{noise}\n{interpreter}");
        let (analysis, workspace, meter) = pipeline_work("javascript", source.as_bytes());
        assert!(!meter.exhausted());
        assert_eq!(
            analysis["frontend"]["dispatch_classification"]["omissions"],
            json!([])
        );
        assert_eq!(workspace.unwrap()["handlers"].as_array().unwrap().len(), 3);
    }
}

#[test]
fn static_table_writes_use_exact_symbols_and_receivers() {
    let source = vm::review_inputs::CONTROL_VM;
    for (changed, expected) in [
        (source.replace("var ops=", "var ops;ops="), 3),
        (
            source
                .replace("var ops=", "var ops;(ops=")
                .replace(";while", ",0);while"),
            3,
        ),
        (source.replace("var ops=", "var ops=0;ops="), 0),
        (
            source
                .replace(
                    "var ops=",
                    "var first={},second={};second.ops={};first.ops=",
                )
                .replace("ops[code", "first.ops[code"),
            3,
        ),
        (
            source
                .replace("var ops=", "this.ops=")
                .replace("ops[code", "this.ops[code"),
            3,
        ),
        (
            source
                .replace("var ops=", "this.ops=0;this.ops=")
                .replace("ops[code", "this.ops[code"),
            0,
        ),
    ] {
        let (_, workspace, _) = pipeline_work("javascript", changed.as_bytes());
        assert_eq!(
            workspace.unwrap()["handlers"].as_array().unwrap().len(),
            expected,
            "{changed}"
        );
    }
}

#[test]
fn parsed_failures_and_hoist_expansion_withhold_with_a_reason() {
    let valid = vm::review_inputs::BLOCK_LET_VM;
    for source in [
        format!("return;{valid}"),
        format!("{valid}\nlet broken = ;"),
    ] {
        let (analysis, workspace, _) = pipeline_work("javascript", source.as_bytes());
        let classification = &analysis["frontend"]["dispatch_classification"];
        assert_eq!(classification["site_count"], 0);
        assert_eq!(classification["omissions"][0]["reason"], "parse-failed");
        assert!(
            workspace.unwrap()["handlers"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    let (_, _, generate) = vm::review_inputs::scaling_generators()
        .into_iter()
        .find(|(name, _, _)| *name == "block_hoists")
        .unwrap();
    let (analysis, _, meter) = pipeline_work("javascript", &generate(1024));
    let omissions = &analysis["frontend"]["dispatch_classification"]["omissions"];
    assert_eq!(omissions[0]["reason"], "classification-work-limit");
    assert!(
        omissions[0]["detail"]
            .as_str()
            .unwrap()
            .contains("block-hoisting")
    );
    assert!(meter.peak() < 128 << 20);
}

#[test]
fn bounded_cursor_dispatch_precedes_near_candidate_decoys() {
    for (name, _, generate) in vm::review_inputs::scaling_generators()
        .into_iter()
        .filter(|(name, _, _)| *name == "deep_loops")
    {
        let bytes = generate(64);
        let (analysis, workspace, _) = pipeline_work("javascript", &bytes);
        let classification = &analysis["frontend"]["dispatch_classification"];
        let real = std::str::from_utf8(&bytes)
            .unwrap()
            .find("switch(code[pc++]")
            .unwrap();
        assert!(
            classification["sites"]
                .as_array()
                .unwrap()
                .iter()
                .any(|site| site["location"]["byte_offset"] == real),
            "{name}"
        );
        assert!(
            !workspace.unwrap()["handlers"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
}

/// Every alignment around the fixed byte windows must accept multibyte
/// identifiers and literals through the same classifier and claim gate.
#[test]
fn unicode_window_boundaries_do_not_panic() {
    for cap in [200usize, 255, 256, 512, 1024, 4096] {
        for offset in cap.saturating_sub(8)..=cap + 8 {
            for value in ["雪", "é", "𐐀"] {
                let source = format!(
                    "var pc=0,ops={{1:function(){{stack.push(code[pc++])}},2:function(){{stack.pop()}},3:function(){{pc=code.length}}}};var a{}{}=1;var q={}{};var s='{}{}';var z=x=>x;while(pc<code.length){{ops[code[pc++]]()}}",
                    "a".repeat(offset),
                    value,
                    "a".repeat(offset),
                    value,
                    "a".repeat(offset),
                    value,
                );
                let _ = classified_handlers(&source, 0, source.len());
            }
        }
    }
}

#[test]
fn downstream_budget_exhaustion_withholds_claims_and_is_counted() {
    let source: &[u8] = &vm::review_inputs::proven_binding("direct").into_bytes();
    let artifact = json!({"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1","kind":"javascript","sha256":hex::encode(Sha256::digest(source)),"url":"fixture://budget/source"});
    let (full, roles) = vm::analyze_with_roles(&artifact, source, &[]);
    let work = roles.unwrap().meter.used();
    for meter in [
        vm::dispatch_shape::Meter::with_limits(work + 1, 128 << 20),
        vm::dispatch_shape::Meter::with_limits(1_000_000_000, 256),
    ] {
        let (mut result, roles) = vm::analyze_with_meter(&artifact, source, &[], &meter);
        let root = tempfile::tempdir().unwrap();
        let mut workspace = workspace(
            root.path(),
            &artifact,
            source,
            Analysis {
                result: &result,
                roles: roles.as_ref(),
            },
            &[],
            &[],
            Losses::default(),
        )
        .unwrap();
        vm::finish_classification(&mut result, Some(&mut workspace), &meter);
        assert_eq!(workspace["handlers"], json!([]));
        assert!(
            workspace["coverage"]["omissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["reason"] == "handler-withheld"
                    && o["detail"]
                        .as_str()
                        .unwrap()
                        .contains("3 opcode candidates"))
        );
        assert!(
            result["frontend"]["dispatch_classification"]["omissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["reason"] == "classification-work-limit")
        );
        for field in ["tier", "vm_score", "finding_id"] {
            assert_eq!(result[field], full[field]);
        }
        assert!(meter.exhausted());
        assert!(meter.peak() <= 128 << 20);
    }
}

#[test]
fn parser_heap_is_separate_and_interval_growth_reserves_before_allocating() {
    let meter = vm::dispatch_shape::Meter::with_limits(1_000_000_000, 1024);
    let source = format!("function f({}) {{}}", "a".repeat(2048));
    let classified = vm::dispatch_shape::javascript::classify(&source, &meter);
    assert!(classified.sites.is_empty());
    assert!(classified.omissions.is_empty());
    assert!(!meter.exhausted());
    assert!(meter.peak() <= 1024);
    assert!(meter.parser_peak() > 1024);

    let meter = vm::dispatch_shape::Meter::with_limits(1_000_000_000, 1024);
    let intervals =
        vm::dispatch_shape::Intervals::new((0..10_000).map(|at| (at, 20_000 - at)), &meter);
    assert!(intervals.ranges.is_empty());
    assert!(meter.exhausted());
    assert!(meter.peak() <= 1024);
}

#[test]
fn parser_floor_preserves_dense_small_bundle() {
    let mut source = (0..2)
        .map(|i| {
            format!(
                "function big{i}(t,x){{var k;while(x){{{}}}}}",
                "k=1;t[k](x);".repeat(12_000)
            )
        })
        .collect::<String>();
    source.push_str(vm::review_inputs::HANDLER_PC_VM);
    let (_, workspace, meter) = pipeline_work("javascript", source.as_bytes());
    assert_eq!(workspace.unwrap()["handlers"].as_array().unwrap().len(), 3);
    assert!(!meter.exhausted());
    assert!(meter.parser_peak() <= 64 * 1024 * 1024 + source.len() as u64 * 80);
}

#[test]
fn large_owned_bundle_retains_interpreter_handlers() {
    let source = vm::review_inputs::owned_bundle(2 << 20);
    assert!(source.len() >= 2 << 20);
    let (analysis, workspace, meter) = pipeline_work("javascript", source.as_bytes());
    assert_eq!(workspace.unwrap()["handlers"].as_array().unwrap().len(), 3);
    assert_eq!(
        analysis["frontend"]["dispatch_classification"]["role_counts"]["interpreter-candidate"],
        1
    );
    assert!(!meter.exhausted());
    assert!(meter.peak() < 128 << 20);
    assert!(
        meter.parser_peak() > 0
            && meter.parser_peak() <= 64 * 1024 * 1024 + source.len() as u64 * 80
    );
}

/// Upstream semantic ancestor walks are admitted before running them.
/// Pathological depth is a counted refusal; all other generated shapes
/// retain the linear work/retained-memory scaling assertion.
#[test]
fn classifier_work_and_memory_scale_linearly() {
    const N: usize = 1024;
    let mut failures = Vec::new();
    let mut report = Vec::new();
    for (name, runtime, generate) in vm::review_inputs::scaling_generators() {
        let (small, large) = (generate(N), generate(4 * N));
        let (analysis, _, meter) = pipeline_work(runtime, &small);
        let (analysis4, _, meter4) = pipeline_work(runtime, &large);
        let (work, peak) = (meter.used(), meter.peak());
        let (work4, peak4) = (meter4.used(), meter4.peak());
        report.push(format!(
            "{name}: work {work} -> {work4}, retained {peak} -> {peak4}, parser heap {} -> {}",
            meter.parser_peak(),
            meter4.parser_peak()
        ));
        if matches!(
            name,
            "deep_functions" | "scopes_times_identifiers" | "deep_loops" | "block_hoists"
        ) {
            for result in [&analysis, &analysis4] {
                let omissions = result["frontend"]["dispatch_classification"]["omissions"]
                    .as_array()
                    .unwrap();
                assert!(
                    omissions
                        .iter()
                        .any(|o| o["reason"] == "classification-work-limit"
                            && o["omitted_records"].as_u64().is_some_and(|n| n > 0)),
                    "{name}: {result}"
                );
            }
            continue;
        }
        if work4 * 10 > work * 44 + 10 * 4096 {
            failures.push(format!("{name}: work {work} then {work4}"));
        }
        if peak4 * 10 > peak * 44 + 10 * 4096 {
            failures.push(format!("{name}: peak {peak} then {peak4} bytes"));
        }
        if meter4.parser_peak() * 10 > meter.parser_peak() * 44 + 10 * 4096 {
            failures.push(format!(
                "{name}: parser heap {} then {} bytes",
                meter.parser_peak(),
                meter4.parser_peak()
            ));
        }
        if meter4.exhausted() && name != "bracket_memory" {
            failures.push(format!("{name}: the meter was exhausted at 4N"));
        }
    }
    println!("{}", report.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
