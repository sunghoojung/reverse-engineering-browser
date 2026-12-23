//! Tests of researcher names: both versions of the evidence-names document,
//! the refusals the UI shares, integer and byte bounds, and the joins.
use super::*;
use document::validate;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn doc(modules: Value) -> Value {
    json!({"document_kind":KIND,"contract_version":2,"scope":"local-analyst-library",
        "requests":[],"artifacts":[],"vm_programs":[],"wasm_modules":modules})
}
fn library(content: &str) -> Value {
    json!({"generation":3,"files":[{"id":1,"folder_id":1,"name":FILE_NAME,"kind":"scratchpad","language":"json","content":content}]})
}

#[test]
fn version_two_names_follow_sha_and_index() {
    let value = doc(json!([{"sha256":SHA,"functions":[{"function":5,"name":"encode_payload"}]}]));
    let legacy = legacy_of(&library(&value.to_string()));
    assert_eq!(legacy.status, Status::Ready);
    assert_eq!(
        legacy.each().collect::<Vec<_>>(),
        [(SHA, 5, "encode_payload")]
    );
    assert_eq!(key(SHA, 5), format!("wasm-function:{SHA}:5"));
    let names = test_names(value["wasm_modules"].clone());
    let member = names.module_member(SHA, 5, &[]);
    assert_eq!(
        member["functions"],
        json!([]),
        "Index 5 is outside a 5-function module"
    );
    assert_eq!(
        names.module_member(SHA, 6, &[])["functions"],
        json!([[5, "encode_payload"]])
    );
}

/// A module with more names than one page: the first ones in order with a
/// cursor to the rest, or the ones a function's own rows need.
#[test]
fn names_past_one_page_are_paged_or_picked_never_silently_cut() {
    let functions: Vec<Value> = (0..5_000)
        .map(|index| json!({"function": index, "name": format!("f{index}")}))
        .collect();
    let names = test_names(json!([{"sha256": SHA, "functions": functions}]));
    let member = names.module_member(SHA, 5_000, &[]);
    assert_eq!(member["functions"].as_array().unwrap().len(), PAGE_NAMES);
    assert_eq!(member["total"], 5_000);
    assert_eq!(member["next_after"], PAGE_NAMES - 1);
    let member = names.module_member(SHA, 5_000, &[4_321, 7]);
    assert_eq!(member["functions"], json!([[7, "f7"], [4_321, "f4321"]]));
    assert_eq!(member["total"], 5_000);
    assert_eq!(member["next_after"], Value::Null);
    // The widest names the rules allow still leave a read its room.
    let functions: Vec<Value> = (0..500)
        .map(|index| json!({"function": index, "name": "\"".repeat(MAX_CHARACTERS)}))
        .collect();
    let names = test_names(json!([{"sha256": SHA, "functions": functions}]));
    let member = names.module_member(SHA, 500, &[]);
    let pretty = serde_json::to_string_pretty(&member).unwrap();
    assert!(pretty.len() < PAGE_BYTES + 1024, "{}", pretty.len());
    assert!(member["next_after"].is_number());
}

#[test]
fn version_one_still_reads_and_refusals_match_the_ui() {
    let v1 = json!({"document_kind":KIND,"contract_version":1,"scope":"local-analyst-library","requests":[],"artifacts":[],"vm_programs":[]});
    assert_eq!(legacy_of(&library(&v1.to_string())).status, Status::Ready);
    let mut with_modules = v1.clone();
    with_modules["wasm_modules"] = json!([]);
    assert_eq!(
        legacy_of(&library(&with_modules.to_string())).status,
        Status::Malformed,
        "Version 1 is closed: wasm_modules needs version 2"
    );
    for bad in [
        doc(json!([{"sha256":SHA,"functions":[]}])),
        doc(json!([{"sha256":SHA,"functions":[{"function":1,"name":" x"}]}])),
        doc(json!([{"sha256":SHA,"functions":[{"function":1,"name":"a\u{202e}b"}]}])),
        doc(json!([{"sha256":SHA,"functions":[{"function":4294967296u64,"name":"x"}]}])),
        doc(
            json!([{"sha256":SHA,"functions":[{"function":1,"name":"x"},{"function":1,"name":"y"}]}]),
        ),
        doc(
            json!([{"sha256":SHA,"functions":[{"function":1,"name":"x"}]},{"sha256":SHA,"functions":[{"function":2,"name":"y"}]}]),
        ),
        doc(json!([{"sha256":SHA.to_uppercase(),"functions":[{"function":1,"name":"x"}]}])),
        doc(json!([{"sha256":SHA,"functions":[{"function":1,"name":"x","note":"n"}]}])),
        doc(json!([{"sha256":SHA,"functions":[{"function":1,"name":"x".repeat(81)}]}])),
    ] {
        assert_eq!(
            legacy_of(&library(&bad.to_string())).status,
            Status::Malformed,
            "{bad}"
        );
    }
    let duplicate = doc(json!([]))
        .to_string()
        .replace("\"requests\"", "\"requests\":[],\"r\\u0065quests\"");
    assert_eq!(
        legacy_of(&library(&duplicate)).status,
        Status::Malformed,
        "Escaped duplicates are refused"
    );
    let names = legacy_of(&json!({"generation":1,"files":[]}));
    assert_eq!(names.status, Status::None);
    let two = json!({"generation":1,"files":[
        {"id":1,"folder_id":1,"name":"a.reb-names.json","kind":"scratchpad","language":"json","content":"{}"},
        {"id":2,"folder_id":1,"name":"b.reb-names.json","kind":"scratchpad","language":"json","content":"{}"}]});
    assert_eq!(legacy_of(&two).status, Status::Ambiguous);
}

