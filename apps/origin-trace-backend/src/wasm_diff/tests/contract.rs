//! The report contract: opcode classes, named errors for malformed modules,
//! paging and the MCP inline limit, the OpenAPI schema and runs that repeat
//! exactly.
use super::super::fingerprint::category;
use super::super::report::compare;
use super::super::*;
use super::{CONTESTED_A, CONTESTED_B, bin, fixture_builds, report, row, rows, stop_in};
use crate::wasm;
use wasmparser::{Parser, Payload};

#[test]
fn opcode_classes_follow_the_contract() {
    let class = |text: &str| {
        let bytes = wat::parse_str(format!("(module (memory 1) (func {text}))")).unwrap();
        let mut found = Vec::new();
        for payload in Parser::new(0).parse_all(&bytes) {
            if let Payload::CodeSectionEntry(body) = payload.unwrap() {
                let mut reader = body.get_operators_reader().unwrap();
                while !reader.eof() {
                    let op = reader.read().unwrap();
                    found.push(category(&op, wasm::operator_name(&op)));
                }
            }
        }
        found
    };
    assert_eq!(
        class("i32.const 1 i32.const 2 i32.lt_s drop"),
        vec![8, 8, 11, 16, 0]
    );
    assert_eq!(class("i32.const 1 i32.eqz drop"), vec![8, 11, 16, 0]);
    assert_eq!(class("i64.const 1 i32.wrap_i64 drop"), vec![8, 12, 16, 0]);
    assert_eq!(class("i32.const 0 i32.load drop"), vec![8, 6, 16, 0]);
    assert_eq!(
        class("i32.const 1 i32.const 2 i32.add drop"),
        vec![8, 8, 9, 16, 0]
    );
    assert_eq!(class("f32.const 1 f32.neg drop"), vec![8, 10, 16, 0]);
}

#[test]
fn malformed_and_empty_modules_are_named_errors() {
    let error = compare(&[], b"\0asm\x01\0\0\0", json!({}), json!({}))
        .err()
        .unwrap();
    assert_eq!(error.status, 422);
    assert!(error.message.contains("module A is empty"));
    let error = compare(
        b"\0asm\x01\0\0\0\x0a\x05",
        b"\0asm\x01\0\0\0",
        json!({}),
        json!({}),
    )
    .err()
    .unwrap();
    assert_eq!(error.status, 422);
}

#[test]
fn pages_filter_by_status_and_stop_at_the_window() {
    let report = report(
        r#"(module (func (export "x") (result i32) i32.const 1) (func (result i32) i32.const 2))"#,
        r#"(module (func (export "x") (result i32) i32.const 5) (func (param i32)))"#,
    );
    let page = render(
        &report,
        &Page {
            offset: 0,
            limit: 1,
            statuses: Some(vec!["changed".into()]),
        },
    )
    .unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(page["rows"][0]["status"], "changed");
    assert_eq!(page["row_window"]["total_rows"], 1);
    assert!(page["row_window"]["next_offset"].is_null());
    let error = render(
        &report,
        &Page {
            offset: 9,
            limit: 1,
            statuses: None,
        },
    )
    .err()
    .unwrap();
    assert_eq!(error.status, 400);
    assert!(requested_statuses("changed,bogus").is_err());
    assert!(requested_statuses("changed,changed").is_err());
}

#[test]
fn a_default_page_of_long_names_fits_the_mcp_inline_limit_pretty_printed() {
    // Mangled Rust names make each row long; the MCP server compares the
    // pretty-printed document with its 131,072-byte limit.
    let module = |variant: i64| {
        let n = 5000;
        let bodies = (0..n)
            .map(|i| {
                let mut code = vec![0x41];
                code.extend(bin::sleb(i as i64 * 3 + variant));
                code.push(0x1a);
                bin::body(&code)
            })
            .collect::<Vec<_>>();
        let exports = (0..n)
            .map(|i| bin::export(&format!("_ZN4core3fmt9Formatter3pad17h{i:016x}E"), i as u32))
            .collect::<Vec<_>>();
        bin::module(&[bin::VOID], &vec![0; n], &bodies, &[], &exports)
    };
    let report = compare(&module(1), &module(2), json!({}), json!({})).unwrap();
    let page = render(&report, &Page::new(0, PAGE_DEFAULT_ROWS, None).unwrap()).unwrap();
    let pretty = serde_json::to_string_pretty(&page).unwrap().len();
    assert!(pretty <= PAGE_BYTES, "{pretty} bytes");
    let kept = page["rows"].as_array().unwrap().len();
    assert!(kept > 50, "only {kept} rows fit");
    assert_eq!(page["row_window"]["next_offset"], json!(kept));
}

#[test]
fn the_fixture_comparison_is_the_same_every_run() {
    let builds = fixture_builds();
    let run = || {
        let report = compare(&builds[0], &builds[1], json!({}), json!({})).unwrap();
        (rows(&report), report.groups)
    };
    let first = run();
    for _ in 0..30 {
        assert_eq!(run(), first);
    }
}

#[test]
fn a_comparison_with_a_module_of_no_functions_is_complete() {
    let empty = "(module)";
    let one = "(module (func))";
    let report = report(empty, one);
    assert!(report.complete, "{:?}", report.omissions);
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("declares no functions"))
    );
    assert_eq!(rows(&report), vec![row("added", None, None, Some(0))]);
    let page = render(&report, &Page::new(0, 10, None).unwrap()).unwrap();
    assert_eq!(page["status"], "complete");
}

#[test]
fn rendered_pages_match_the_openapi_schema() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../../protocol/openapi.json")).unwrap();
    let document = json!({"$schema": "https://json-schema.org/draft/2020-12/schema",
        "$ref": "#/components/schemas/WasmModuleDiff", "components": spec["components"]});
    let validator = jsonschema::validator_for(&document).unwrap();
    let meta = |id: &str| json!({"artifact_id": id, "sha256": "a".repeat(64), "session_id": "1", "byte_size": 8});
    let builds = fixture_builds();
    let twin = "(func (result i32) i32.const 42)";
    let twins = wat::parse_str(format!("(module {})", twin.repeat(3))).unwrap();
    let stopped = compare_with(
        &builds[0],
        &builds[1],
        meta("1"),
        meta("2"),
        stop_in(STRUCTURAL),
        &AtomicBool::new(false),
    )
    .unwrap();
    for (label, report) in [
        (
            "fixture",
            compare(&builds[0], &builds[1], meta("1"), meta("2")).unwrap(),
        ),
        (
            "ties",
            compare(&twins, &twins, meta("1"), meta("2")).unwrap(),
        ),
        ("contested", {
            let (a, b) = (
                wat::parse_str(CONTESTED_A).unwrap(),
                wat::parse_str(CONTESTED_B).unwrap(),
            );
            compare(&a, &b, meta("1"), meta("2")).unwrap()
        }),
        ("partial", stopped),
    ] {
        let page = render(&report, &Page::new(0, 200, None).unwrap()).unwrap();
        let errors = validator
            .iter_errors(&page)
            .take(3)
            .map(|e| format!("{e} at {}", e.instance_path))
            .collect::<Vec<_>>();
        assert!(errors.is_empty(), "{label}: {errors:?}");
    }
}
