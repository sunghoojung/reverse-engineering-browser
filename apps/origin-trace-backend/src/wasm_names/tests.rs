//! Tests of researcher names: both document versions, the refusals the UI
//! shares, integer and byte bounds, joins, and the narrow workspace write.
use super::*;
use crate::workspace::Kind;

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
    let names = names_of(&library(&value.to_string()));
    assert_eq!(names.status, Status::Ready);
    assert_eq!(names.function(SHA, 5), Some("encode_payload"));
    assert_eq!(names.function(SHA, 4), None);
    assert_eq!(key(SHA, 5), format!("wasm-function:{SHA}:5"));
    let member = names.module_member(SHA, 5);
    assert_eq!(
        member["functions"],
        json!([]),
        "Index 5 is outside a 5-function module"
    );
    assert_eq!(
        names.module_member(SHA, 6)["functions"],
        json!([[5, "encode_payload"]])
    );
}

#[test]
fn version_one_still_reads_and_refusals_match_the_ui() {
    let v1 = json!({"document_kind":KIND,"contract_version":1,"scope":"local-analyst-library","requests":[],"artifacts":[],"vm_programs":[]});
    assert_eq!(names_of(&library(&v1.to_string())).status, Status::Ready);
    let mut with_modules = v1.clone();
    with_modules["wasm_modules"] = json!([]);
    assert_eq!(
        names_of(&library(&with_modules.to_string())).status,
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
            names_of(&library(&bad.to_string())).status,
            Status::Malformed,
            "{bad}"
        );
    }
    let duplicate = doc(json!([]))
        .to_string()
        .replace("\"requests\"", "\"requests\":[],\"r\\u0065quests\"");
    assert_eq!(
        names_of(&library(&duplicate)).status,
        Status::Malformed,
        "Escaped duplicates are refused"
    );
    let names = names_of(&json!({"generation":1,"files":[]}));
    assert_eq!(names.status, Status::None);
    let two = json!({"generation":1,"files":[
        {"id":1,"folder_id":1,"name":"a.reb-names.json","kind":"scratchpad","language":"json","content":"{}"},
        {"id":2,"folder_id":1,"name":"b.reb-names.json","kind":"scratchpad","language":"json","content":"{}"}]});
    assert_eq!(names_of(&two).status, Status::Ambiguous);
}

// Shared with tools/check-wasm-function-names.mjs: a fraction or exponent
// is refused even where it equals an integer, as the UI refuses it.
#[test]
fn numbers_are_integers_written_as_integers() {
    let text = doc(json!([{"sha256":SHA,"functions":[{"function":5,"name":"encode_payload"}]}]))
        .to_string();
    assert_eq!(names_of(&library(&text)).status, Status::Ready);
    for (from, to) in [
        ("\"function\":5", "\"function\":5.0"),
        ("\"contract_version\":2", "\"contract_version\":2.0"),
        ("\"function\":5", "\"function\":5e0"),
    ] {
        assert!(text.contains(from), "{from}");
        assert_eq!(
            names_of(&library(&text.replace(from, to))).status,
            Status::Malformed,
            "{to}"
        );
    }
    let digits = text.replace("encode_payload", "1.5e3 is text");
    assert_eq!(
        names_of(&library(&digits)).status,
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
    let names = names_of(&library(&value.to_string()));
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
}

#[test]
fn the_narrow_write_preserves_other_files_and_refuses_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path().join("analyst.json"), Kind::Analyst);
    let notes = json!({"action":"replace_local_analyst_workspace","expected_generation":0,
        "folders":[{"id":1,"name":"Analyst Workspace","parent_id":null}],
        "files":[{"id":7,"folder_id":1,"name":"notes.md","kind":"scratchpad","language":"markdown","content":"keep me"}]});
    store.replace(&notes).unwrap();
    let set = |name: &str, expected: Option<Value>| {
        let mut request =
            json!({"action":"set_wasm_function_name","sha256":SHA,"function":3,"name":name});
        if let Some(expected) = expected {
            request["expected_name"] = expected;
        }
        set_function_name(&store, &request)
    };
    let result = set("  encode_payload ", Some(Value::Null)).unwrap();
    assert_eq!(result["name"], "encode_payload");
    assert_eq!(result["changed"], true);
    let library = store.load().unwrap();
    assert_eq!(library["files"].as_array().unwrap().len(), 2);
    assert!(
        library["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["content"] == "keep me")
    );
    let names = names_of(&library);
    assert_eq!(names.function(SHA, 3), Some("encode_payload"));
    assert_eq!(set("encode_payload", None).unwrap()["changed"], false);
    let error = set("other", Some(Value::Null)).unwrap_err();
    assert_eq!(error.status, 409);
    assert!(set("bad\u{0007}", None).is_err());
    // A UI save landing between the read and the replace is not lost.
    let before = store.load().unwrap();
    let racing = set_function_name_with(
        &store,
        &json!({"action":"set_wasm_function_name","sha256":SHA,"function":4,"name":"agent"}),
        || {
            let library = store.load().unwrap();
            let mut files: Vec<Value> = library["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(projection)
                .collect();
            files.push(json!({"id":99,"folder_id":1,"name":"ui.md","kind":"scratchpad","language":"markdown","content":"saved by the UI"}));
            store
                .replace(&json!({"action":"replace_local_analyst_workspace",
                    "expected_generation":library["generation"],"folders":library["folders"],"files":files}))
                .unwrap();
        },
    );
    assert_eq!(
        racing.unwrap_err().status,
        409,
        "The stale generation is refused"
    );
    let after = store.load().unwrap();
    assert_eq!(
        after["generation"],
        before["generation"].as_u64().unwrap() + 1,
        "Only the UI save landed"
    );
    assert!(
        after["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["content"] == "saved by the UI")
    );
    assert_eq!(
        names_of(&after).function(SHA, 4),
        None,
        "The agent write did not overwrite it"
    );
    let cleared = set("", Some(json!("encode_payload"))).unwrap();
    assert_eq!(cleared["name"], Value::Null);
    assert_eq!(cleared["previous_name"], "encode_payload");
    let library = store.load().unwrap();
    let file = library["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == FILE_NAME)
        .unwrap();
    let saved: Value = serde_json::from_str(file["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        saved["contract_version"], 1,
        "No Wasm names left: version 1 again"
    );
    assert!(saved.get("wasm_modules").is_none());
}
