//! Inline results, the structural summary, and 304 and error results.
use super::*;

#[test]
fn small_json_stays_inline() {
    let body = br#"{"status":"ok"}"#;
    let result = inlined(body, 131_072);
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["status"], "ok");
    assert!(result["structuredContent"].get("mcp_projection").is_none());
}

#[test]
fn oversized_json_returns_a_structural_summary_without_source() {
    let sentinel = "SENTINEL_SOURCE_MUST_NOT_LEAK_9f3a";
    let mut rows = Vec::new();
    for index in 0..40 {
        rows.push(json!({
            "reason": "dispatch-samples-unavailable",
            "guest_position": null,
            "text": format!("{sentinel}-{index}"),
            "score": 75
        }));
    }
    let document = json!({
        "schema": "vm-analysis",
        "summary": {"likely_vm_count": 1, "failed_count": 0},
        "original_source": format!("{sentinel}-{}", "x".repeat(4000)),
        "instructions": 7876,
        "representation": {"text": sentinel},
        "results": rows
    });
    let bytes = serde_json::to_vec(&document).unwrap();
    assert!(bytes.len() > 2048);
    let result = inlined(&bytes, 2048);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(result["isError"], false, "{text}");
    assert!(text.len() <= 2048, "{}", text.len());
    assert!(!text.contains(sentinel), "{text}");
    let summary = &result["structuredContent"];
    assert_eq!(summary["mcp_projection"], "structural_summary");
    assert_eq!(summary["bytes"], bytes.len());
    assert_eq!(summary["limit"], 2048);
    assert_eq!(summary["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(summary["lower_to_inline"], json!(["limit"]));
    assert_eq!(summary["document"]["schema"], "vm-analysis");
    assert_eq!(summary["document"]["summary"]["likely_vm_count"], 1);
    assert_eq!(summary["document"]["summary"]["failed_count"], 0);
    assert_eq!(summary["document"]["instructions"], 7876);
    assert_eq!(summary["document"]["original_source"]["omitted"], "content");
    assert_eq!(summary["document"]["representation"]["omitted"], "content");
    assert_eq!(summary["document"]["results"]["count"], 40);
    assert_eq!(
        summary["document"]["results"]["scalar_counts"]["reason"]["dispatch-samples-unavailable"],
        40
    );
    assert_eq!(
        summary["document"]["results"]["scalar_counts"]["guest_position"]["null"],
        40
    );
    assert!(
        summary["document"]["results"]["scalar_counts"]
            .get("text")
            .is_none()
    );
}

#[test]
fn summary_histograms_omit_string_table_values() {
    let secret = "SECRET_LITERAL_MUST_NOT_LEAK";
    let mut entries = Vec::new();
    for index in 0..20 {
        entries.push(json!({
            "encoding": "literal",
            "index": index,
            "value": secret,
            "raw": secret
        }));
    }
    let document = json!({"entries": entries, "entry_count": 20});
    let bytes = serde_json::to_vec(&document).unwrap();
    let result = inlined(&bytes, 512);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(result["isError"], false, "{text}");
    assert!(!text.contains(secret), "{text}");
    let counts = &result["structuredContent"]["document"]["entries"]["scalar_counts"];
    assert_eq!(counts["encoding"]["literal"], 20);
    assert!(counts.get("value").is_none());
    assert!(counts.get("raw").is_none());
    assert_eq!(counts["index"]["omitted"], "high_cardinality");
}

#[test]
fn oversized_non_json_stays_an_error() {
    let bytes = vec![b'x'; 300];
    let result = inlined(&bytes, 128);
    assert_eq!(result["isError"], true);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("inline limit"), "{text}");
    assert!(!text.contains(&"x".repeat(128)));
}

#[test]
fn not_modified_is_a_status_object_and_errors_do_not_echo_bodies() {
    let spec = specification().unwrap();
    let inline = |limit| Inline {
        limit,
        string_chars: 160,
        withhold: None,
        lower: &[],
    };
    let mut headers = std::collections::BTreeMap::new();
    headers.insert("etag".to_owned(), "\"events-1\"".to_owned());
    let result = project_completed(&spec, 304, &headers, b"SECRET", false, inline(131_072));
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["http_status"], 304);
    assert_eq!(result["structuredContent"]["etag"], "\"events-1\"");
    assert!(!result.to_string().contains("SECRET"));
    headers.insert("ETag".to_owned(), format!("\"{}\"", "x".repeat(300)));
    let dropped = project_completed(&spec, 304, &headers, b"", false, inline(128));
    assert_eq!(dropped["structuredContent"]["http_status"], 304);
    assert!(dropped["structuredContent"].get("etag").is_none());
    let error = project_completed(
        &spec,
        500,
        &std::collections::BTreeMap::new(),
        br#"{"error":{"secret":"LEAKED_BODY"}}"#,
        false,
        inline(131_072),
    );
    let text = error["content"][0]["text"].as_str().unwrap();
    assert_eq!(error["isError"], true, "{text}");
    assert!(text.contains("\"http_status\":500"), "{text}");
    assert!(!text.contains("LEAKED_BODY"), "{text}");
}

#[test]
fn an_incomplete_answer_says_so_in_its_own_block_inline_and_summarized() {
    let sentence = "Index behind the store: requests and counts miss records.";
    let rows: Vec<_> = (0..200)
        .map(|row| json!({"path": format!("/{row}")}))
        .collect();
    let document = json!({"incomplete": sentence, "requests": rows});
    let bytes = serde_json::to_vec(&document).unwrap();
    for limit in [131_072, 2048] {
        let result = inlined(&bytes, limit);
        assert_eq!(
            result["content"][1]["text"],
            format!("Incomplete answer. {sentence}")
        );
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(sentence)
        );
    }
    let complete = inlined(br#"{"requests":[]}"#, 2048);
    assert_eq!(complete["content"].as_array().unwrap().len(), 1);
}
