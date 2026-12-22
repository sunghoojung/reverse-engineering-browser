//! What a result shows without content admission: its structure whole, its
//! captured content never, and each field judged by what the contract says it is.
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
    let result = withheld("get_wasm_identification", &report);
    assert_eq!(result["toolchain"], report["toolchain"]);
    assert_eq!(result["functions"], report["functions"]);
    assert_eq!(result["constants"]["matches"][0]["matched"], 64);
    assert_eq!(
        result["constants"]["matches"][0]["hex"]["omitted"],
        "content"
    );
    assert!(!result.to_string().contains("982f8a42"));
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
    let result = withheld("get_wasm_value_flow", &document);
    let node = &result["nodes"][0];
    assert_eq!(
        (
            node["kind"].as_str(),
            node["byte_offset"].as_u64(),
            node["local"].as_u64()
        ),
        (Some("load"), Some(126), Some(1))
    );
    assert_eq!(node["text"]["omitted"], "content");
    assert_eq!(node["expression"]["omitted"], "content");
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
        "kept_count": 7,
        "value": 1_397_507_026
    });
    let result = withheld("get_events", &document);
    assert_eq!(result["events"].as_array().unwrap().len(), 2);
    assert_eq!(result["events"][0]["sequence_number"], "41");
    assert_eq!(result["events"][0]["url"], "https://owned.example/a");
    assert_eq!(result["events"][1]["body"]["omitted"], "string");
    assert_eq!(result["artifact"]["artifact_id"], "3");
    assert_eq!(result["artifact"]["text"]["bytes"], 11);
    assert_eq!(result["artifact"]["disassembly"]["omitted"], "content");
    assert_eq!(result["artifact"]["bytecode"]["omitted"], "content");
    assert_eq!(result["long_note"]["omitted"], "string");
    assert_eq!(result["kept_count"], 7);
    assert_eq!(result["value"]["omitted"], "content");
    assert!(!result.to_string().contains("SECRET"));

    // A readable lift keeps its line structure, byte ranges and callee
    // names below --allow-content; only the lifted text is content.
    let lift = json!({
        "schema": "wasm-pseudocode-v1", "line_count": 2, "fallback_count": 1,
        "lines": [[1, 1, 3, [[40, 46]]], [1, 6, 1, [[46, 48]]]],
        "text": "  l1 = SECRET_LOAD(p0)\n  i32.const { value: 7 }\n",
        "callees": [[0, "env.log", "import"]]
    });
    let omitted = withheld("get_wasm_pseudocode", &lift);
    assert_eq!(omitted["lines"], lift["lines"]);
    assert_eq!(omitted["callees"], lift["callees"]);
    assert_eq!(omitted["fallback_count"], 1);
    assert_eq!(omitted["text"], json!({"omitted": "content"}));
    assert!(!omitted.to_string().contains("SECRET"));

    // Names read out of a paused page go with its values.
    let paused = json!({
        "pause": {"frames": [{"function_name": "collect", "script_id": 4, "line": 7}]},
        "properties": {"items": [{"name": "sessionSecret", "text": "value", "object_id": "2"}]}
    });
    let gated = withheld("native_debugger_action", &paused);
    let frame = &gated["pause"]["frames"][0];
    assert_eq!(frame["function_name"], json!({"omitted": "content"}));
    assert_eq!(frame["line"], 7);
    let item = &gated["properties"]["items"][0];
    assert_eq!(item["name"], json!({"omitted": "content"}));
    assert_eq!(item["text"], json!({"omitted": "content"}));
    assert_eq!(item["object_id"], "2");
}

/// A researcher's comment is kept whole where the contract declares it, and
/// nowhere else: a captured document cannot borrow the member.
#[test]
fn omit_content_keeps_researcher_comments_only_where_declared() {
    let comment = "first line\n".repeat(200);
    let page = json!({"rows": [{"function": 1, "analyst_comment": comment,
        "text": "captured text longer than nothing"}]});
    let omit = |operation: &str| withheld(operation, &page);
    let kept = omit("get_wasm_annotations");
    assert_eq!(kept["rows"][0]["analyst_comment"], json!(comment));
    assert_eq!(kept["rows"][0]["text"]["omitted"], "string");
    assert_eq!(
        omit("get_events")["rows"][0]["analyst_comment"]["omitted"],
        "string"
    );
}

