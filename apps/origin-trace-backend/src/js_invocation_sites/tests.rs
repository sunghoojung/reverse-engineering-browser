//! Site computation against the shared Python cases, the exact file forms,
//! the saved set, resolution and retained versions.
use super::resolve::{context, positions};
use super::store::labels_path;
use super::*;
use reb_js_lexer::invocation_site::Index;
use serde_json::json;
use std::path::Path;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tools/fixtures/native-js-invocation/site-cases.json"
    ))
    .unwrap()
}

fn case_bytes(case: &Value) -> Vec<u8> {
    match case["source_hex"].as_str() {
        Some(hex) => hex::decode(hex).unwrap(),
        None => case["source"].as_str().unwrap().as_bytes().to_vec(),
    }
}

#[test]
fn site_computation_matches_the_shared_python_cases() {
    let fixture = fixture();
    assert_eq!(fixture["format"], "reb-native-js-invocation-site-cases-v1");
    let mut computed = std::collections::BTreeMap::new();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let result = site(
            &case_bytes(case),
            case["artifact_id"].as_str().unwrap(),
            case["byte_offset"].as_u64().unwrap() as usize,
        );
        match (&result, case["error"].as_str()) {
            (Ok(site), None) => {
                assert_eq!(site.value(), case["site"], "{name}");
                computed.insert(name.to_owned(), site.clone());
            }
            (Err(error), Some(kind)) => assert_eq!(error.kind(), kind, "{name}"),
            _ => panic!("{name}: {result:?}"),
        }
    }
    for entry in fixture["files"].as_array().unwrap() {
        let name = entry["name"].as_str().unwrap();
        let sites = entry["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|case| computed[case.as_str().unwrap()].clone())
            .collect::<Vec<_>>();
        match (sites_file(&sites), entry["error"].as_str()) {
            (Ok(text), None) => {
                assert_eq!(text, entry["file"].as_str().unwrap(), "{name}");
                assert_eq!(parse_sites_file(&text), Some(sites), "{name}");
            }
            (Err(error), Some(kind)) => assert_eq!(error.kind(), kind, "{name}"),
            (result, _) => panic!("{name}: {result:?}"),
        }
    }
}

#[test]
fn a_site_file_is_accepted_only_in_its_exact_canonical_form() {
    let fixture = fixture();
    let file = fixture["files"][0]["file"].as_str().unwrap();
    assert!(parse_sites_file(file).is_some());
    let pretty =
        serde_json::to_string_pretty(&serde_json::from_str::<Value>(file).unwrap()).unwrap();
    for bad in [
        pretty.as_str(),
        &file.replace("\"version\":1", "\"version\":2"),
        &file.replace("function-entry", "dispatch"),
        &file.replacen("\"anchor_offset\":", "\"extra\":1,\"anchor_offset\":", 1),
        "",
        "{}",
    ] {
        assert!(parse_sites_file(bad).is_none(), "{bad}");
    }
}

