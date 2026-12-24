//! Inline results, answers cut to their start and read on in parts, and 304
//! and error results.
use super::*;
use serde_json::Value;

fn cut(document: Value, limit: usize) -> Value {
    let arguments = serde_json::Map::new();
    project_document(
        document,
        limit,
        &CutCall {
            arguments: Some(&arguments),
            kept: None,
            narrow: String::new(),
            page: None,
        },
    )
}

/// The whole of a part, read to its end. Rows that were cut again are read in
/// their own parts, so what comes back is the value itself.
fn whole_part(document: &Value, limit: usize, part: &str) -> Value {
    let mut next = Some(part.to_owned());
    let mut whole = Value::Null;
    while let Some(part) = next {
        let answer = read_part(document, limit, "", &part).unwrap();
        assert!(compact_len(&answer) <= limit, "{part}");
        assert_eq!(answer["mcp_projection"], "part");
        if let Some(rows) = answer["rows"].as_array() {
            let rows = rows.iter().map(|row| restored(document, limit, row));
            match &mut whole {
                Value::Array(kept) => kept.extend(rows),
                other => *other = Value::Array(rows.collect()),
            }
        } else if let Some(entries) = answer["entries"].as_object() {
            let entries = entries
                .iter()
                .map(|(name, entry)| (name.clone(), restored(document, limit, entry)));
            match &mut whole {
                Value::Object(kept) => kept.extend(entries),
                other => *other = Value::Object(entries.collect()),
            }
        } else if let Some(text) = answer["text"].as_str() {
            match &mut whole {
                Value::String(kept) => kept.push_str(text),
                other => *other = json!(text),
            }
        } else {
            return answer["value"].clone();
        }
        let following = answer["next_part"].as_str().map(str::to_owned);
        assert!(following.is_none() || answer["returned"] != 0, "{part}");
        next = following;
    }
    whole
}

