//! Waits, ignored filters and bounded JSON errors.
use super::*;

#[test]
fn waits_extend_the_client_timeout_and_ignored_filters_are_refused() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let wait = &ops["wait_for_events"].2;
    let events = &ops["get_events"].2;
    let params = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(wait_allowance(wait, &params(&[])), 10.0);
    assert_eq!(
        wait_allowance(wait, &params(&[("timeout_ms", "2500")])),
        2.5
    );
    assert_eq!(
        wait_allowance(events, &params(&[("timeout_ms", "2500")])),
        0.0
    );
    let completed = |body: &str| CompletedExchange {
        status: 200,
        headers: BTreeMap::new(),
        bytes: body.as_bytes().to_vec(),
        spooled: false,
        unreadable: false,
        too_large: false,
    };
    let filtered = params(&[("type", "gap"), ("limit", "5")]);
    for unfiltered in [r#"{"events":[]}"#, "[]", "1"] {
        let error = ignored_filters(events, &filtered, &completed(unfiltered), None).unwrap();
        assert!(error.contains("ignored the filters"), "{error}");
    }
    assert!(ignored_filters(events, &filtered, &completed(r#"{"query":{}}"#), None).is_none());
    assert!(ignored_filters(events, &filtered, &completed("not json"), None).is_none());
    assert!(ignored_filters(events, &params(&[("limit", "5")]), &completed("{}"), None).is_none());
    assert!(ignored_filters(wait, &filtered, &completed("{}"), None).is_none());
    // A spooled body is read from its file, which is left at its start.
    for (body, ignored) in [
        (r#"{"events":[],"query":{"type":"gap"}}"#, false),
        (r#"{"events":[{"query":1}]}"#, true),
    ] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(body.as_bytes()).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let spooled = CompletedExchange {
            spooled: true,
            ..completed("")
        };
        assert_eq!(
            ignored_filters(events, &filtered, &spooled, Some(&mut file)).is_some(),
            ignored
        );
        let mut read = String::new();
        file.read_to_string(&mut read).unwrap();
        assert_eq!(read, body);
    }
}

#[test]
fn json_errors_are_bounded_structured_and_do_not_classify_legacy_prose() {
    let spec = specification().unwrap();
    let long = "timeout cancelled secret 雪".repeat(200);
    let value = bounded_http_error(
        &spec,
        409,
        &serde_json::to_vec(&json!({"error":long,"stack":"do not copy"})).unwrap(),
    );
    assert_eq!(value["http_status"], 409);
    assert_eq!(value["code"], "unspecified");
    assert_eq!(value["details"], json!({}));
    assert_eq!(value["error_truncated"], true);
    let message = value["error"].as_str().unwrap();
    assert!(message.len() <= 512 && long.starts_with(message));
    assert_eq!(value.as_object().unwrap().len(), 5);
    for bytes in [
        &b"<html>private raw body</html>"[..],
        b"{",
        b"null",
        b"[]",
        b"{\"error\":{\"secret\":\"private\"}}",
    ] {
        let value = bounded_http_error(&spec, 502, bytes);
        assert_eq!(value["code"], "unspecified");
        assert_eq!(
            value["error"],
            "API returned an unrecognized error response"
        );
        assert_eq!(value["error_truncated"], false);
        assert!(!value.to_string().contains("private"));
    }
    let typed = json!({"error":"The command timed out","code":"command_outcome_unknown","details":{"phase":"command_exchange","cause":"timeout"},"headers":{"authorization":"private"}});
    let value = bounded_http_error(&spec, 409, &serde_json::to_vec(&typed).unwrap());
    assert_eq!(value["code"], typed["code"]);
    assert_eq!(value["details"], typed["details"]);
    assert_eq!(value["error_truncated"], false);
    for reason in ["stale_capture", "request_not_retained", "ambiguous_request"] {
        let typed = json!({"error":"Exact selection unavailable","code":"state_conflict",
            "details":{"selection_reason":reason}});
        let value = bounded_http_error(&spec, 409, &serde_json::to_vec(&typed).unwrap());
        assert_eq!(value["details"], typed["details"]);
    }
    for details in [
        json!({"raw":"private"}),
        json!({"phase":"invented"}),
        json!({"selection_reason":"synthetic-private-unknown"}),
        json!({"expected_generation":u64::MAX}),
    ] {
        let value = bounded_http_error(
            &spec,
            409,
            &serde_json::to_vec(
                &json!({"error":"failure","code":"state_conflict","details":details}),
            )
            .unwrap(),
        );
        assert_eq!(value["code"], "state_conflict");
        assert_eq!(value["details"], json!({}));
    }
}

/// A client whose wait runs out says which operation, how long and what next,
/// and only a read is told to call again.
#[tokio::test]
async fn a_late_answer_names_the_operation_the_wait_and_the_next_step() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    // Accepts the connection and never answers.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let (method, path, definition) = &ops["get_health"];
    let error = exchange(ExchangeRequest {
        method,
        path,
        definition,
        base: &base,
        params: &BTreeMap::new(),
        body: None,
        timeout: 0.05,
        json_errors: true,
        missing_body: "",
        expected_instance: None,
        spool: None,
    })
    .await
    .err()
    .unwrap()
    .to_string();
    assert!(
        error.starts_with("get_health did not answer within 0.05 seconds."),
        "{error}"
    );
    assert!(error.contains("call it again"), "{error}");
    let effect = late_answer(&ops["analyst_action"].2, 30.0);
    assert!(!effect.contains("call it again"), "{effect}");
    assert!(effect.contains("before sending it again"), "{effect}");
}
