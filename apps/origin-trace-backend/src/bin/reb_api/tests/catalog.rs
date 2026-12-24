//! Operation discovery, descriptions and their components, actions, and the
//! read-only classification.
use super::*;

#[test]
fn read_only_classification_uses_effects_not_the_http_verb() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for id in [
        "get_health",
        "get_origin_trace",
        "get_events",
        "get_artifacts",
        "inspect_wasm",
        "get_wasm_functions",
        "get_wasm_function_graph",
        "get_wasm_runs",
        "get_wasm_run_memory",
        "get_wasm_identification",
        "get_wasm_pseudocode",
        "get_wasm_module_diff",
        "get_wasm_value_flow",
        "get_wasm_call_sites",
        "get_backend_map",
        "list_recording_streams",
        "get_recording_functions",
        "get_recording_steps",
        "get_recording_site_executions",
        "get_recording_dispatchers",
        "locate_recording_event",
        "get_recording_function_source",
        "get_vm_states",
        "get_vm_machine",
        "get_vm_program",
        "get_vm_steps",
        "get_vm_state",
        "get_vm_value",
        "trace_vm_value",
        "get_vm_pictures",
        "get_websocket",
        "get_websocket_messages",
        "get_websocket_message",
        "get_websocket_message_content",
        "get_recording_values",
        "validate_evidence_package",
        "export_evidence_package",
        "compare_evidence_packages",
        "compare_float32",
    ] {
        assert!(read_only_eligible(&spec, &ops[id].2), "{id}");
    }
    for id in [
        "capture_action",
        "analyst_action",
        "decoder_action",
        "native_console_action",
        "replace_api_collection",
        "get_native_console",
        "get_live_wasm",
        "live_wasm_action",
        "run_wasm_function",
        "vm_state_action",
        "get_vm_analysis",
        "get_source_facts",
        "list_source_fact_rows",
        "get_deobfuscation",
    ] {
        assert!(!read_only_eligible(&spec, &ops[id].2), "{id}");
    }
}

