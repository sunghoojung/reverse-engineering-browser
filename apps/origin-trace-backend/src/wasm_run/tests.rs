//! Tests of offline runs: results and traps, fuel and deadline ends, imports
//! and their recorded calls, memory and table limits, and the rewrite that
//! adds private exports. Stored runs and value parsing are child modules.
use super::*;
use super::{
    host::{HostState, ImportFunction, Limiter, Plan, stub_call},
    rewrite::{rewrite, scan},
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use wasmi::Val;

mod observe;
mod store;
mod values;

fn module(source: &str) -> Vec<u8> {
    wat::parse_str(source).unwrap()
}
fn request(extra: Value) -> (Request, Limits) {
    let mut body = json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run",
        "confirm_offline_execution":true});
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    if body.get("function_index").is_some() {
        body.as_object_mut().unwrap().remove("export");
    }
    Request::parse(&serde_json::to_vec(&body).unwrap()[..]).unwrap()
}
fn run(source: &str, extra: Value) -> Value {
    let (request, limits) = request(extra);
    execute(&request, limits, &module(source), Instant::now())
        .unwrap()
        .0
}
/// `run` with an hour for its deadline, past the 10 s a request may ask
/// for, for a test whose subject is not time: no loaded machine keeps a
/// small module that long, so its outcome is never `deadline_exceeded`.
fn run_untimed(source: &str, extra: Value) -> Value {
    let (request, mut limits) = request(extra);
    limits.deadline_ms = 3_600_000;
    execute(&request, limits, &module(source), Instant::now())
        .unwrap()
        .0
}
fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/fixtures/wasm-runs")
            .join(name),
    )
    .unwrap()
}

#[test]
fn a_function_returns_and_meets_its_expectation() {
    let result = run(
        &fixture("arith.wat"),
        json!({"args":[{"type":"i32","value":"7"},{"type":"i32","value":"5"}],
            "expect":{"results":[{"type":"i32","value":"12"}]}}),
    );
    assert_eq!(result["outcome"]["status"], "returned");
    assert_eq!(result["results"], json!([{"type":"i32","value":"12"}]));
    assert_eq!(result["expectation"]["all_match"], true);
    assert!(result["fuel_consumed"].as_u64().unwrap() > 0);
    let index = run(
        &fixture("arith.wat"),
        json!({"function_index":1,
        "args":[{"type":"i32","value":"1"}]}),
    );
    assert_eq!(index["outcome"]["status"], "returned");
    assert_eq!(index["function"]["export"], "double");
    assert_eq!(index["results"][0]["value"], "2");
}

#[test]
fn a_trap_names_its_kind_and_phase() {
    let result = run(
        &fixture("arith.wat"),
        json!({"export":"divide",
        "args":[{"type":"i32","value":"1"},{"type":"i32","value":"0"}]}),
    );
    assert_eq!(result["outcome"]["status"], "trap");
    assert_eq!(result["outcome"]["phase"], "call");
    assert_eq!(result["outcome"]["trap_kind"], "integer_division_by_zero");
    assert_eq!(result["results"], Value::Null);
    let unreachable = run(&fixture("arith.wat"), json!({"export":"crash"}));
    assert_eq!(unreachable["outcome"]["trap_kind"], "unreachable");
    let deep = run(
        &fixture("arith.wat"),
        json!({"export":"recurse","limits":{"call_depth":64}}),
    );
    assert_eq!(deep["outcome"]["status"], "call_depth_exceeded");
}

#[test]
fn a_loop_ends_at_the_fuel_limit_or_the_deadline() {
    let fuel = run(
        &fixture("loops.wat"),
        json!({"export":"spin","limits":{"fuel":1_500_000,"deadline_ms":10_000}}),
    );
    assert_eq!(fuel["outcome"]["status"], "fuel_exhausted");
    assert!(fuel["fuel_consumed"].as_u64().unwrap() <= 1_500_000);
    let deadline = run(
        &fixture("loops.wat"),
        json!({"export":"spin","limits":{"fuel":10_000_000_000u64,"deadline_ms":50}}),
    );
    assert_eq!(deadline["outcome"]["status"], "deadline_exceeded");
}