/// The same key is a label in one answer and captured text in another. The
/// contract tells them apart, so a listed value and our own prose stay whole
/// and an unlisted one is still withheld.
#[test]
fn fields_the_contract_declares_are_judged_by_meaning_and_not_by_name() {
    let long = "why ".repeat(100);
    let summary = withheld(
        "get_session_summary",
        &json!({"checks": [{"code": "capture_not_live", "severity": "info", "message": long}],
            "artifacts": {"by_kind": {"script": "4", "request_body": "2"}}}),
    );
    assert_eq!(summary["checks"][0]["code"], "capture_not_live");
    assert_eq!(summary["checks"][0]["message"], long);
    assert_eq!(summary["artifacts"]["by_kind"]["script"], "4");
    assert_eq!(summary["artifacts"]["by_kind"]["request_body"], "2");

    let context = withheld(
        "get_session_context",
        &json!({"capture_options": {"source": "not_live"}}),
    );
    assert_eq!(context["capture_options"]["source"], "not_live");

    let headers = |source: &str| {
        withheld(
            "get_request_headers",
            &json!({"hops": [{"request": [{"source": source,
                "headers": [{"name": "Accept", "value": "SECRET"}]}]}]}),
        )["hops"][0]["request"][0]
            .clone()
    };
    assert_eq!(headers("network")["source"], "network");
    assert_eq!(headers("network")["headers"][0]["name"], "Accept");
    assert_eq!(
        headers("network")["headers"][0]["value"],
        json!({"omitted": "content"})
    );
    // A value the contract does not list is not one of our labels.
    assert_eq!(headers("SECRET")["source"]["omitted"], "string");
}

/// Content that has no telling name, no length and no text: bytecode at its
/// offset, live memory as numbers, a source line, and a URL that is a script.
#[test]
fn content_in_any_form_is_withheld_where_the_contract_marks_it() {
    let gone = json!({"omitted": "content"});
    let vm = withheld(
        "get_vm_opcode_workspace",
        &json!({"workspaces": [{
            "snapshots": [{"artifact_id": "4", "preview_hex": "5ec7", "byte_count": 2}],
            "handlers": [{"opcode": 83, "handler_index": 1}],
            "native_guest_samples": [{"opcode": 83, "instruction_pointer": 4, "raw_pc_bits": "4"}],
            "traversal": {"instructions": [{"byte_offset": 4, "byte_size": 1, "opcode": 83}]},
            "coverage": {"attributions": [{"byte_offset": 4, "opcode": 83, "kind": "opcode"}]},
            "js_dispatch_arming": {"file": "{\n".repeat(200)}
        }]}),
    );
    let workspace = &vm["workspaces"][0];
    // The arming file repeats the sites beside it, which hold no content.
    assert!(workspace["js_dispatch_arming"]["file"].is_string());
    assert_eq!(workspace["snapshots"][0]["preview_hex"], gone);
    assert_eq!(workspace["snapshots"][0]["byte_count"], 2);
    // An opcode names a handler; with the position it was read at, it is the
    // byte stored there.
    assert_eq!(workspace["handlers"][0]["opcode"], 83);
    let sample = &workspace["native_guest_samples"][0];
    assert_eq!(sample["opcode"], 83);
    assert_eq!(sample["instruction_pointer"], gone);
    assert_eq!(sample["raw_pc_bits"], gone);
    let instruction = &workspace["traversal"]["instructions"][0];
    assert_eq!(instruction["byte_offset"], 4);
    assert_eq!(instruction["opcode"], gone);
    assert_eq!(workspace["coverage"]["attributions"][0]["opcode"], gone);

    let live = withheld(
        "live_wasm_action",
        &json!({"memory": {"name": "memory", "offset": 0, "length": 3, "bytes": [83, 69, 67]},
            "results": [{"type": "i32", "bits": "5456"}]}),
    );
    assert_eq!(live["memory"]["bytes"], gone);
    assert_eq!(live["memory"]["length"], 3);
    assert_eq!(live["results"][0]["bits"], gone);

    let site = withheld(
        "resolve_js_invocation_site",
        &json!({"function": {"line": 3, "context": "const k = 'SECRET';"}}),
    );
    assert_eq!(site["function"]["context"], gone);
    assert_eq!(site["function"]["line"], 3);

    let url = |url: &str| {
        withheld("get_artifacts", &json!({"artifacts": [{"url": url}]}))["artifacts"][0]["url"]
            .clone()
    };
    assert_eq!(
        url("https://owned.example/a.js"),
        "https://owned.example/a.js"
    );
    assert_eq!(url("data:text/javascript,SECRET")["omitted"], "string");
    assert_eq!(url("JavaScript:SECRET")["omitted"], "string");
}

