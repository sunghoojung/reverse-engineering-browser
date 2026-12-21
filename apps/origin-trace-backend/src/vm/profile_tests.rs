//! Tests for the detection profile identity and older-profile compatibility.
use super::*;

#[test]
fn handler_recovery_requirement_has_distinct_profile_and_accepts_older_profiles() {
    let current = current_profile();
    assert_eq!(current_producer()["version"], "1.17.0");
    assert_eq!(current["javascript_likely_vm_requires_handlers"], true);
    let mut historical = current.clone();
    historical
        .as_object_mut()
        .unwrap()
        .remove("javascript_likely_vm_requires_handlers");
    // The pinned digest is the version 2 profile that preceded both,
    // which still had the record and graph limits producer 1.11.0 removed
    // and the input limits producer 1.12.0 removed.
    historical["javascript_scoring_version"] = json!(2);
    let limits = historical["limits"].as_object_mut().unwrap();
    for (name, value) in [
        ("max_artifact_bytes", 16777216),
        ("max_artifact_records", 10000),
        ("max_event_records", 100000),
        ("max_graph_edges", 1024),
        ("max_js_function_regions", 4096),
        ("max_js_matches_per_rule", 32),
        ("max_js_region_work_bytes", 67108864),
        ("max_wasm_functions", 100000),
        ("max_wasm_instructions", 1000000),
        ("max_wasm_sections", 128),
        ("max_wasm_section_bytes", 2097152),
    ] {
        limits.insert(name.into(), json!(value));
    }
    assert_eq!(
        digest(&historical).unwrap(),
        "61900fb0d5f5e7b8db28d67086c4e2648aca6a604c1fd2ef509941e95c974824"
    );
    assert_ne!(digest(&current).unwrap(), digest(&historical).unwrap());
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::validator_for(&schema["$defs"]["profile"]).unwrap();
    validator.validate(&current).unwrap();
    validator.validate(&historical).unwrap();
    historical
        .as_object_mut()
        .unwrap()
        .remove("javascript_scoring_version");
    validator.validate(&historical).unwrap();
}