#[test]
fn a_start_function_that_never_returns_runs_only_on_request() {
    let skipped = run(&fixture("loops.wat"), json!({"export":"answer"}));
    assert_eq!(skipped["outcome"]["status"], "returned");
    assert_eq!(skipped["start_function"]["ran"], false);
    assert_eq!(skipped["results"][0]["value"], "42");
    let started = run(
        &fixture("loops.wat"),
        json!({"export":"answer","run_start":true,"limits":{"fuel":1_500_000,"deadline_ms":10_000}}),
    );
    assert_eq!(started["outcome"]["status"], "fuel_exhausted");
    assert_eq!(started["outcome"]["phase"], "start");
    assert_eq!(started["start_function"]["ran"], true);
    assert_eq!(started["results"], Value::Null);
}

#[test]
fn imports_return_supplied_values_or_trap_and_every_call_is_recorded() {
    let supplied = run(
        &fixture("imports.wat"),
        json!({"export":"mix","args":[{"type":"i32","value":"3"}],
            "imports":[{"module":"env","field":"now","sequence":[[{"type":"f64","value":"1000"}],[{"type":"f64","value":"1001"}]]},
                {"module":"env","field":"random","results":[{"type":"i32","value":"4"}]}]}),
    );
    assert_eq!(supplied["outcome"]["status"], "returned", "{supplied}");
    assert_eq!(supplied["results"][0]["value"], "1008");
    assert_eq!(supplied["import_calls_total"], 3);
    let calls = supplied["import_calls"].as_array().unwrap();
    assert_eq!(calls[0]["field"], "now");
    assert_eq!(calls[1]["field"], "random");
    assert_eq!(calls[1]["args"][0]["value"], "3");
    assert_eq!(calls[2]["results"][0]["value"], "1001.0");
    let other = supplied["other_imports"].as_array().unwrap();
    assert_eq!(other[0]["kind"], "memory");
    assert_eq!(other[0]["provided"], "fresh_zeroed");
    let missing = run(
        &fixture("imports.wat"),
        json!({"export":"mix","args":[{"type":"i32","value":"3"}],
            "imports":[{"module":"env","field":"now","results":[{"type":"f64","value":"1000"}]}]}),
    );
    assert_eq!(missing["outcome"]["status"], "import_trap");
    assert_eq!(missing["outcome"]["import"]["field"], "random");
    assert_eq!(missing["outcome"]["import"]["reason"], "no_stub");
    assert_eq!(missing["import_calls"][1]["outcome"], "trapped");
    assert_eq!(missing["imports"][1]["stub"], "trap");
    let exhausted = run(
        &fixture("imports.wat"),
        json!({"export":"mix","args":[{"type":"i32","value":"3"}],
            "imports":[{"module":"env","field":"now","sequence":[[{"type":"f64","value":"1"}]]},
                {"module":"env","field":"random","results":[{"type":"i32","value":"4"}]}]}),
    );
    assert_eq!(
        exhausted["outcome"]["import"]["reason"],
        "sequence_exhausted"
    );
    let (request, limits) = request(json!({"export":"mix","args":[{"type":"i32","value":"3"}],
        "imports":[{"module":"env","field":"now","results":[{"type":"i32","value":"1"}]}]}));
    assert_eq!(
        execute(
            &request,
            limits,
            &module(&fixture("imports.wat")),
            Instant::now()
        )
        .unwrap_err()
        .status,
        400
    );
}