/// What a page says in a dialog, and the answer its prompt proposes, are page
/// text in every answer that reports the dialog. Its kind and the browser's own
/// heading are not.
#[test]
fn a_dialog_keeps_its_kind_and_heading_and_drops_what_the_page_says() {
    let spec = specification().unwrap();
    let dialog = json!({"kind": "prompt", "title": "owned.example says",
        "message": "SECRET", "message_truncated": true, "default_text": "SECRET"});
    let gone = json!({"omitted": "content"});
    let mut reported = Vec::new();
    for (name, (_, _, definition)) in operations(&spec).unwrap() {
        let mut reports = false;
        Field::answer(&spec, &definition, 200)
            .each_named(&mut |path, _| reports |= path == ".dialog");
        if reports {
            assert_eq!(
                withheld(&name, &json!({"dialog": dialog}))["dialog"],
                json!({"kind": "prompt", "title": "owned.example says",
                    "message": gone, "message_truncated": true, "default_text": gone}),
                "{name}"
            );
            reported.push(name);
        }
    }
    assert_eq!(
        reported,
        [
            "browser_action",
            "get_browser_screenshot",
            "get_browser_snapshot",
            "get_browser_tabs",
            "get_native_console",
            "session_action"
        ]
    );
}

/// What this program says about an answer comes whole, however long it is.
#[test]
fn a_sentence_of_this_program_comes_through_whole() {
    let said = "The index is behind the store. ".repeat(12);
    let row = json!({"source_unavailable": said, "handler_keys": said});
    for (tool, answer) in [
        ("get_requests", json!({"incomplete": said})),
        (
            "get_recording_dispatchers",
            json!({"incomplete": said, "more": said, "artifact_lookup_error": said,
                "dispatchers": [row]}),
        ),
        ("browser_action", json!({"unconfirmed": said, "note": said})),
        ("get_browser_tabs", json!({"note": said})),
        ("session_action", json!({"unconfirmed": said})),
        (
            "get_session_completeness",
            json!({"recording": {"verdict_rests_on": said}}),
        ),
        (
            "list_recording_streams",
            json!({"recording": {"verdict_rests_on": said}}),
        ),
    ] {
        assert_eq!(withheld(tool, &answer), answer, "{tool}");
    }
}

/// Every answer field whose name reads as content says in the contract
/// whether it is. The name alone decides only for a field nobody declared,
/// and no such field may ship.
#[test]
fn every_content_named_answer_field_is_declared() {
    let spec = specification().unwrap();
    let mut undeclared = std::collections::BTreeSet::new();
    let content_reads = super::super::admission::content_operations(&spec);
    for (name, (_, _, definition)) in operations(&spec).unwrap() {
        if content_reads.contains(&name) {
            continue;
        }
        Field::answer(&spec, &definition, 200).each_named(&mut |path, field| {
            let named = path.rsplit('.').next().unwrap_or("").replace("[]", "");
            let doubtful = field.can_be("string") && content_string_name(&named)
                || field.can_be("number") && content_number_name(&named);
            if doubtful && field.content().is_none() && !field.lists_values() {
                undeclared.insert(format!("{name} {path}"));
            }
        });
    }
    assert!(
        undeclared.is_empty(),
        "declare x-reb-content on each of these in protocol/openapi.json: {undeclared:#?}"
    );
}