#[test]
fn read_only_classification_fails_closed_on_unknown_or_incomplete_metadata() {
    let spec = specification().unwrap();
    let operation = operations(&spec).unwrap()["get_health"].2.clone();
    let mut missing = operation.clone();
    missing.as_object_mut().unwrap().remove("x-reb-execution");
    assert!(!read_only_eligible(&spec, &missing));
    for field in [
        "kind",
        "effects",
        "state_dependent_effects",
        "uncertainties",
        "confirmations",
        "prerequisites",
        "notes",
        "sources",
    ] {
        let mut incomplete = operation.clone();
        incomplete["x-reb-execution"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(!read_only_eligible(&spec, &incomplete), "{field}");
    }
    for (field, value) in [
        ("effects", json!(["unreviewed-effect"])),
        ("effects", json!(null)),
        ("kind", json!("action-dependent")),
        ("uncertainties", json!(["unknown target behavior"])),
        (
            "state_dependent_effects",
            json!([{"effects":["filesystem-write"],"when":"cache miss"}]),
        ),
        (
            "confirmations",
            json!([{"field":"confirmed","value":true,"when":{}}]),
        ),
        (
            "state_dependent_confirmations",
            json!([{"field":"confirmed","value":true,"when":"a stored record is sensitive"}]),
        ),
        ("new_guard", json!(true)),
    ] {
        let mut unknown = operation.clone();
        unknown["x-reb-execution"][field] = value;
        assert!(!read_only_eligible(&spec, &unknown), "{field}");
    }
    for (field, value) in [
        ("version", json!(2)),
        ("advisory", json!(false)),
        ("automatic_retry", json!("allowed")),
        ("idempotence", json!(null)),
    ] {
        let mut unknown = spec.clone();
        unknown["x-reb-execution-policy"][field] = value;
        assert!(!read_only_eligible(&unknown, &operation), "{field}");
    }
    let mut unknown = spec.clone();
    unknown["components"]["schemas"]
        .as_object_mut()
        .unwrap()
        .remove("RebExecutionMetadata");
    assert!(!read_only_eligible(&unknown, &operation));
}

fn assert_self_contained(detail: &Value) {
    for reference in references(detail).unwrap() {
        assert!(
            detail
                .pointer(reference.strip_prefix('#').unwrap())
                .is_some(),
            "Unresolved reference in description: {reference}"
        );
    }
}

#[test]
fn every_description_includes_its_reachable_components() {
    let spec = specification().unwrap();
    for operation in operations(&spec).unwrap().values() {
        let detail = describe(&spec, operation, None).unwrap();
        assert_self_contained(&detail);
        assert_eq!(detail["operationId"], operation.2["operationId"]);
        assert_eq!(detail["requestBody"], operation.2["requestBody"]);
        assert_eq!(detail["responses"], operation.2["responses"]);
        assert_eq!(detail["x-max-body-bytes"], operation.2["x-max-body-bytes"]);
        assert_eq!(detail["x-reb-execution"], operation.2["x-reb-execution"]);
        assert_eq!(
            detail["x-reb-execution-policy"],
            spec["x-reb-execution-policy"]
        );
        assert!(
            detail["components"]["schemas"]
                .get("RebExecutionMetadata")
                .is_some()
        );
    }
    let health = describe(&spec, &operations(&spec).unwrap()["get_health"], None).unwrap();
    assert!(health["components"]["schemas"].get("Health").is_some());
    assert!(health["components"]["schemas"].get("Error").is_some());
    assert!(
        health["components"]["schemas"]
            .get("DebuggerAction")
            .is_none()
    );
    assert!(health.get("actions").is_none());
    assert!(health["requestBody"].is_null());
}

#[test]
fn evidence_package_discovery_is_self_contained_and_inert() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let operation = &ops["validate_evidence_package"];
    assert_eq!(operation.0, "POST");
    assert_eq!(operation.1, "/api/evidence/packages/validate");
    let detail = describe(&spec, operation, None).unwrap();
    assert_self_contained(&detail);
    // A package of any size is read; 2^53 - 1 is the unbounded marker.
    assert_eq!(detail["x-max-body-bytes"], 9007199254740991u64);
    assert_eq!(detail["x-reb-execution"]["effects"], json!(["analysis"]));
    assert_eq!(detail["x-reb-execution-policy"]["automatic_retry"], "never");
    assert!(detail.get("actions").is_none());
    assert_eq!(
        detail["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/EvidencePackage"
    );
    assert_eq!(
        detail["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/EvidencePackageValidationResult"
    );
    for name in [
        "EvidencePackage",
        "EvidencePackageValidationResult",
        "EvidencePackageEventMetadata",
        "EvidencePackageArtifactMetadata",
        "EvidencePackageRelationship",
        "EvidencePackageGap",
        "Error",
        "RebExecutionMetadata",
    ] {
        assert!(
            detail["components"]["schemas"].get(name).is_some(),
            "{name}"
        );
    }
    assert!(
        detail["components"]["schemas"]
            .get("DebuggerAction")
            .is_none()
    );
    assert!(describe(&spec, operation, Some("validate")).is_err());
}

#[test]
fn every_documented_action_can_be_described_without_a_server() {
    let spec = specification().unwrap();
    for operation in operations(&spec).unwrap().values() {
        let detail = describe(&spec, operation, None).unwrap();
        for action in detail["actions"].as_array().into_iter().flatten() {
            let name = action.as_str().unwrap();
            let selected = describe(&spec, operation, Some(name)).unwrap();
            assert_self_contained(&selected);
            assert_eq!(selected["action"], name);
            assert_eq!(selected["actions"], detail["actions"]);
            let variants =
                selected["requestBody"]["content"]["application/json"]["schema"]["oneOf"]
                    .as_array()
                    .unwrap();
            assert_eq!(variants.len(), 1);
            assert_eq!(
                resolve(&selected, &variants[0]).unwrap()["properties"]["action"]["const"],
                name
            );
            assert_eq!(selected["x-reb-execution"], detail["x-reb-execution"]);
            assert_eq!(
                selected["x-reb-selected-action-execution"],
                resolve(&selected, &variants[0]).unwrap()["x-reb-execution"]
            );
            assert_eq!(
                selected["x-reb-execution-policy"]["automatic_retry"],
                "never"
            );
        }
    }
}

#[test]
fn selected_native_action_keeps_constraints_and_mapped_response() {
    let mut spec = specification().unwrap();
    // Exercise optional response mapping without reviving a removed CDP route.
    spec["paths"]["/api/capture/actions"]["post"]["responses"]["200"]["content"]["application/json"]
        ["schema"] = json!({"oneOf":[{"$ref":"#/components/schemas/CaptureResult"}],"x-action-results":{"clear":{"$ref":"#/components/schemas/CaptureResult"}}});
    let ops = operations(&spec).unwrap();
    let operation = &ops["capture_action"];
    let detail = describe(&spec, operation, Some("clear")).unwrap();
    let request = &detail["requestBody"]["content"]["application/json"]["schema"]["oneOf"][0];
    assert_eq!(request["required"], json!(["action", "confirm"]));
    assert_eq!(request["properties"]["confirm"]["const"], true);
    let response = &detail["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(response["oneOf"].as_array().unwrap().len(), 1);
    assert_eq!(
        response["oneOf"][0]["$ref"],
        "#/components/schemas/CaptureResult"
    );
    assert_eq!(response["x-action-results"].as_object().unwrap().len(), 1);
    assert_eq!(detail["responses"]["409"], operation.2["responses"]["409"]);
    assert_eq!(detail["x-max-body-bytes"], 256);
    assert_self_contained(&detail);
}

#[test]
fn action_without_a_result_mapping_keeps_the_success_contract() {
    let spec = specification().unwrap();
    let operation = &operations(&spec).unwrap()["decoder_action"];
    let detail = describe(&spec, operation, Some("jwt_inspect")).unwrap();
    assert_eq!(detail["responses"], operation.2["responses"]);
    assert_self_contained(&detail);
}

#[test]
fn unknown_actions_fail_explicitly() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for id in ["capture_action", "get_health"] {
        assert!(
            describe(&spec, &ops[id], Some("not_an_action"))
                .unwrap_err()
                .contains("Unknown action")
        );
    }
    let mut spec = spec;
    let mut operation = ops["capture_action"].clone();
    operation.2["responses"]["200"]["content"]["application/json"]["schema"] =
        json!({"oneOf":[{"$ref":"#/components/schemas/CaptureResult"}],"x-action-results":{}});
    spec["components"]["schemas"]["CaptureAction"]["oneOf"][0]["x-result-schema"] =
        json!("#/components/schemas/CaptureResult");
    assert!(
        describe(&spec, &operation, Some("stop"))
            .unwrap_err()
            .contains("Missing response schema")
    );
}

#[test]
fn missing_or_unsupported_action_metadata_never_inherits_a_default() {
    for replacement in [Value::Null, json!({"kind": "operation"})] {
        let mut spec = specification().unwrap();
        let action = spec["components"]["schemas"]["CaptureAction"]["oneOf"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|v| v["properties"]["action"]["const"] == "stop")
            .unwrap();
        action["x-reb-execution"] = replacement;
        assert!(
            describe(
                &spec,
                &operations(&spec).unwrap()["capture_action"],
                Some("stop")
            )
            .unwrap_err()
            .contains("execution metadata")
        );
    }
    for policy in [
        Value::Null,
        json!({"version":2,"advisory":true,"automatic_retry":"never","idempotence":"unproven"}),
    ] {
        let mut spec = specification().unwrap();
        spec["x-reb-execution-policy"] = policy;
        assert!(
            describe(&spec, &operations(&spec).unwrap()["get_health"], None)
                .unwrap_err()
                .contains("execution policy")
        );
    }
}

#[test]
fn component_closure_retains_nested_and_recursive_pointers_once() {
    let spec = json!({"components": {"schemas": {
        "Node/~": {"$defs": {"node": {"type": "object", "properties": {
            "next": {"$ref": "#/components/schemas/Node~1~0/$defs/node"},
            "label": {"$ref": "#/components/schemas/Label"}
        }}}},
        "Label": {"type": "string"},
        "Unused": {"type": "integer"}
    }}});
    let mut detail = json!({"schema": {"$ref": "#/components/schemas/Node~1~0/$defs/node"}});
    include_components(&spec, &mut detail).unwrap();
    assert_eq!(
        detail["components"]["schemas"].as_object().unwrap().len(),
        2
    );
    assert_self_contained(&detail);
    assert_eq!(
        detail["components"]["schemas"]["Node/~"],
        spec["components"]["schemas"]["Node/~"]
    );
}

#[test]
fn malformed_and_missing_references_fail_instead_of_returning_partial_output() {
    let spec = json!({"components": {"schemas": {"Present": {"type": "string"}}}});
    for reference in [
        json!(false),
        json!("#/components/schemas/Missing"),
        json!("https://example.invalid/schema"),
        json!("#/paths"),
    ] {
        let mut detail = json!({"schema": {"$ref": reference}});
        assert!(include_components(&spec, &mut detail).is_err());
        assert!(resolve(&spec, &detail["schema"]).is_err());
    }
}

#[test]
fn long_alias_chains_resolve_and_alias_cycles_fail() {
    let mut spec = json!({"components": {"schemas": {"End": {"type": "string"}}}});
    for index in 0..32 {
        let next = if index == 31 {
            "End".to_owned()
        } else {
            format!("Alias{}", index + 1)
        };
        spec["components"]["schemas"][format!("Alias{index}")] =
            json!({"$ref": format!("#/components/schemas/{next}")});
    }
    let root = json!({"$ref": "#/components/schemas/Alias0"});
    assert_eq!(resolve(&spec, &root).unwrap()["type"], "string");
    spec["components"]["schemas"]["End"] = root.clone();
    assert!(
        resolve(&spec, &root)
            .unwrap_err()
            .contains("Cyclic OpenAPI reference alias")
    );
    let mut detail = json!({"schema": root});
    include_components(&spec, &mut detail).unwrap();
    assert_eq!(
        detail["components"]["schemas"].as_object().unwrap().len(),
        33
    );
    assert_self_contained(&detail);
}

#[test]
fn operation_discovery_rejects_malformed_and_duplicate_ids() {
    for spec in [
        json!({}),
        json!({"paths": {"/test": null}}),
        json!({"paths": {"/test": {"get": {}}}}),
        json!({"paths": {"/test": {"get": {"operationId": ""}}}}),
    ] {
        assert!(operations(&spec).is_err());
    }
    let spec = json!({"paths": {"/test": {"get": {"operationId": "same"}, "post": {"operationId": "same"}}}});
    assert!(
        operations(&spec)
            .unwrap_err()
            .contains("Duplicate operation ID")
    );
}

#[test]
fn a_description_puts_the_parameters_first_and_a_missing_one_lists_them() {
    let spec = specification().unwrap();
    let operation = &operations(&spec).unwrap()["get_wasm_pseudocode"];
    let detail = describe(&spec, operation, None).unwrap();
    let text = describe_text(&detail).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), detail);
    let at = |key: &str| text.find(&format!("\n  \"{key}\": ")).unwrap();
    assert!(at("parameters") < at("responses") && at("parameters") < at("components"));
    let message = missing_parameter(&operation.2, "artifact_id");
    assert_eq!(
        message,
        "Missing parameter: \"artifact_id\". The parameters are: artifact_id (required), \
         function, line_offset, line_limit, byte_offset, view"
    );
}