#[test]
fn memory_writes_and_bounded_reads_surround_the_call() {
    let result = run(
        &fixture("memory.wat"),
        json!({"export":"sum","args":[{"type":"i32","value":"16"},{"type":"i32","value":"4"}],
            "memory_writes":[{"offset":16,"hex":"01020304"}],
            "memory_reads":[{"offset":0,"length":4},{"offset":65534,"length":4},{"offset":16,"length":4}],
            "expect":{"memory":[{"read":0,"hex":"0a000000"}]}}),
    );
    assert_eq!(result["outcome"]["status"], "returned", "{result}");
    assert_eq!(result["results"][0]["value"], "10");
    let digest = |hex: &str| json!(hex::encode(Sha256::digest(hex::decode(hex).unwrap())));
    assert_eq!(result["memory_reads"][0]["sha256"], digest("0a000000"));
    assert_eq!(result["memory_reads"][1]["status"], "out_of_bounds");
    assert_eq!(result["memory_reads"][2]["sha256"], digest("01020304"));
    assert_eq!(result["expectation"]["all_match"], true);
    assert_eq!(
        result["memory_snapshot"]["ranges"],
        json!([{"offset":0,"length":4,"at":0},{"offset":16,"length":4,"at":4}])
    );
    let body = json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"sum",
        "confirm_offline_execution":true,"memory_reads":[{"offset":0,"length":0}]});
    let error = Request::parse(&serde_json::to_vec(&body).unwrap()[..]).unwrap_err();
    assert!(error.message.contains("must be positive"));
    let outside = run(
        &fixture("memory.wat"),
        json!({"export":"sum",
        "args":[{"type":"i32","value":"0"},{"type":"i32","value":"0"}],
        "memory_writes":[{"offset":65535,"hex":"0102"}]}),
    );
    assert_eq!(outside["outcome"]["status"], "memory_write_out_of_bounds");
}

#[test]
fn memory_growth_past_the_limit_is_denied_and_counted() {
    let result = run(
        &fixture("memory.wat"),
        json!({"export":"grow",
        "args":[{"type":"i32","value":"10"}],"limits":{"memory_pages":4}}),
    );
    assert_eq!(result["outcome"]["status"], "returned");
    assert_eq!(result["results"][0]["value"], "-1");
    assert_eq!(result["memory_grow_denied"], 1);
    let large = run(
        "(module (memory 8) (func (export \"run\")))",
        json!({"limits":{"memory_pages":4}}),
    );
    assert_eq!(large["outcome"]["status"], "memory_limit");
    assert_eq!(large["outcome"]["phase"], "instantiate");
}

#[test]
fn malformed_empty_and_imported_targets_are_named_errors() {
    let (request, limits) = request(json!({}));
    for bytes in [&b""[..], &b"\0asm\x01\0\0\0\x01\x05"[..], &b"not wasm"[..]] {
        let error = execute(&request, limits, bytes, Instant::now()).unwrap_err();
        assert_eq!(error.status, 422, "{bytes:?}");
    }
    let invalid = module("(module (func (export \"run\") (result i32) i64.const 1))");
    let error = execute(&request, limits, &invalid, Instant::now()).unwrap_err();
    assert!(error.message.contains("rejected by the interpreter"));
    let (imported, limits) = self::request(json!({"function_index":0}));
    let error = execute(
        &imported,
        limits,
        &module(&fixture("imports.wat")),
        Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error.status, 400);
    let (missing, limits) = self::request(json!({"export":"absent"}));
    let error = execute(
        &missing,
        limits,
        &module(&fixture("arith.wat")),
        Instant::now(),
    )
    .unwrap_err();
    assert_eq!(error.status, 404);
}

#[test]
fn the_rewrite_keeps_the_original_and_adds_only_private_exports() {
    let bytes = module(&fixture("loops.wat"));
    let facts = scan(&bytes).unwrap();
    assert!(facts.start.is_some());
    let (rewritten, aliases) = rewrite(&bytes, &facts, 1, false, None).unwrap();
    let again = scan(&rewritten).unwrap();
    assert_eq!(again.start, None);
    assert!(aliases.start.is_none());
    // The target only: this module has no memory and the start was not asked for.
    assert_eq!(again.exports.len(), facts.exports.len() + 1);
    let (_, aliases) = rewrite(&bytes, &facts, 1, true, None).unwrap();
    assert!(aliases.start.is_some());
    let none = module("(module (func) (func (result i32) i32.const 1))");
    let facts = scan(&none).unwrap();
    let (rewritten, _) = rewrite(&none, &facts, 1, false, None).unwrap();
    assert_eq!(scan(&rewritten).unwrap().exports.len(), 1);
}