#[test]
fn a_slot_table_keeps_slot_order_and_is_accepted_only_in_canonical_form() {
    let fixture = fixture();
    let file = fixture["files"][0]["file"].as_str().unwrap();
    let sites = parse_sites_file(file).unwrap();
    // Version 1 is a table whose slots are all armed.
    assert_eq!(
        parse_slot_table(file).unwrap(),
        sites
            .iter()
            .map(|site| (site.clone(), true))
            .collect::<Vec<_>>()
    );
    let slots = sites
        .iter()
        .enumerate()
        .map(|(index, site)| (site.clone(), index % 2 == 1))
        .collect::<Vec<_>>();
    let table = slot_table_file(&slots).unwrap();
    assert!(table.ends_with(r#"],"version":2}"#));
    assert!(table.starts_with(r#"{"sites":[{"anchor_offset":"#));
    assert!(table.contains(r#","armed":false,"artifact_id":"#));
    assert_eq!(parse_slot_table(&table).unwrap(), slots);
    // A slot table is not a version 1 file, and the empty table is valid.
    assert!(parse_sites_file(&table).is_none());
    assert_eq!(slot_table_file(&[]).unwrap(), r#"{"sites":[],"version":2}"#);
    assert_eq!(
        parse_slot_table(r#"{"sites":[],"version":2}"#),
        Some(Vec::new())
    );
    assert!(parse_slot_table(r#"{"sites":[],"version":1}"#).is_none());
    let pretty =
        serde_json::to_string_pretty(&serde_json::from_str::<Value>(&table).unwrap()).unwrap();
    for bad in [
        pretty.as_str(),
        &table.replacen("\"armed\":false", "\"armed\":0", 1),
        &table.replacen(",\"armed\":false", "", 1),
        &table.replace("\"version\":2", "\"version\":3"),
        &file.replace("\"version\":1", "\"version\":2"),
    ] {
        assert!(parse_slot_table(bad).is_none(), "{bad}");
    }
    let duplicate = [slots[0].clone(), (slots[0].0.clone(), false)];
    assert_eq!(slot_table_file(&duplicate), Err(SiteError::Duplicate));
}

fn saved(index: u32) -> Saved {
    Saved {
        site: Site {
            anchor_offset: index,
            artifact_id: "12".into(),
            artifact_sha256: "a".repeat(64),
            byte_offset: index,
            source_length: 1000,
            source_sha256: "b".repeat(64),
        },
        label: format!("f{index}"),
        source_url: Some("https://example.test/glue.js".into()),
        session_id: Some("7".into()),
    }
}

#[test]
fn the_saved_set_is_unique_private_and_exact_past_the_old_256() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app/js-invocation-sites-v1.json");
    let store = Store::new(path.clone());
    assert!(store.load().unwrap().is_empty());
    // No fixed count: the only bound is the browser's shared memory
    // region, millions of sites.
    assert_eq!(SITE_LIMIT, 48_806_446);
    for index in 0..300 {
        store.add(saved(index)).unwrap();
    }
    let duplicate = store.add(saved(3)).unwrap_err();
    assert_eq!(
        (
            duplicate.status,
            duplicate.message.contains("already saved")
        ),
        (409, true)
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&labels_path(&path)), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    let text = std::fs::read_to_string(&path).unwrap();
    let sites = parse_sites_file(&text).expect("the browser's exact format");
    assert_eq!(sites.len(), 300);
    assert!(text.len() > 64 * 1024);
    let loaded = store.load().unwrap();
    assert_eq!(
        (loaded[3].clone(), loaded[299].clone()),
        (saved(3), saved(299))
    );
    assert_eq!(store.remove(&"b".repeat(64), 3).unwrap().len(), 299);
    assert_eq!(store.remove(&"b".repeat(64), 3).unwrap_err().status, 404);
    // A lost sidecar never loses a site, only its label.
    std::fs::remove_file(labels_path(&path)).unwrap();
    assert_eq!(store.load().unwrap()[0].label, "Unlabeled function");
    assert_eq!(store.clear().unwrap(), 299);
    assert!(!path.exists() && !labels_path(&path).exists());
    assert!(store.load().unwrap().is_empty());
    // An invalid site file is reported, and clearing repairs it.
    std::fs::write(&path, "{\"sites\":[]}").unwrap();
    assert_eq!(store.load().unwrap_err().status, 500);
    assert_eq!(store.clear().unwrap(), 0);
    assert!(store.load().unwrap().is_empty());
}

fn worker(source: &str, target: &Target) -> Value {
    let raw = source.as_bytes();
    let request = json!({"source": indexed_text(raw).unwrap()});
    // The fixture stands in for the worker with what it would return.
    let anchor = source
        .find("(aGh")
        .map(|n| n - if raw.starts_with(BOM) { 3 } else { 0 });
    match target {
        Target::Name(_) => {
            json!({"schema":"reb-invocation-site-worker-v1","ok":true,"error":null,
            "source_bytes":request["source"].as_str().unwrap().len(),
            "matches":[{"kind":"function","anchor_byte":anchor,"start":anchor.unwrap()-8,"end":anchor.unwrap()+20,"binding":"window.hsw","unsupported":null}],
            "match_count":1,"related":[],"related_count":0,"selected":null,"reason":null})
        }
        Target::Offset(_) => {
            json!({"schema":"reb-invocation-site-worker-v1","ok":true,"error":null,
            "source_bytes":request["source"].as_str().unwrap().len(),
            "matches":[],"match_count":0,"related":[],"related_count":0,"reason":null,
            "selected":{"kind":"arrow","anchor_byte":null,"start":1,"end":5,"binding":"a","unsupported":"arrow_bare_parameter"}})
        }
    }
}

#[test]
fn a_resolution_names_one_site_or_refuses_with_a_reason() {
    let source = "\u{feff}var a='é';\nwindow.hsw=function(aGh,jR,qN){return aGh};";
    let raw = source.as_bytes();
    let artifact = json!({"artifact_id":"12","session_id":"7","kind":"javascript","url":"https://example.test/glue.js","sha256":hex::encode(Sha256::digest(raw))});
    let target = Target::Name("window.hsw".into());
    let response = worker(source, &target);
    validate_worker(raw, &target, &response).unwrap();
    let document = resolution(raw, &artifact, &target, &response, None, &[], NEXT_CAPTURE).unwrap();
    assert_eq!(document["status"], "resolved", "{document}");
    assert_eq!(document["label"], "window.hsw");
    let anchor = source.find("(aGh").unwrap();
    assert_eq!(document["site"], site(raw, "12", anchor).unwrap().value());
    assert_eq!(document["function"]["byte_offset"], anchor);
    assert_eq!(
        (
            document["function"]["line"].as_u64(),
            document["function"]["column"].as_u64()
        ),
        (Some(2), Some(20))
    );
    assert!(
        document["function"]["context"]
            .as_str()
            .unwrap()
            .contains("window.hsw=function(aGh")
    );
    let saved = saved_from(&document, &artifact).unwrap();
    assert_eq!(
        saved.source_url.as_deref(),
        Some("https://example.test/glue.js")
    );
    let again = resolution(
        raw,
        &artifact,
        &target,
        &response,
        Some("hsw entry"),
        std::slice::from_ref(&saved),
        NEXT_CAPTURE,
    )
    .unwrap();
    assert_eq!(
        (again["saved"].as_bool(), again["label"].as_str()),
        (Some(true), Some("hsw entry"))
    );

    let arrow = "a=x=>x;";
    let target = Target::Offset(2);
    let response = worker(arrow, &target);
    validate_worker(arrow.as_bytes(), &target, &response).unwrap();
    let refused = resolution(
        arrow.as_bytes(),
        &artifact,
        &target,
        &response,
        None,
        &[],
        NEXT_CAPTURE,
    )
    .unwrap();
    assert_eq!(refused["status"], "refused");
    assert_eq!(refused["reason"], "unsupported_function");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("bare parameter")
    );
    assert!(refused["site"].is_null());

    // A reply whose anchor is not a `(` of this text is never trusted.
    let mut forged = worker(source, &Target::Name("hsw".into()));
    forged["matches"][0]["anchor_byte"] = json!(2);
    assert_eq!(
        validate_worker(raw, &Target::Name("hsw".into()), &forged)
            .unwrap_err()
            .status,
        502
    );
    let empty = Ok(Index::default());
    assert!(answer(raw, &Target::Offset(1), &empty).is_err());
    assert!(answer(raw, &Target::Offset(raw.len()), &empty).is_err());
    assert!(Target::from_fields(Some(&json!("1a")), None).is_err());
    assert!(Target::from_fields(Some(&json!("a")), Some(&json!(1))).is_err());
}

#[test]
fn candidate_positions_and_context_are_bounded_display_text() {
    let text = "x\n\u{1F600}ab(c)\t<b>";
    assert_eq!(positions(text, &[0, 2, 8]), vec![(1, 1), (2, 1), (2, 5)]);
    assert_eq!(context(text, 8), "😀ab(c) <b>");
    let long = format!("{}({})", "a".repeat(200), "b".repeat(200));
    let line = context(&long, 200);
    assert!(line.starts_with('…') && line.ends_with('…'));
    assert_eq!(line.chars().count(), 2 * CONTEXT_CHARS + 2);
}

#[test]
fn retained_versions_are_compared_by_bytes_then_by_script_text() {
    let entry = saved(1);
    let artifact = |id: &str, sha: &str, url: &str| json!({"artifact_id":id,"kind":"javascript","sha256":sha,"url":url});
    let url = "https://example.test/glue.js";
    let same = retained(&entry, &[artifact("4", &"a".repeat(64), "other")], |_| None);
    assert_eq!(
        (
            same["state"].as_str(),
            same["matching_artifact_id"].as_str()
        ),
        (Some("matches"), Some("4"))
    );
    let changed = retained(&entry, &[artifact("5", &"c".repeat(64), url)], |_| {
        Some("d".repeat(64))
    });
    assert_eq!(
        (
            changed["state"].as_str(),
            changed["other_version_artifact_id"].as_str()
        ),
        (Some("other_version"), Some("5"))
    );
    let bom_only = retained(&entry, &[artifact("6", &"c".repeat(64), url)], |_| {
        Some("b".repeat(64))
    });
    assert_eq!(bom_only["state"], "matches");
    assert_eq!(retained(&entry, &[], |_| None)["state"], "not_retained");
}

#[test]
fn a_script_with_a_lone_surrogate_names_no_site_and_says_why() {
    // The site key is the digest of strict UTF-8 text, as the shared cases
    // pin (`encoded-surrogate`); a lone surrogate's form is not that.
    let surrogate = b"var s = '\xED\xA0\x80'; f(1);";
    let message = indexed_text(surrogate).unwrap_err().to_string();
    assert!(message.contains("lone surrogate"), "{message}");
    let target = Target::Offset(3);
    let index = Err("unused".to_owned());
    let message = answer(surrogate, &target, &index).unwrap_err().to_string();
    assert!(message.contains("lone surrogate"), "{message}");
    // Other damage keeps the plain refusal.
    let message = indexed_text(b"f(\xFF)").unwrap_err().to_string();
    assert_eq!(message, "Artifact is not valid UTF-8 JavaScript");
}
