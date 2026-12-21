//! One spelling out, whatever JSON spelling came in, and a cause for each
//! rule Brave would refuse in silence.
use super::{NativeProbeFile::*, *};
use serde_json::json;

const ADAPTER: &str = include_str!("../../../../tools/quickjs-native-fixture/adapter.json");

fn adapter() -> Value {
    serde_json::from_str(ADAPTER).unwrap()
}
/// The fixture adapter as the two-site version 2 form.
fn two_sites(first: u64, second: u64) -> Value {
    let one = adapter();
    let mut site = one.clone();
    for key in ["version", "sample_limit", "module_sha256"] {
        site.as_object_mut().unwrap().remove(key);
    }
    let at = |function: u64, offset: u64| {
        let mut site = site.clone();
        site["function_index"] = json!(function);
        site["dispatch_module_offset"] = json!(offset);
        site
    };
    json!({"version":2,"sample_limit":one["sample_limit"],"module_sha256":one["module_sha256"],
        "sites":[at(first, 100), at(second, 200)]})
}
fn sites() -> Value {
    json!({"version":1,"sites":[{"anchor_offset":120,"artifact_id":"12","artifact_sha256":"a".repeat(64),
        "byte_offset":118,"shape":"switch","source_length":456,"source_sha256":"b".repeat(64)}]})
}
fn refused(kind: NativeProbeFile, document: &Value) -> String {
    canonical(kind, document.to_string().as_bytes()).unwrap_err()
}

#[test]
fn every_spelling_becomes_the_one_brave_accepts() {
    let exact = ADAPTER.trim_end();
    for spelling in [
        exact.to_owned(),
        format!("{exact}\n"),
        format!("\r\n {exact}\r\n\n"),
        serde_json::to_string_pretty(&adapter()).unwrap(),
        // The version first, as a person writes it.
        exact
            .replacen('{', "{\"version\":1,", 1)
            .replace(",\"version\":1}", "}"),
    ] {
        let bytes = canonical(GuestAdapter, spelling.as_bytes()).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), exact, "{spelling}");
    }
    let file = format!("{}\n", serde_json::to_string_pretty(&sites()).unwrap());
    assert_eq!(
        canonical(JsDispatchSites, file.as_bytes()).unwrap(),
        sites().to_string().into_bytes()
    );
    assert!(canonical(GuestAdapter, two_sites(4, 9).to_string().as_bytes()).is_ok());
}

#[test]
fn a_broken_adapter_names_its_cause() {
    for text in [
        "",
        "{",
        "[]",
        "\u{feff}{}",
        &ADAPTER.replacen("\"version\":1", "\"version\":1,\"version\":1", 1),
        &ADAPTER.replacen("\"version\":1", "\"version\":1.0", 1),
    ] {
        assert_eq!(
            canonical(GuestAdapter, text.as_bytes()).unwrap_err(),
            "is not one JSON object with unique keys and whole numbers",
            "{text}"
        );
    }
    assert_eq!(
        refused(GuestAdapter, &json!({})),
        "needs \"version\" 1 or 2"
    );
    let mut wrong = adapter();
    wrong["opcode"]["width"] = json!(3);
    assert!(refused(GuestAdapter, &wrong).starts_with("is not valid at /opcode/width: 3 "));
    let mut missing = adapter();
    missing.as_object_mut().unwrap().remove("pc");
    assert!(refused(GuestAdapter, &missing).contains("\"pc\""));
    let mut imports = adapter();
    imports["import_call_offsets"] = json!([30, 20]);
    assert!(refused(GuestAdapter, &imports).contains("import_call_offsets in rising order"));
    for (first, second) in [(9, 4), (4, 4)] {
        assert!(refused(GuestAdapter, &two_sites(first, second)).contains("rising function_index"));
    }
    let long = format!("{ADAPTER}{}", " ".repeat(8192));
    assert_eq!(
        canonical(GuestAdapter, long.as_bytes()).unwrap_err(),
        "is longer than 8192 bytes"
    );
}

#[test]
fn broken_dispatch_sites_name_their_cause() {
    let with = |key: &str, value: Value| {
        let mut document = sites();
        document["sites"][0][key] = value;
        refused(JsDispatchSites, &document)
    };
    assert!(with("anchor_offset", json!(456)).contains("not below source_length"));
    assert!(with("artifact_id", json!("99999999999999999999")).contains("largest artifact ID"));
    // The schema admits 32 unsigned bits; the browser's reader does not.
    assert!(with("source_length", json!(2_147_483_648_u64)).contains("above 2147483647"));
    assert!(with("shape", json!("loop")).starts_with("is not valid at /sites/0/shape: "));
    let mut twice = sites();
    let site = twice["sites"][0].clone();
    twice["sites"].as_array_mut().unwrap().push(site);
    assert!(refused(JsDispatchSites, &twice).starts_with("is not valid at /sites/1: an earlier"));
}

/// The launcher's form of a file for a browser that refuses the shapes V8 patch
/// 0034 added: the sites it knows, unchanged, or a cause when none is left.
#[test]
fn call_sites_leave_out_every_read_and_ladder() {
    let mut document = sites();
    let site = document["sites"][0].clone();
    let mut shaped = |shape: &str, anchor: u64| {
        let mut site = site.clone();
        site["shape"] = json!(shape);
        site["anchor_offset"] = json!(anchor);
        document["sites"].as_array_mut().unwrap().push(site);
    };
    shaped("indexed-read", 130);
    shaped("indexed-call", 140);
    shaped("compare-chain", 150);
    let text = document.to_string();
    let all = canonical(JsDispatchSites, text.as_bytes()).unwrap();
    let all: Value = serde_json::from_slice(&all).unwrap();
    assert_eq!(all, document);
    let kept = canonical(JsDispatchCallSites, text.as_bytes()).unwrap();
    let kept: Value = serde_json::from_slice(&kept).unwrap();
    assert_eq!(
        kept["sites"],
        json!([document["sites"][0], document["sites"][2]])
    );
    document["sites"][0]["shape"] = json!("indexed-read");
    document["sites"][2]["shape"] = json!("indexed-read");
    assert_eq!(
        refused(JsDispatchCallSites, &document),
        "names no switch or indexed-call site"
    );
}

#[test]
fn the_prepared_file_is_private_and_the_input_unchanged() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("adapter.json");
    let output = root.path().join("copy.json");
    let written = format!("{}\n", ADAPTER.trim_end());
    std::fs::write(&input, &written).unwrap();
    prepare(GuestAdapter, &input, &output).unwrap();
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        ADAPTER.trim_end()
    );
    assert_eq!(std::fs::read_to_string(&input).unwrap(), written);
    let mode = std::fs::metadata(&output).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::remove_file(&output).unwrap();
    std::fs::write(&input, "{}").unwrap();
    assert!(prepare(GuestAdapter, &input, &output).is_err());
    assert!(!output.exists(), "A refused file leaves no copy");
    assert!(
        prepare(GuestAdapter, &root.path().join("none"), &output)
            .unwrap_err()
            .starts_with("cannot be read: ")
    );
}