fn repeated(prefix: &str, unit: &str, count: usize, suffix: &str) -> String {
    let mut text = String::with_capacity(prefix.len() + unit.len() * count + suffix.len());
    text.push_str(prefix);
    for _ in 0..count {
        text.push_str(unit);
    }
    text.push_str(suffix);
    text
}

#[test]
fn a_long_constant_expression_is_refused_before_the_interpreter_sees_it() {
    // 100,000 nested additions overflowed the native stack in wasmi's
    // constant-expression closures and aborted the whole backend.
    let (request, limits) = request(json!({}));
    let deep = module(&repeated(
        "(module (global i32 i32.const 0 ",
        "i32.const 1 i32.add ",
        100_000,
        ") (func (export \"run\") (result i32) i32.const 7))",
    ));
    let error = execute(&request, limits, &deep, Instant::now()).unwrap_err();
    assert_eq!(error.status, 422);
    assert!(
        error
            .message
            .contains("global initializer constant expression"),
        "{}",
        error.message
    );
    for (label, source) in [
        (
            "data offset",
            repeated(
                "(module (memory 1) (data (offset i32.const 0 ",
                "i32.const 0 i32.add ",
                40,
                ") \"x\") (func (export \"run\")))",
            ),
        ),
        (
            "element offset",
            repeated(
                "(module (table 2 funcref) (elem (offset i32.const 0 ",
                "i32.const 0 i32.add ",
                40,
                ") func $f) (func $f) (func (export \"run\")))",
            ),
        ),
    ] {
        let error = execute(&request, limits, &module(&source), Instant::now()).unwrap_err();
        assert!(error.message.contains(label), "{label}: {}", error.message);
    }
    // Extended-const arithmetic of ordinary length still runs.
    let short = run(
        "(module (global i32 i32.const 40 i32.const 2 i32.add) (func (export \"run\") (result i32) global.get 0))",
        json!({}),
    );
    assert_eq!(short["results"][0]["value"], "42");
}

#[test]
fn memory_and_table_limits_are_totals() {
    // Each memory or table fits the limit alone; together they do not.
    // The subject is memory and tables, not time, and the 2 s default
    // deadline once ended a run here on a loaded machine, so each run
    // gets an hour, which none reaches.
    let memories = run_untimed(&fixture("limits.wat"), json!({}));
    assert_eq!(memories["outcome"]["status"], "memory_limit", "{memories}");
    assert_eq!(memories["outcome"]["phase"], "instantiate");
    let fits = run_untimed(
        &fixture("limits.wat"),
        json!({"limits":{"memory_pages":320}}),
    );
    assert_eq!(fits["outcome"]["status"], "returned", "{fits}");
    let tables = run_untimed(&fixture("tables.wat"), json!({}));
    assert_eq!(tables["outcome"]["status"], "table_limit", "{tables}");
    let many = run_untimed(
        &repeated("(module ", "(memory 1) ", 17, "(func (export \"run\")))"),
        json!({}),
    );
    assert_eq!(many["outcome"]["status"], "memory_limit");
    assert!(
        many["outcome"]["message"]
            .as_str()
            .unwrap()
            .contains("at most 16")
    );
    // Growth counts against the same total: 2 + 3 pages fit 5, 2 more do not.
    let grow = run_untimed(
        "(module (memory $a 2) (memory $b 1) (func (export \"run\") (result i32)
                (drop (memory.grow $b (i32.const 2))) (memory.grow $a (i32.const 1))))",
        json!({"limits":{"memory_pages":5}}),
    );
    assert_eq!(grow["results"][0]["value"], "-1", "{grow}");
    assert_eq!(grow["memory_grow_denied"], 1);
}

#[test]
fn a_large_function_body_runs_within_an_ordinary_fuel_limit() {
    // Lazy translation used to charge about 7 fuel per body byte against
    // one fuel slice on the first call, so a body over about 140 KB never
    // ran; it is free now.
    let source = repeated(
        "(module (func (export \"run\") (result i32) i32.const 0 ",
        "i32.const 1 i32.add ",
        70_000,
        "))",
    );
    let bytes = module(&source);
    assert!(bytes.len() > 200_000, "{}", bytes.len());
    let (request, limits) = request(json!({}));
    let (result, _) = execute(&request, limits, &bytes, Instant::now()).unwrap();
    assert_eq!(
        result["outcome"]["status"], "returned",
        "{}",
        result["outcome"]
    );
    assert_eq!(result["results"][0]["value"], "70000");
}