/// A cut value with every cut in it read out again. The start each cut kept
/// must be the start of what its parts return.
fn restored(document: &Value, limit: usize, cut: &Value) -> Value {
    let Some(part) = cut["part"].as_str() else {
        return match cut {
            Value::Array(items) => items
                .iter()
                .map(|item| restored(document, limit, item))
                .collect(),
            Value::Object(fields) => fields
                .iter()
                .map(|(name, field)| (name.clone(), restored(document, limit, field)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            other => other.clone(),
        };
    };
    let pointer = part.rsplit_once('@').unwrap().0;
    let whole = whole_part(document, limit, &format!("{pointer}@0"));
    let rest = whole_part(document, limit, part);
    match (&whole, &rest) {
        (Value::Array(whole), Value::Array(rest)) => {
            let kept = cut["rows"].as_array().unwrap();
            assert_eq!(cut["count"], whole.len());
            assert_eq!(kept.len() + rest.len(), whole.len(), "{part}");
        }
        (Value::Object(whole), Value::Object(rest)) => {
            assert_eq!(cut["keys"], whole.len());
            let kept = cut["entries"].as_object().unwrap();
            assert_eq!(kept.len() + rest.len(), whole.len(), "{part}");
        }
        (Value::String(whole), Value::String(rest)) => {
            assert_eq!(cut["bytes"], whole.len());
            assert_eq!(&format!("{}{rest}", cut["text"].as_str().unwrap()), whole);
        }
        other => panic!("{part} names {other:?}"),
    }
    whole
}

#[test]
fn small_json_stays_inline() {
    let result = cut(json!({"status": "ok"}), 131_072);
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"], json!({"status": "ok"}));
}

/// An answer that only fits without its indentation is inlined whole.
#[test]
fn an_answer_that_fits_compact_is_inlined_compact() {
    let document = json!({"rows": vec![1; 400]});
    let result = cut(document.clone(), 1_000);
    assert_eq!(result["structuredContent"], document);
    assert_eq!(result["content"][0]["text"], document.to_string());
    let result = cut(document.clone(), 100_000);
    assert_eq!(
        result["content"][0]["text"],
        serde_json::to_string_pretty(&document).unwrap()
    );
}

#[test]
fn a_cut_answer_starts_with_rows_and_says_how_to_read_on() {
    let rows = (0..400)
        .map(|index| json!({"index": index, "kind": "call", "guest_position": null}))
        .collect::<Vec<_>>();
    let document = json!({"schema": "vm-analysis", "instructions": 7876, "results": rows});
    let bytes = document.to_string().len();
    let result = cut(document.clone(), 8_192);
    assert_eq!(result["isError"], false, "{result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    // A quarter of the limit: the answer is there to choose what to read.
    let summary = &result["structuredContent"];
    assert!(summary.to_string().len() <= 2_048 && text.len() <= 8_192);
    assert_eq!(summary["mcp_projection"], "structural_summary");
    assert_eq!(summary["bytes"], bytes);
    assert_eq!(summary["limit"], 8_192);
    assert_eq!(summary["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(summary["arguments"], json!({}));
    assert!(summary["next_step"].as_str().unwrap().contains("part"));
    assert_eq!(summary["document"]["schema"], "vm-analysis");
    assert_eq!(summary["document"]["instructions"], 7876);
    let results = &summary["document"]["results"];
    assert_eq!(results["count"], 400);
    assert_eq!(results["scalar_counts"]["kind"]["call"], 400);
    assert_eq!(results["scalar_counts"]["guest_position"]["null"], 400);
    assert_eq!(
        results["scalar_counts"]["index"]["omitted"],
        "high_cardinality"
    );
    let kept = results["rows"].as_array().unwrap().len();
    assert!(kept >= 1);
    assert_eq!(results["rows"][0], document["results"][0]);
    assert_eq!(results["part"], format!("/results@{kept}"));
}

/// Nothing of an answer is out of reach: whatever its shape, the parts a cut
/// names lead to every row, entry and byte of it.
#[test]
fn the_parts_of_a_cut_answer_restore_the_whole_answer() {
    let limit = 4_096;
    let many_keys = (0..3_000)
        .map(|index| (format!("key/{index}~"), json!({"n": index})))
        .collect::<serde_json::Map<_, _>>();
    for document in [
        json!({"rows": (0..2_000).map(|index| json!({"id": index})).collect::<Vec<_>>()}),
        // One row larger than a result, among small ones.
        json!({"rows": [{"id": 1}, {"id": 2, "text": "雪\"\n\u{1}".repeat(3_000)}, {"id": 3}]}),
        json!({"a/b": {"~": (0..900).map(|index| json!([index, "x".repeat(20)])).collect::<Vec<_>>()}}),
        Value::Object(many_keys),
        json!((0..3_000).collect::<Vec<_>>()),
        json!("line\n".repeat(4_000)),
        json!({"deep": [[[[(0..3_000).collect::<Vec<_>>()]]]], "none": null, "flag": true}),
    ] {
        let result = cut(document.clone(), limit);
        let summary = result["structuredContent"].clone();
        assert_eq!(summary["mcp_projection"], "structural_summary");
        assert!(compact_len(&summary) <= limit);
        assert_eq!(restored(&document, limit, &summary["document"]), document);
    }
}

#[test]
fn a_part_the_answer_does_not_have_is_refused() {
    let document = json!({"rows": [1, 2, 3], "count": 3});
    assert_eq!(
        read_part(&document, 4_096, "", "/rows@1").unwrap()["rows"],
        json!([2, 3])
    );
    assert_eq!(
        read_part(&document, 4_096, "", "/count@0").unwrap()["value"],
        json!(3)
    );
    // Without an offset a part is read from its start.
    assert_eq!(
        read_part(&document, 4_096, "", "/rows").unwrap()["total"],
        3
    );
    for part in ["/gone@0", "/rows@x", "/rows@4", "rows@0"] {
        assert!(read_part(&document, 4_096, "", part).is_err(), "{part}");
    }
}

/// An answer that says work goes on is not read on in parts.
#[test]
fn an_answer_that_cannot_be_read_again_names_no_part() {
    let document = json!({"rows": (0..2_000).collect::<Vec<_>>()});
    let result = project_document(
        document,
        4_096,
        &CutCall {
            arguments: None,
            kept: None,
            narrow: String::new(),
            page: None,
        },
    );
    let summary = &result["structuredContent"];
    assert_eq!(summary["document"]["rows"]["count"], 2_000);
    assert!(!summary.to_string().contains("\"part\""), "{summary}");
    assert!(summary.get("arguments").is_none());
    let next = summary["next_step"].as_str().unwrap();
    assert!(next.contains("it has no parts"), "{next}");
}

/// Below content admission a cut answer and its parts hold no source, also on
/// a connection whose flags leave inlined answers as they are.
#[tokio::test]
async fn cut_answers_and_parts_omit_captured_content() {
    let sentinel = "SENTINEL_SOURCE_MUST_NOT_LEAK_9f3a";
    let rows = (0..6_000)
        .map(|index| {
            json!({"encoding": "literal", "index": index, "text": sentinel,
                "value": sentinel, "raw": sentinel})
        })
        .collect::<Vec<_>>();
    let document = json!({"schema": "vm-analysis", "original_source": sentinel.repeat(400),
        "results": rows});
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for arguments in [
        json!({"limit": 1}),
        json!({"limit": 1, "part": "/results@9"}),
        json!({"limit": 1, "part": "/original_source@0"}),
    ] {
        let base = serve_once(document.clone());
        let connection = Connection {
            base: &base,
            admission: Admission::flags(true, false, false),
            timeout: 5.0,
            expected_instance: None,
            kept: &KEPT,
        };
        let call = json!({"name": "get_vm_analysis", "arguments": arguments});
        let result = call_tool(&spec, &ops, connection, &call).await;
        assert_eq!(result["isError"], false, "{result}");
        assert!(!result.to_string().contains(sentinel), "{arguments}");
        if arguments.get("part").is_none() {
            let summary = &result["structuredContent"];
            let counts = &summary["document"]["results"]["scalar_counts"];
            assert_eq!(counts["encoding"]["literal"], 6_000);
            assert!(counts.get("value").is_none() && counts.get("raw").is_none());
        }
    }
}

#[test]
fn not_modified_is_a_status_object_and_errors_do_not_echo_bodies() {
    let spec = specification().unwrap();
    let completed = |status, headers: &[(&str, String)], body: &[u8]| CompletedExchange {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect(),
        bytes: body.to_vec(),
        spooled: false,
        unreadable: false,
        too_large: false,
    };
    let etag = [("etag", "\"events-1\"".to_owned())];
    let result = project_completed(&spec, &completed(304, &etag, b"SECRET"));
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["http_status"], 304);
    assert_eq!(result["structuredContent"]["etag"], "\"events-1\"");
    assert!(!result.to_string().contains("SECRET"));
    let long = [("ETag", format!("\"{}\"", "x".repeat(300)))];
    let dropped = project_completed(&spec, &completed(304, &long, b""));
    assert_eq!(dropped["structuredContent"]["http_status"], 304);
    assert!(dropped["structuredContent"].get("etag").is_none());
    let body = br#"{"error":{"secret":"LEAKED_BODY"}}"#;
    let error = project_completed(&spec, &completed(500, &[], body));
    let text = error["content"][0]["text"].as_str().unwrap();
    assert_eq!(error["isError"], true, "{text}");
    assert!(text.contains("\"http_status\":500"), "{text}");
    assert!(!text.contains("LEAKED_BODY"), "{text}");
}

/// Work that is still running is an answer and not an error. It is no page, and
/// it goes through the content rule like a document.
#[tokio::test]
async fn a_running_answer_is_returned_without_a_page() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let running = json!({"status": "running", "progress": {"phase": "events"},
        "next_step": "Call it again. ".repeat(20), "original_source": "SENTINEL_SOURCE"});
    let base = serve_status("202 Accepted", running.clone());
    let connection = Connection {
        base: &base,
        admission: Admission::flags(true, false, false),
        timeout: 5.0,
        expected_instance: None,
        kept: &KEPT,
    };
    let call = json!({"name": "get_vm_analysis", "arguments": {"wait_ms": 0}});
    let result = call_tool(&spec, &ops, connection, &call).await;
    assert_eq!(result["isError"], false, "{result}");
    let answer = &result["structuredContent"];
    assert_eq!(answer["next_step"], running["next_step"]);
    assert!(answer.get("mcp_page").is_none(), "{answer}");
    assert!(!result.to_string().contains("SENTINEL_SOURCE"), "{result}");
}

#[test]
fn an_incomplete_answer_says_so_in_its_own_block_whole_cut_and_in_parts() {
    let sentence = "Index behind the store: requests and counts miss records.";
    let rows: Vec<_> = (0..200)
        .map(|row| json!({"path": format!("/{row}")}))
        .collect();
    let document = json!({"incomplete": sentence, "requests": rows});
    for (limit, summarized) in [(131_072, false), (2048, true)] {
        let result = cut(document.clone(), limit);
        assert_eq!(
            result["structuredContent"]["mcp_projection"] == "structural_summary",
            summarized
        );
        assert_eq!(
            result["content"][1]["text"],
            format!("Incomplete answer. {sentence}")
        );
        assert_eq!(result["structuredContent"]["incomplete"], sentence);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(sentence)
        );
    }
    let part = read_part(&document, 2048, "", "/requests@0").unwrap();
    let part = project_part(part, &document, 2048);
    assert_eq!(part["structuredContent"]["mcp_projection"], "part");
    assert_eq!(
        part["content"][1]["text"],
        format!("Incomplete answer. {sentence}")
    );
    let complete = cut(json!({"requests": []}), 2048);
    assert_eq!(complete["content"].as_array().unwrap().len(), 1);
}
