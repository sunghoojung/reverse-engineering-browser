use super::export::{empty_package, export_request, finish_export, source_event};
use super::*;
#[test]
fn native_dispatch_observations_export_as_physical_metadata() {
    let source = include_bytes!("../../assets/evidence-packages/source-v1/events.jsonl");
    let first = source.split(|b| *b == b'\n').next().unwrap();
    // Invocation records join them: a package never carries argument
    // low bits, lengths or value digests.
    for kind in [
        "wasm_dispatch_observation",
        "js_dispatch_observation",
        "js_invocation_start",
        "js_invocation_settle",
        "js_invocation_request",
        "wasm_execution_outcome",
        "wasm_dispatch_overflow",
        "wasm_indirect_overflow",
        "request_headers",
        "response_headers",
        "cookie_list",
        "script_cookie",
        "request_watch_match",
        "listener_dispatch",
        "timer_observation",
        "csp_violation",
        "exception_observation",
        "dom_mutation",
        "script_compiled",
        "websocket_recorder",
        "websocket_opened",
        "websocket_messages",
        "websocket_closed",
    ] {
        let mut event: Value = serde_json::from_slice(first).unwrap();
        event["type"] = json!(kind);
        event["category"] = json!("vm");
        event["payload"] = json!("00".repeat(128));
        event["payload_size"] = json!(128);
        let (_, projected, _, _) = source_event(&event, &Budget::new()).unwrap();
        assert_eq!(projected["type"], kind);
        // A package keeps metadata only: selector bits, handler spans and
        // the source key never leave the store through an export.
        assert!(projected["operation"].is_null());
        assert!(projected.get("payload").is_none());
        assert!(projected.get("guest_position").is_none());
        event["type"] = json!("unsupported_native_event");
        assert!(source_event(&event, &Budget::new()).is_err());
    }
}
#[test]
fn broker_refusals_export_as_metadata_of_their_category() {
    // protocol/broker-refusal-v1.md: a package keeps the refusal in its
    // place, under `unknown` when the refused category was not known, and
    // never its payload.
    for reason in 1..=10 {
        let event = crate::broker_refusal::tests::record(5, reason, "canvas");
        let (_, projected, _, _) = source_event(&event, &Budget::new()).unwrap();
        assert_eq!(projected["type"], "broker_refusal", "{reason}");
        assert_eq!(projected["category"], event["category"], "{reason}");
        assert_eq!(
            projected["key"]["sequence_number"],
            event["sequence_number"]
        );
        assert_eq!(projected["key"]["process_id"], event["process_id"]);
        assert!(projected.get("payload").is_none());
    }
}
#[test]
fn a_cancelled_package_operation_stops_without_a_result() {
    let raw = include_bytes!("../../assets/evidence-packages/golden-v1.json");
    let cancelled = Arc::new(AtomicBool::new(true));
    let error = validate_bytes_cancellable(raw, cancelled.clone()).unwrap_err();
    assert_eq!(
        (error.status, error.reason.code),
        (499, crate::error::Code::Cancelled)
    );
    assert_eq!(
        parse(raw, &Budget::cancellable(cancelled.clone())).unwrap_err(),
        ParseError::ResourceLimit
    );
    let error = validated_normalized_bytes(raw, cancelled).unwrap_err();
    assert_eq!(error.status, 499);
    // Nothing else stops a valid package: it validates in full.
    assert_eq!(validate_bytes(raw).unwrap()["status"], "valid");
}
fn golden() -> Value {
    serde_json::from_str(include_str!(
        "../../assets/evidence-packages/golden-v1.json"
    ))
    .unwrap()
}
fn check(value: &Value) -> Value {
    validate_bytes(&serde_json::to_vec(value).unwrap()).unwrap()
}
fn seal(value: &mut Value) {
    value["package_id"] = json!(package_id(value).unwrap());
}
fn issue(result: &Value, code: &str) -> bool {
    array(result, "issues").iter().any(|i| i["code"] == code)
}
fn empty() -> Value {
    let mut v = golden();
    for section in ["events", "artifacts"] {
        v["records"][section] = json!([]);
        v["selection"][section] = json!([]);
        v["coverage"][section] = json!({"selection_state":"not_requested","selected_count":0,"source_scan":"not_read","capture_state":"unknown","limitations":BASE_LIMITATIONS});
    }
    v["relationships"] = json!([]);
    v["gaps"] = json!([]);
    v["coverage"]["selection"] = json!("empty");
    v["provenance"]["consistency"] = json!("empty_selection");
    seal(&mut v);
    v
}
fn unresolved_reference(
    value: &mut Value,
    section: &str,
    index: usize,
    relation: &str,
    target: &str,
    resolution: &str,
) {
    let (field, to_kind) = match relation {
        "parent_event" => ("parent_event_id", "event"),
        "event_artifact" => ("artifact_id", "artifact"),
        "parent_artifact" => ("parent_artifact_id", "artifact"),
        _ => unreachable!(),
    };
    let from_kind = if section == "events" {
        "event"
    } else {
        "artifact"
    };
    let record = &mut value["records"][section][index];
    record[field] = json!(target);
    let from = record["key"].clone();
    let to = if to_kind == "event" {
        json!({"session_id":from["session_id"],"process_id":from["process_id"],"sequence_number":target})
    } else {
        json!({"session_id":from["session_id"],"artifact_id":target})
    };
    value["relationships"].as_array_mut().unwrap().retain(|r| {
        !(r["from_kind"] == from_kind && r["from_key"] == from && r["relation"] == relation)
    });
    let mut edge = json!({"from_kind":from_kind,"from_key":from,"relation":relation,"to_kind":to_kind,"to_key":to,"resolution":resolution});
    value["relationships"]
        .as_array_mut()
        .unwrap()
        .push(edge.clone());
    let limitation = if resolution == "missing_in_retained_source" {
        edge.as_object_mut().unwrap().remove("resolution");
        edge["kind"] = json!("missing_reference");
        value["gaps"].as_array_mut().unwrap().push(edge);
        "reference_missing"
    } else {
        "reference_outside_selection"
    };
    let limitations = value["coverage"][section]["limitations"]
        .as_array_mut()
        .unwrap();
    if !limitations.contains(&json!(limitation)) {
        limitations.push(json!(limitation));
    }
}
fn stream_window(last: u64) -> Value {
    let mut value = golden();
    value["records"]["events"][1]["key"]["sequence_number"] = json!(last.to_string());
    value["selection"]["events"][1]["sequence_number"] = json!(last.to_string());
    for relation in value["relationships"].as_array_mut().unwrap() {
        if relation["from_kind"] == "event" && relation["from_key"]["sequence_number"] == "3" {
            relation["from_key"]["sequence_number"] = json!(last.to_string());
        }
    }
    value
}
fn sequence_hole(value: &mut Value, first: u64, last: u64) {
    value["gaps"].as_array_mut().unwrap().push(json!({"kind":"sequence_discontinuity","session_id":"7","process_id":42,"first_missing_sequence":first.to_string(),"last_missing_sequence":last.to_string()}));
    value["coverage"]["events"]["capture_state"] = json!("partial");
    let limitations = value["coverage"]["events"]["limitations"]
        .as_array_mut()
        .unwrap();
    if !limitations.contains(&json!("sequence_discontinuity")) {
        limitations.push(json!("sequence_discontinuity"));
    }
}
#[test]
fn golden_identity_and_reordering_are_semantic_not_authenticity() {
    let mut value = golden();
    assert_eq!(
        value["package_id"],
        "reb-package-v1:sha256:0d7a7e61a4c71c44d77e74ec17ed071a980359427be4b6a475a154e443fc57b7"
    );
    let id = package_id(&value).unwrap();
    assert_eq!(value["package_id"], id);
    let result = check(&value);
    assert_eq!(result["status"], "valid", "{result}");
    assert_eq!(result["origin"], "untrusted_input");
    assert_eq!(result["authenticity"], "not_established");
    assert_eq!(result["artifact_bytes"], "not_present_not_reverified");
    for section in ["events", "artifacts"] {
        value["records"][section].as_array_mut().unwrap().reverse();
        value["selection"][section]
            .as_array_mut()
            .unwrap()
            .reverse();
        value["coverage"][section]["limitations"]
            .as_array_mut()
            .unwrap()
            .reverse();
    }
    value["relationships"].as_array_mut().unwrap().reverse();
    value["coverage"]["excluded_sections"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(package_id(&value).unwrap(), id);
    assert_eq!(check(&value)["status"], "valid");
    value["records"]["events"][0]["monotonic_time_ns"] = json!("999");
    assert!(issue(&check(&value), "digest_mismatch"));
    seal(&mut value);
    assert_ne!(value["package_id"], id);
    assert_eq!(check(&value)["status"], "valid");
    assert_eq!(check(&value)["authenticity"], "not_established");
    assert_eq!(check(&empty())["status"], "valid");
}
#[test]
fn canonical_scalar_encoding_and_declared_sets_are_exact() {
    let mut value = empty();
    // This private extra field is intentionally outside the accepted schema.
    // The canonical profile itself is tested independently of acceptance.
    value["extra"] = json!({"é":"é\u{1f680}\n\r\t\u{8}\u{c}\u{0}\"\\/", "a":1});
    let bytes = canonical(&value, &Budget::new()).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(
        text.contains("\"extra\":{\"a\":1,\"é\":\"é🚀\\n\\r\\t\\b\\f\\u0000\\\"\\\\/\"}"),
        "{text}"
    );
    assert!(!text.contains("package_id"));
    seal(&mut value);
    assert!(issue(&check(&value), "forbidden_metadata_field"));
    let one: Value = parse_bytes(br#"{"a":"\u00e9","b":1}"#).unwrap();
    let two: Value = parse_bytes("{\"b\":1,\"a\":\"é\"}".as_bytes()).unwrap();
    assert_eq!(one, two);
}
#[test]
fn strict_parser_rejects_duplicates_utf8_floats_and_exact_limits() {
    for raw in [
        br#"{"a":1,"a":2}"#.as_slice(),
        br#"{"a":{"x":1,"\u0078":2}}"#,
    ] {
        assert_eq!(parse_bytes(raw).unwrap_err(), ParseError::DuplicateKey);
        assert!(issue(&validate_bytes(raw).unwrap(), "duplicate_json_key"));
    }
    for raw in [
        b"{\"a\":\"\xff\"}".as_slice(),
        br#"{"a":"\ud800"}"#,
        br#"{"a":1e9999}"#,
        br#"{"a":1} trailing"#,
    ] {
        assert!(validate_bytes(raw).is_err());
    }
    for raw in [br#"{"a":1.0}"#.as_slice(), br#"{"a":1e1}"#, br#"{"a":-0}"#] {
        assert!(issue(&validate_bytes(raw).unwrap(), "invalid_shape"));
    }
    assert!(validate_bytes(b"[]").is_err());
    assert!(parse_bytes(br#"{"max":18446744073709551615,"min":-9223372036854775808}"#).is_ok());
    assert_eq!(
        parse_bytes(br#"{"a":18446744073709551616}"#).unwrap_err(),
        ParseError::InvalidNumber
    );
    // Strings were cut at 4,096 bytes, documents at 4 MiB and 200,000
    // parsed nodes. A string, a document and a node count of any size
    // parse; only nesting is bounded, by the recursion of the parser.
    for string in [
        "a".repeat(1 << 20),
        "é".repeat(1 << 19),
        "\\u0061".repeat(1 << 18),
    ] {
        let raw = format!("{{\"a\":\"{string}\"}}");
        assert!(parse_bytes(raw.as_bytes()).is_ok());
    }
    let raw = format!(
        "{{\"a\":{}0{}}}",
        "[".repeat(MAX_DEPTH - 2),
        "]".repeat(MAX_DEPTH - 2)
    );
    assert!(parse_bytes(raw.as_bytes()).is_ok());
    let raw = format!(
        "{{\"a\":{}0{}}}",
        "[".repeat(MAX_DEPTH - 1),
        "]".repeat(MAX_DEPTH - 1)
    );
    assert_eq!(
        parse_bytes(raw.as_bytes()).unwrap_err(),
        ParseError::ResourceLimit
    );
    let mut raw = b"{}".to_vec();
    raw.resize(5 << 20, b' ');
    assert!(parse_bytes(&raw).is_ok());
    let raw = format!("{{\"a\":[{}]}}", vec!["0"; 300_000].join(","));
    assert!(parse_bytes(raw.as_bytes()).is_ok());
    let budget = Budget::cancellable(Arc::new(AtomicBool::new(true)));
    assert_eq!(
        parse(b"{}", &budget).unwrap_err(),
        ParseError::ResourceLimit
    );
    assert_eq!(validate(b"{}", &budget).unwrap_err().status, 499);
}
#[test]
fn privacy_fields_and_canaries_never_escape_even_with_new_digest() {
    for field in [
        "payload",
        "payload_encoding",
        "payload_hash",
        "preview",
        "source",
        "url",
        "headers",
        "authorization",
        "cookie",
        "set-cookie",
        "request_body",
        "response_body",
        "hook_values",
        "content_path",
        "mime_type",
    ] {
        let mut value = golden();
        value["records"]["events"][0][field] =
            json!("CANARY-secret-https://user:pass@host/?token=value#fragment");
        seal(&mut value);
        let result = check(&value);
        assert_eq!(result["status"], "invalid", "{field}: {result}");
        assert!(issue(&result, "forbidden_metadata_field"), "{result}");
        let text = result.to_string();
        assert!(!text.contains("CANARY"));
        assert!(!text.contains("user:pass"));
        assert!(!text.contains("token=value"));
    }
    for field in ["operation", "outcome", "placement"] {
        let mut value = golden();
        value["records"]["events"][0][field] = json!("CANARY-secret");
        seal(&mut value);
        let result = check(&value);
        assert_eq!(result["status"], "invalid");
        assert!(!result.to_string().contains("CANARY"));
    }
    let mut value = golden();
    value["records"]["events"][0]["category"] = json!("network");
    seal(&mut value);
    assert_eq!(check(&value)["status"], "invalid");
    let mut value = golden();
    value["records"]["events"][0]["payload_truncated"] = json!(true);
    seal(&mut value);
    assert_eq!(check(&value)["status"], "invalid");
}
#[test]
fn duplicate_scoped_identities_and_references_fail_closed() {
    let value = golden();
    assert_eq!(check(&value)["status"], "valid");
    for section in ["events", "artifacts"] {
        let mut value = golden();
        let duplicate = value["records"][section][0].clone();
        value["records"][section]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        seal(&mut value);
        assert!(issue(&check(&value), "duplicate_identity"));
        value["records"][section][0]["navigation_id"] = json!("2");
        seal(&mut value);
        assert!(issue(&check(&value), "conflicting_identity"));
        let mut value = golden();
        let duplicate = value["selection"][section][0].clone();
        value["selection"][section]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        seal(&mut value);
        assert!(issue(&check(&value), "duplicate_identity"));
    }
    let mut value = golden();
    value["selection"]["events"].as_array_mut().unwrap().pop();
    seal(&mut value);
    assert!(issue(&check(&value), "selection_mismatch"));
    let mut value = golden();
    value["records"]["events"][1]["parent_event_id"] = json!("99");
    let r = value["relationships"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["relation"] == "parent_event")
        .unwrap();
    r["to_key"]["sequence_number"] = json!("99");
    seal(&mut value);
    assert!(issue(&check(&value), "missing_reference"));
    let mut value = golden();
    value["relationships"].as_array_mut().unwrap().clear();
    seal(&mut value);
    assert!(issue(&check(&value), "missing_reference"));
    let mut value = golden();
    let creator = value["relationships"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["relation"] == "artifact_creator")
        .unwrap();
    creator["resolution"] = json!("included");
    creator["to_key"] = json!({"session_id":"7","process_id":42,"sequence_number":"1"});
    seal(&mut value);
    assert!(issue(&check(&value), "invalid_reference_state"));
}
#[test]
fn parent_cycles_are_bounded_and_scoped() {
    let mut value = golden();
    value["records"]["events"][0]["parent_event_id"] = json!("3");
    let r = json!({"from_kind":"event","from_key":value["records"]["events"][0]["key"],"relation":"parent_event","to_kind":"event","to_key":value["records"]["events"][1]["key"],"resolution":"included"});
    value["relationships"].as_array_mut().unwrap().push(r);
    seal(&mut value);
    assert!(issue(&check(&value), "forbidden_cycle"));
    let mut value = golden();
    value["records"]["artifacts"][1]["parent_artifact_id"] = json!("9");
    let r = json!({"from_kind":"artifact","from_key":value["records"]["artifacts"][1]["key"],"relation":"parent_artifact","to_kind":"artifact","to_key":value["records"]["artifacts"][1]["key"],"resolution":"included"});
    value["relationships"].as_array_mut().unwrap().push(r);
    seal(&mut value);
    assert!(issue(&check(&value), "forbidden_cycle"));
}
#[test]
fn coverage_is_scoped_and_does_not_infer_capture_from_selection() {
    let mut value = golden();
    let gap = json!({"kind":"sequence_discontinuity","session_id":"7","process_id":42,"first_missing_sequence":"2","last_missing_sequence":"2"});
    value["gaps"].as_array_mut().unwrap().push(gap);
    value["coverage"]["events"]["capture_state"] = json!("partial");
    value["coverage"]["events"]["limitations"]
        .as_array_mut()
        .unwrap()
        .push(json!("sequence_discontinuity"));
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    value["gaps"][1]["last_missing_sequence"] = json!("3");
    seal(&mut value);
    assert!(issue(&check(&value), "invalid_coverage"));
    let mut value = golden();
    value["coverage"]["events"]["capture_state"] = json!("partial");
    seal(&mut value);
    assert!(issue(&check(&value), "invalid_coverage"));
    let mut value = empty();
    value["coverage"]["events"]["source_scan"] = json!("complete");
    seal(&mut value);
    assert!(issue(&check(&value), "invalid_coverage"));
    let mut value = golden();
    value["gaps"] = json!([]);
    seal(&mut value);
    assert!(issue(&check(&value), "missing_reference"));
}
#[test]
fn retained_target_existence_is_consistent_across_edges_and_scoped_keys() {
    for first in ["outside_selection", "missing_in_retained_source"] {
        for second in ["outside_selection", "missing_in_retained_source"] {
            for index in [1, 2, 3] {
                let mut value = golden();
                unresolved_reference(&mut value, "events", 0, "parent_event", "99", first);
                unresolved_reference(&mut value, "events", index, "parent_event", "99", second);
                seal(&mut value);
                let result = check(&value);
                let conflict = index == 1 && first != second;
                assert_eq!(
                    result["status"],
                    if conflict { "invalid" } else { "valid" },
                    "{result}"
                );
                assert_eq!(issue(&result, "invalid_reference_state"), conflict);
                value["relationships"].as_array_mut().unwrap().reverse();
                assert_eq!(check(&value)["status"], result["status"]);
            }
            for index in [0, 1] {
                let mut value = golden();
                unresolved_reference(&mut value, "events", 0, "event_artifact", "99", first);
                unresolved_reference(
                    &mut value,
                    "artifacts",
                    index,
                    "parent_artifact",
                    "99",
                    second,
                );
                seal(&mut value);
                let result = check(&value);
                let conflict = index == 0 && first != second;
                assert_eq!(
                    result["status"],
                    if conflict { "invalid" } else { "valid" },
                    "{result}"
                );
                assert_eq!(issue(&result, "invalid_reference_state"), conflict);
            }
        }
    }
}
#[test]
fn sequence_holes_reconcile_targets_and_adjacent_retained_neighbors() {
    for (ranges, valid) in [
        (vec![(2, 2), (3, 4)], false),
        (vec![(2, 3), (3, 4)], false),
        (vec![(2, 2), (4, 4)], true),
        (vec![(2, 4)], true),
    ] {
        let mut value = stream_window(5);
        for (first, last) in ranges {
            sequence_hole(&mut value, first, last);
        }
        seal(&mut value);
        let result = check(&value);
        assert_eq!(
            result["status"],
            if valid { "valid" } else { "invalid" },
            "{result}"
        );
        assert_eq!(issue(&result, "invalid_coverage"), !valid);
        value["gaps"].as_array_mut().unwrap().reverse();
        assert_eq!(check(&value)["status"], result["status"]);
    }
    for target in ["2", "3", "4"] {
        for resolution in ["outside_selection", "missing_in_retained_source"] {
            for index in [1, 2, 3] {
                let mut value = stream_window(5);
                unresolved_reference(
                    &mut value,
                    "events",
                    index,
                    "parent_event",
                    target,
                    resolution,
                );
                sequence_hole(&mut value, 3, 3);
                seal(&mut value);
                let result = check(&value);
                let conflict =
                    index == 1 && ((target == "3") == (resolution == "outside_selection"));
                assert_eq!(
                    result["status"],
                    if conflict { "invalid" } else { "valid" },
                    "{result}"
                );
                assert_eq!(issue(&result, "invalid_coverage"), conflict);
            }
        }
    }
    let mut value = stream_window(u64::MAX);
    sequence_hole(&mut value, 2, u64::MAX - 1);
    // Queue-loss anchors may overlap sequence holes without asserting that
    // the anchor itself is a retained ordinary event.
    value["gaps"].as_array_mut().unwrap().push(json!({"kind":"queue_drop_marker","session_id":"7","process_id":42,"anchor_sequence":"3","monotonic_time_ns":"31","reported_dropped_count":null,"count_state":"count_unknown","occurrences":1}));
    value["coverage"]["events"]["limitations"]
        .as_array_mut()
        .unwrap()
        .push(json!("capture_gap"));
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
}
#[test]
fn known_truncation_drives_coverage_without_rewriting_nullable_history() {
    for flags in std::iter::once(Value::Null).chain((0..=7).map(|flags| json!(flags))) {
        for truncated in [Value::Null, json!(false), json!(true)] {
            let mut value = golden();
            let event = &mut value["records"]["events"][0];
            event["operation"] = Value::Null;
            event["flags"] = flags.clone();
            event["payload_truncated"] = truncated.clone();
            let known = truncated == true || flags.as_u64().is_some_and(|flags| flags & 1 != 0);
            let conflict = flags
                .as_u64()
                .zip(truncated.as_bool())
                .is_some_and(|(flags, truncated)| (flags & 1 != 0) != truncated);
            seal(&mut value);
            let result = check(&value);
            assert_eq!(
                issue(&result, "invalid_coverage"),
                known && !conflict,
                "{result}"
            );
            assert_eq!(issue(&result, "invalid_shape"), conflict, "{result}");
            if known {
                value["coverage"]["events"]["limitations"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!("payload_was_truncated"));
                seal(&mut value);
            }
            assert_eq!(
                check(&value)["status"],
                if conflict { "invalid" } else { "valid" },
                "{}",
                check(&value)
            );
            assert_eq!(value["records"]["events"][0]["flags"], flags);
            assert_eq!(
                value["records"]["events"][0]["payload_truncated"],
                truncated
            );
        }
    }
}
#[test]
fn versions_counts_invalid_ids_and_issue_output_are_bounded() {
    for (field, changed, code) in [
        ("protocol_version", json!(2), "unsupported_version"),
        (
            "serialization_profile",
            json!("future"),
            "unsupported_profile",
        ),
        ("redaction_profile", json!("future"), "unsupported_profile"),
        ("semantics_profile", json!("future"), "unsupported_profile"),
    ] {
        let mut value = golden();
        value[field] = changed;
        let result = check(&value);
        assert_eq!(result["status"], "unsupported");
        assert!(issue(&result, code));
        assert!(result["package_id"].is_null());
    }
    for identifier in ["", "00", "-1", "18446744073709551616", "é"] {
        let mut value = golden();
        value["records"]["events"][0]["key"]["session_id"] = json!(identifier);
        assert_eq!(check(&value)["status"], "invalid");
        assert!(package_id(&value).is_err());
    }
    // The verdict covers every record; the report names the first 64
    // reasons, so a validation result stays small at any package size.
    let mut value = golden();
    value["records"]["events"] = json!(vec![json!({}); 5000]);
    let result = check(&value);
    assert_eq!(result["status"], "invalid");
    assert_eq!(array(&result, "issues").len(), 64);
    assert_eq!(result["issues_truncated"], true);
    assert!(serde_json::to_vec(&result).unwrap().len() < 64 * 1024);
    for issue in array(&result, "issues") {
        assert_eq!(issue.as_object().unwrap().len(), 3);
        assert!(issue["index"].is_null() || issue["index"].is_u64());
    }
}
#[test]
fn unresolved_references_and_queue_observations_keep_distinct_states() {
    for resolution in ["outside_selection", "missing_in_retained_source"] {
        let mut value = golden();
        value["records"]["events"][1]["parent_event_id"] = json!("99");
        let relation = value["relationships"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["relation"] == "parent_event")
            .unwrap();
        relation["to_key"]["sequence_number"] = json!("99");
        relation["resolution"] = json!(resolution);
        let mut gap = relation.clone();
        gap.as_object_mut().unwrap().remove("resolution");
        gap["kind"] = json!("missing_reference");
        let limitation = if resolution == "outside_selection" {
            "reference_outside_selection"
        } else {
            value["gaps"].as_array_mut().unwrap().push(gap);
            "reference_missing"
        };
        value["coverage"]["events"]["limitations"]
            .as_array_mut()
            .unwrap()
            .push(json!(limitation));
        seal(&mut value);
        assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    }
    let mut value = golden();
    value["records"]["artifacts"] = json!([]);
    value["selection"]["artifacts"] = json!([]);
    value["coverage"]["artifacts"] = empty()["coverage"]["artifacts"].clone();
    value["relationships"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["from_kind"] != "artifact");
    let relation = value["relationships"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["relation"] == "event_artifact")
        .unwrap();
    relation["resolution"] = json!("not_inspected");
    value["gaps"] = json!([]);
    value["coverage"]["events"]["limitations"]
        .as_array_mut()
        .unwrap()
        .push(json!("reference_not_inspected"));
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    let mut value = golden();
    let gap = json!({"kind":"queue_drop_marker","session_id":"7","process_id":42,
        "anchor_sequence":"3","monotonic_time_ns":"31","reported_dropped_count":null,
        "count_state":"count_unknown","occurrences":2});
    value["gaps"].as_array_mut().unwrap().push(gap.clone());
    value["coverage"]["events"]["capture_state"] = json!("partial");
    value["coverage"]["events"]["limitations"]
        .as_array_mut()
        .unwrap()
        .push(json!("capture_gap"));
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    value["gaps"].as_array_mut().unwrap().push(gap);
    value["gaps"][2]["occurrences"] = json!(3);
    seal(&mut value);
    assert!(issue(&check(&value), "duplicate_identity"));
}
#[test]
fn records_and_collections_of_any_count_validate() {
    // Packages held at most 1,024 events, 64 artifacts and 4,096
    // relationships and gaps.
    let mut value = empty();
    let fixture = golden();
    for (section, count) in [("events", 5000), ("artifacts", 300)] {
        let mut values = Vec::new();
        for n in 1..=count {
            let mut record = fixture["records"][section][0].clone();
            if section == "events" {
                record["key"]["sequence_number"] = json!(n.to_string());
                record["artifact_id"] = json!("0");
            } else {
                record["key"]["artifact_id"] = json!(n.to_string());
                record["creator_event_id"] = json!("0");
            }
            values.push(record);
        }
        value["selection"][section] =
            json!(values.iter().map(|r| r["key"].clone()).collect::<Vec<_>>());
        value["records"][section] = json!(values);
        value["coverage"][section]["selected_count"] = json!(count);
        value["coverage"][section]["selection_state"] = json!("complete");
        value["coverage"][section]["source_scan"] = json!("complete");
    }
    value["coverage"]["selection"] = json!("complete");
    value["provenance"]["consistency"] = json!("cooperative_stopped_store_v1");
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    for section in ["relationships", "gaps"] {
        let mut value = golden();
        value[section] = json!(vec![value[section][0].clone(); 5000]);
        seal(&mut value);
        let result = check(&value);
        assert!(issue(&result, "duplicate_identity"), "{result}");
        assert!(!issue(&result, "resource_limit"), "{result}");
    }
}
#[test]
fn legacy_nulls_native_ranges_and_registry_stay_source_owned() {
    let mut value = golden();
    let event = &mut value["records"]["events"][0];
    event["protocol_version"] = json!(2);
    event["tab_id"] = Value::Null;
    event["flags"] = Value::Null;
    event["payload_truncated"] = Value::Null;
    event["operation"] = Value::Null;
    event["encoded_data_length"] = json!(i64::MIN.to_string());
    event["decoded_body_length"] = json!(i64::MAX.to_string());
    event["monotonic_time_ns"] = json!(u64::MAX.to_string());
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid", "{}", check(&value));
    value["records"]["events"][0]["flags"] = json!(0);
    seal(&mut value);
    assert_eq!(check(&value)["status"], "valid");
    value["records"]["events"][0]["tab_id"] = json!(0);
    seal(&mut value);
    assert_eq!(check(&value)["status"], "invalid");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../protocol/evidence-package-v1.schema.json"
    ))
    .unwrap();
    let allowed = schema["$defs"]["EvidencePackageOperation"]["anyOf"][0]["enum"]
        .as_array()
        .unwrap();
    let names: BTreeSet<_> = allowed.iter().filter_map(Value::as_str).collect();
    assert_eq!(names, AUDIO_OPERATIONS.into_iter().collect());
    let sources = concat!(
        include_str!(
            "../../../../browser/integration/brave/patches/chromium/0002-record-web-audio-function-calls.patch"
        ),
        include_str!(
            "../../../../browser/integration/brave/patches/0004-observe-native-web-audio-readbacks.patch"
        )
    );
    for operation in AUDIO_OPERATIONS {
        assert!(sources.contains(operation), "{operation}");
    }
}
#[cfg(unix)]
#[test]
fn export_requests_of_any_size_parse_and_cancellation_stops_them() {
    let empty = json!({"protocol_version":1,"selection":{"events":[],"artifacts":[]}});
    let raw = serde_json::to_vec(&empty).unwrap();
    let path = std::path::Path::new("/nonexistent-source-that-empty-selection-must-not-read");
    let past = Budget::cancellable(Arc::new(AtomicBool::new(true)));
    assert_eq!(
        export_with_budget(&raw, path, path, &past)
            .unwrap_err()
            .status,
        499
    );
    assert_eq!(
        finish_export(empty_package(empty["selection"].clone()), &past)
            .unwrap_err()
            .status,
        499
    );
    // A request was at most 256 KiB, naming at most 1,024 events and
    // 64 artifacts. Requests of any size and count are read.
    let mut spaced = raw.clone();
    spaced.resize(1 << 20, b' ');
    assert!(export_request(&spaced, &Budget::new()).is_ok());
    for (section, kind, count) in [("events", "event", 20_000), ("artifacts", "artifact", 5000)] {
        let mut request = empty.clone();
        request["selection"][section] = json!(
            (1..=count)
                .map(|n| key_value(if kind == "event" {
                    Key::Event(1, 1, n as u64)
                } else {
                    Key::Artifact(1, n as u64)
                }))
                .collect::<Vec<_>>()
        );
        assert!(export_request(&serde_json::to_vec(&request).unwrap(), &Budget::new()).is_ok());
        let duplicate = request["selection"][section][0].clone();
        request["selection"][section]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert_eq!(
            export_request(&serde_json::to_vec(&request).unwrap(), &Budget::new())
                .unwrap_err()
                .status,
            400
        );
    }
}
#[cfg(unix)]
#[test]
fn source_operation_projection_uses_exact_full_registry_and_historical_nulls() {
    let source = include_bytes!("../../assets/evidence-packages/source-v1/events.jsonl");
    let first = source.split(|b| *b == b'\n').next().unwrap();
    let original: Value = serde_json::from_slice(first).unwrap();
    for operation in AUDIO_OPERATIONS {
        let mut value = original.clone();
        value["payload"] = json!(hex::encode(operation));
        value["payload_size"] = json!(operation.len());
        let (_, projected, _, _) = source_event(&value, &Budget::new()).unwrap();
        assert_eq!(projected["operation"], operation);
        assert_eq!(projected["placement"], "unknown");
        assert_eq!(projected["outcome"], "not_recorded");
        value["flags"] = json!(1);
        value["payload_truncated"] = json!(true);
        assert!(source_event(&value, &Budget::new()).unwrap().1["operation"].is_null());
    }
    for payload in [
        "AudioBuffer.getChannelData CANARY",
        "AudioBuffer.getChannel",
        "CANARY_UNKNOWN_OPERATION",
    ] {
        let mut value = original.clone();
        value["payload"] = json!(hex::encode(payload));
        value["payload_size"] = json!(payload.len());
        assert!(source_event(&value, &Budget::new()).unwrap().1["operation"].is_null());
    }
    let mut legacy = original;
    legacy.as_object_mut().unwrap().remove("payload_truncated");
    legacy["flags"] = json!(1);
    let (_, projection, _, _) = source_event(&legacy, &Budget::new()).unwrap();
    assert!(projection["payload_truncated"].is_null());
    assert!(projection["operation"].is_null());
    let mut package = empty_package(json!({"events":[projection["key"]],"artifacts":[]}));
    package["records"]["events"] = json!([projection]);
    let (limitations, _) =
        coverage_observations(&package, "events", "event", &Budget::new()).unwrap();
    assert!(limitations.contains("payload_was_truncated"));
}