#[test]
fn import_calls_check_the_deadline() {
    // A loop of import calls is cheap in fuel but slow in time; checking the
    // deadline only between fuel slices let a 1 s deadline run for 3 s.
    let started = Instant::now();
    let result = run(
        &fixture("hostloop.wat"),
        json!({
        "imports":[{"module":"env","field":"tick","results":[{"type":"i32","value":"1"}]}],
        "limits":{"fuel":10_000_000_000u64,"deadline_ms":300}}),
    );
    let elapsed = started.elapsed();
    assert_eq!(
        result["outcome"]["status"], "deadline_exceeded",
        "{}",
        result["outcome"]
    );
    assert!(elapsed < Duration::from_millis(1000), "{elapsed:?}");
}

#[test]
fn an_import_call_after_the_deadline_ends_the_run() {
    // Deterministic half of the check above: once the deadline has passed,
    // the next import call refuses, whatever fuel is left.
    let mut state = HostState {
        limiter: Limiter::default(),
        functions: vec![ImportFunction {
            function_index: 0,
            module: "env".into(),
            field: "tick".into(),
            plan: Plan::Results(vec![Val::I32(1)]),
            calls: 0,
        }],
        calls: Vec::new(),
        total_calls: 0,
        trapped: None,
        deadline: Instant::now() - Duration::from_millis(1),
        deadline_hit: false,
        observed: None,
    };
    let mut results = [Val::I32(0)];
    assert!(stub_call(&mut state, 0, &[], &mut results).is_err());
    assert!(state.deadline_hit);
    assert_eq!(
        state.total_calls, 0,
        "a refused call is not recorded as made"
    );
    state.deadline = Instant::now() + Duration::from_secs(60);
    state.deadline_hit = false;
    assert!(stub_call(&mut state, 0, &[], &mut results).is_ok());
    assert!(matches!(results[0], Val::I32(1)));
}

#[test]
fn element_items_are_capped_and_a_late_instantiation_is_reported() {
    let (request, limits) = request(json!({}));
    let many = module(&repeated(
        "(module (func $f) (elem func ",
        "$f ",
        MAX_ELEMENT_ITEMS as usize + 1,
        ") (func (export \"run\")))",
    ));
    let error = execute(&request, limits, &many, Instant::now()).unwrap_err();
    assert_eq!(error.status, 422);
    assert!(
        error.message.contains("element segment items"),
        "{}",
        error.message
    );
    // Within the cap, a deadline that passes while the module is compiled
    // and instantiated ends the run there, not as a call that returned.
    let full = module(&repeated(
        "(module (func $f) (elem func ",
        "$f ",
        MAX_ELEMENT_ITEMS as usize,
        ") (func (export \"run\") (result i32) i32.const 1))",
    ));
    let (late, limits) = self::request(json!({"limits":{"deadline_ms":1}}));
    let (result, _) = execute(
        &late,
        limits,
        &full,
        Instant::now() - Duration::from_millis(5),
    )
    .unwrap();
    assert_eq!(
        result["outcome"]["status"], "deadline_exceeded",
        "{}",
        result["outcome"]
    );
    assert_eq!(result["outcome"]["phase"], "instantiate");
    assert_eq!(result["results"], Value::Null);
}

#[test]
fn recorded_import_calls_keep_every_result() {
    let values = (0..40)
        .map(|_| json!({"type":"i64","value":"9"}))
        .collect::<Vec<_>>();
    let result = run(
        &fixture("wide.wat"),
        json!({"imports":[{"module":"env","field":"many","results":values}]}),
    );
    assert_eq!(
        result["outcome"]["status"], "returned",
        "{}",
        result["outcome"]
    );
    let call = &result["import_calls"][0];
    assert_eq!(call["results"].as_array().unwrap().len(), 40);
    assert_eq!(call["results_truncated"], false);
}
