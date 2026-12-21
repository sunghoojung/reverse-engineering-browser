//! Content fields omitted from results that keep their structure.
use super::*;

/// An identification report is structure: below Full access only the
/// matched bytes of a data table are dropped.
#[test]
fn omit_content_keeps_identification_structure_and_drops_matched_bytes() {
    let report = json!({
        "schema": "wasm-identification-v1",
        "toolchain": {"conclusions": [{"id": "rust", "confidence": "high",
            "evidence": [{"record": "producers", "byte_offset": 12, "detail": "language: Rust"}]}]},
        "functions": {"suggestions": [[0, "JS glue: fetch", "js_glue", "wasm-bindgen", "high", "import", 38]]},
        "constants": {"matches": [{"id": "sha256_k", "match": "complete", "matched": 64, "total": 64,
            "byte_offset": 400, "byte_end": 656, "hex": "982f8a42"}]}
    });
    let result = super::omit_content_fields(&report, None, 160, &[], None, true);
    assert_eq!(result["toolchain"], report["toolchain"]);
    assert_eq!(result["functions"], report["functions"]);
    assert_eq!(result["constants"]["matches"][0]["matched"], 64);
    assert_eq!(
        result["constants"]["matches"][0]["hex"]["omitted"],
        "string"
    );
    assert!(!result.to_string().contains("982f8a42"));
}

#[test]
fn omit_content_drops_wasm_run_values_and_bytes_but_keeps_the_outcome() {
    // A wasm-run-v1 record: results, import arguments and memory bytes
    // are content; outcome, counts, digests and expectation matches are not.
    let record = json!({
        "outcome": {"status": "returned", "phase": "call", "trap_kind": null},
        "results": [{"type": "i32", "value": "SECRET_RESULT"}],
        "import_calls": [{"sequence": 0, "module": "env", "field": "now",
            "args": [{"type": "i32", "value": "SECRET_ARG"}], "outcome": "returned",
            "results": [{"type": "f64", "value": "SECRET_STUB"}]}],
        "memory_reads": [{"offset": 0, "length": 4, "status": "read",
            "sha256": "ab".repeat(32), "hex": "5ec7e700"}],
        "expectation": {"results_match": true, "all_match": true},
        "provenance": {"module_sha256": "cd".repeat(32), "inputs_digest": "ef".repeat(32)}
    });
    let result = super::omit_content_fields(&record, None, 160, &[], None, true);
    assert_eq!(result["outcome"]["status"], "returned");
    assert_eq!(result["results"][0]["type"], "i32");
    assert_eq!(result["results"][0]["value"]["omitted"], "string");
    assert_eq!(
        result["import_calls"][0]["args"][0]["value"]["omitted"],
        "string"
    );
    assert_eq!(result["memory_reads"][0]["hex"]["omitted"], "string");
    assert_eq!(result["memory_reads"][0]["sha256"], "ab".repeat(32));
    assert_eq!(result["expectation"]["all_match"], true);
    assert_eq!(result["provenance"]["module_sha256"], "cd".repeat(32));
    assert!(!result.to_string().contains("SECRET") && !result.to_string().contains("5ec7e700"));
}

#[test]
fn omit_content_keeps_value_flow_structure_and_drops_instruction_text() {
    let document = json!({
        "schema": "wasm-value-flow-v2",
        "nodes": [{"id": 0, "kind": "load", "byte_offset": 126, "role": "source", "local": 1,
            "text": "i32.const 1337", "expression": "i32.load offset=8 (SECRET)"}],
        "edges": [{"from": 1, "to": 0, "kind": "address", "operand": 0, "result": 0}],
        "joins": [{"node": 2, "join": "loop", "incoming": [{"via": "br", "via_offset": 179}]}]
    });
    let result = super::omit_content_fields(&document, None, 160, &[], None, true);
    let node = &result["nodes"][0];
    assert_eq!(
        (
            node["kind"].as_str(),
            node["byte_offset"].as_u64(),
            node["local"].as_u64()
        ),
        (Some("load"), Some(126), Some(1))
    );
    assert_eq!(node["text"]["omitted"], "string");
    assert_eq!(node["expression"]["omitted"], "string");
    assert_eq!(result["edges"], document["edges"]);
    assert_eq!(result["joins"], document["joins"]);
    assert!(!result.to_string().contains("1337") && !result.to_string().contains("SECRET"));
}