// Shared with tools/check-wasm-function-names.mjs: a fraction or exponent
// is refused even where it equals an integer, as the UI refuses it.
#[test]
fn numbers_are_integers_written_as_integers() {
    let text = doc(json!([{"sha256":SHA,"functions":[{"function":5,"name":"encode_payload"}]}]))
        .to_string();
    assert_eq!(legacy_of(&library(&text)).status, Status::Ready);
    for (from, to) in [
        ("\"function\":5", "\"function\":5.0"),
        ("\"contract_version\":2", "\"contract_version\":2.0"),
        ("\"function\":5", "\"function\":5e0"),
    ] {
        assert!(text.contains(from), "{from}");
        assert_eq!(
            legacy_of(&library(&text.replace(from, to))).status,
            Status::Malformed,
            "{to}"
        );
    }
    let digits = text.replace("encode_payload", "1.5e3 is text");
    assert_eq!(
        legacy_of(&library(&digits)).status,
        Status::Ready,
        "Digits inside strings are text"
    );
}

#[test]
fn the_count_and_byte_bounds_are_exact() {
    let functions: Vec<Value> = (0..500).map(|i| json!({"function":i,"name":"n"})).collect();
    assert!(validate(&doc(json!([{"sha256":SHA,"functions":functions}]))).is_some());
    let functions: Vec<Value> = (0..501).map(|i| json!({"function":i,"name":"n"})).collect();
    assert!(validate(&doc(json!([{"sha256":SHA,"functions":functions}]))).is_none());
    let functions: Vec<Value> = (0..400)
        .map(|i| json!({"function":i,"name":"n".repeat(80)}))
        .collect();
    assert!(
        validate(&doc(json!([{"sha256":SHA,"functions":functions}]))).is_none(),
        "Over 32 KiB"
    );
}

#[test]
fn joins_add_beside_and_never_replace() {
    let value = doc(json!([{"sha256":SHA,"functions":[{"function":1,"name":"encode_payload"}]}]));
    let names = test_names(value["wasm_modules"].clone());
    let mut inspection = json!({"sha256":SHA,"imported_functions":1,"defined_functions":1,"rows":[
        {"kind":"function","function_index":1,"text":"func 1 (type 0)"},
        {"kind":"instruction","function_index":1,"text":"call"},
        {"kind":"instruction","function_index":0,"target_function_index":1,"text":"call"}]});
    annotate_inspection(&mut inspection, &names);
    assert_eq!(inspection["rows"][0]["analyst_name"], "encode_payload");
    assert_eq!(inspection["rows"][0]["text"], "func 1 (type 0)");
    assert!(
        inspection["rows"][1].get("analyst_name").is_none(),
        "Body rows stay unnamed"
    );
    assert_eq!(
        inspection["rows"][2]["target_analyst_name"],
        "encode_payload"
    );
    assert_eq!(
        inspection["analyst_names"]["functions"],
        json!([[1, "encode_payload"]])
    );
    let text = append_members("{\"a\":1}".into(), &[("analyst_name", json!("x"))]);
    assert_eq!(text, "{\"a\":1,\"analyst_name\":\"x\"}");
    let mut stack = json!({"frames":[{"kind":"wasm","module_sha256":SHA,"function_index":1}],
        "task_segments":[{"frames":[{"kind":"wasm","module_sha256":SHA,"function_index":2}]}]});
    annotate_request_stack(&mut stack, &names);
    assert_eq!(stack["frames"][0]["analyst_name"], "encode_payload");
    assert!(
        stack["task_segments"][0]["frames"][0]
            .get("analyst_name")
            .is_none()
    );
    assert_eq!(stack["analyst_names"]["joined"], 1);
    // A request without a stack has no frames, and is given none.
    let mut none = json!({"status": "not_recorded"});
    annotate_request_stack(&mut none, &names);
    assert_eq!(
        none.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["analyst_names", "status"]
    );
}