#[test]
fn omit_content_keeps_rows_and_identifiers_and_drops_captured_content() {
    let document = json!({
        "events": [
            {"session_id": "7", "process_id": "9", "sequence_number": "41", "type": "request_started", "url": "https://owned.example/a"},
            {"session_id": "7", "process_id": "9", "sequence_number": "42", "type": "request_finished", "body": "SECRET_BODY"}
        ],
        "artifact": {"artifact_id": "3", "byte_size": 12, "text": "SECRET_TEXT", "disassembly": ["SECRET_ASM"], "bytecode": {"bytes": 1}},
        "long_note": "x".repeat(400),
        "kept_value": 7
    });
    let result = super::omit_content_fields(&document, None, 160, &[], None, true);
    assert_eq!(result["events"].as_array().unwrap().len(), 2);
    assert_eq!(result["events"][0]["sequence_number"], "41");
    assert_eq!(result["events"][0]["url"], "https://owned.example/a");
    assert_eq!(result["events"][1]["body"]["omitted"], "string");
    assert_eq!(result["artifact"]["artifact_id"], "3");
    assert_eq!(result["artifact"]["text"]["bytes"], 11);
    assert_eq!(result["artifact"]["disassembly"]["omitted"], "content");
    assert_eq!(result["artifact"]["bytecode"]["omitted"], "content");
    assert_eq!(result["long_note"]["omitted"], "string");
    assert_eq!(result["kept_value"], 7);
    assert!(!result.to_string().contains("SECRET"));

    // A readable lift keeps its line structure, byte ranges and callee
    // names below --allow-content; only the lifted text is content.
    let lift = json!({
        "schema": "wasm-pseudocode-v1", "line_count": 2, "fallback_count": 1,
        "lines": [[1, 1, 3, [[40, 46]]], [1, 6, 1, [[46, 48]]]],
        "text": "  l1 = SECRET_LOAD(p0)\n  i32.const { value: 7 }\n",
        "callees": [[0, "env.log", "import"]]
    });
    let omitted = super::omit_content_fields(&lift, None, 160, &[], None, true);
    assert_eq!(omitted["lines"], lift["lines"]);
    assert_eq!(omitted["callees"], lift["callees"]);
    assert_eq!(omitted["fallback_count"], 1);
    assert_eq!(omitted["text"]["omitted"], "string");
    assert!(!omitted.to_string().contains("SECRET"));

    // With the content fields allowed, only the keys an operation
    // declares as paused page values are dropped. That is the path a
    // caller takes with --allow-effects and neither content flag.
    let paused = json!({
        "pause": {"frames": [{"function_name": "collect", "script_id": 4, "line": 7}]},
        "properties": {"items": [{"name": "sessionSecret", "text": "value", "object_id": "2"}]}
    });
    let keys = [
        "function_name".to_owned(),
        "name".to_owned(),
        "text".to_owned(),
    ];
    let gated = super::omit_content_fields(&paused, None, 160, &keys, None, false);
    assert_eq!(
        gated["pause"]["frames"][0]["function_name"]["omitted"],
        "string"
    );
    assert_eq!(gated["pause"]["frames"][0]["line"], 7);
    assert_eq!(gated["properties"]["items"][0]["name"]["omitted"], "string");
    assert_eq!(gated["properties"]["items"][0]["text"]["omitted"], "string");
    assert_eq!(gated["properties"]["items"][0]["object_id"], "2");
    assert!(!gated.to_string().contains("sessionSecret"));
}

/// A researcher's comment is kept whole where the contract declares it, and
/// nowhere else: a captured document cannot borrow the member.
#[test]
fn omit_content_keeps_researcher_comments_only_where_declared() {
    let spec: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../../../protocol/openapi.json")).unwrap();
    let comment = "first line\n".repeat(200);
    let page = json!({"rows": [{"function": 1, "analyst_comment": comment,
        "text": "captured text longer than nothing"}]});
    let omit = |operation: &str| {
        let kept = super::researcher_text_key(&spec, operation);
        super::omit_content_fields(&page, None, 160, &[], kept, true)
    };
    let kept = omit("get_wasm_annotations");
    assert_eq!(kept["rows"][0]["analyst_comment"], json!(comment));
    assert_eq!(kept["rows"][0]["text"]["omitted"], "string");
    assert_eq!(
        omit("get_events")["rows"][0]["analyst_comment"]["omitted"],
        "string"
    );
}
