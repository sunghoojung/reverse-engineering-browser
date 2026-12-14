//! Smaller pages for results too large to inline.
use super::*;

/// A snapshot page too large to inline is asked again smaller, and every
/// smaller page carries the snapshot_id of the page it replaces, so the
/// backend pages the stored walk instead of walking the page once per
/// round.
#[tokio::test]
async fn smaller_snapshot_pages_continue_the_same_snapshot() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    // Every pinned parameter is a query parameter of its operation that
    // paging does not shrink, read from a named result field.
    for (name, (_, _, definition)) in &ops {
        let Some(pins) = definition["x-reb-mcp-page"]["pin"].as_object() else {
            continue;
        };
        for (parameter, field) in pins {
            assert!(field.is_string(), "{name} pins {parameter}");
            assert!(
                definition["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|listed| {
                        listed["name"] == parameter.as_str() && listed["in"] == "query"
                    }),
                "{name} pins undeclared {parameter}"
            );
            assert!(
                !definition["x-reb-mcp-page"]["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|paged| paged == parameter.as_str()),
                "{name} pins its own page parameter {parameter}"
            );
        }
    }
    let page = |nodes: usize| {
        let nodes: Vec<_> = (0..nodes)
            .map(|index| {
                json!({"ref": format!("e{}", index + 1), "role": "link",
                    "name": "n".repeat(2000), "depth": 1})
            })
            .collect();
        json!({"ok": true, "snapshot_id": "7", "url": "https://demo.example/",
            "viewport": {"width": 800, "height": 600}, "page_text": false,
            "nodes": nodes, "offset": 0, "returned": 0, "total": 400,
            "next_offset": 1, "text_nodes_withheld": 0, "truncated": false,
            "truncation": null})
    };
    // 200 and 100 nodes of 2000 characters are over the inline limit;
    // one node is not.
    let (base, requests) = serve_recording(vec![page(200), page(100), page(1)]);
    let result = call_tool(
        &spec,
        &ops,
        Connection {
            base: &base,
            admission: Admission::flags(true, true, false, true),
            timeout: 5.0,
            expected_instance: None,
        },
        &json!({"name": "get_browser_snapshot", "arguments": {}}),
    )
    .await;
    assert_eq!(result["isError"], false, "{result}");
    let lines: Vec<String> = requests.try_iter().collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(!lines[0].contains("snapshot_id"), "{}", lines[0]);
    assert!(lines[1].contains("limit=100"), "{}", lines[1]);
    assert!(lines[2].contains("limit=50"), "{}", lines[2]);
    for line in &lines[1..] {
        assert!(line.contains("snapshot_id=7"), "{line}");
    }
    // A value the parameter's schema refuses is not pinned, so the
    // smaller page is a new request rather than a refused one.
    let definition = &ops["get_browser_snapshot"].2;
    for (field, pinned) in [
        (json!("7"), Some("7")),
        (json!("0"), None),
        (json!("7; drop"), None),
        (json!(7), None),
        (json!(null), None),
    ] {
        let mut params = BTreeMap::from([("limit".to_owned(), "100".to_owned())]);
        let result = serde_json::to_vec(&json!({"snapshot_id": field})).unwrap();
        pin_pages(&spec, "x-reb-mcp-page", definition, &result, &mut params);
        assert_eq!(
            params.get("snapshot_id").map(String::as_str),
            pinned,
            "{field}"
        );
    }
}

#[test]
fn page_parameters_halve_from_their_value_or_default_down_to_one() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let definition = &ops["get_wasm_value_flow"].2;
    let given = BTreeMap::from([("node_limit".to_owned(), "1000".to_owned())]);
    let shrunk = shrunk_pages("x-reb-mcp-page", definition, &given).unwrap();
    assert_eq!(shrunk["node_limit"], "500");
    assert_eq!(
        shrunk["source_limit"], "50",
        "from the schema default of 100"
    );
    assert_eq!(shrunk["sink_limit"], "50");
    assert_eq!(shrunk["join_limit"], "32");
    let floor = BTreeMap::from_iter(
        ["node_limit", "source_limit", "sink_limit", "join_limit"]
            .map(|name| (name.to_owned(), "1".to_owned())),
    );
    assert!(shrunk_pages("x-reb-mcp-page", definition, &floor).is_none());
    let unpaged = &ops["get_health"].2;
    assert!(shrunk_pages("x-reb-mcp-page", unpaged, &BTreeMap::new()).is_none());
    assert!(oversized(&vec![b' '; 131_073], 131_072));
    assert!(!oversized(br#"{"a":1}"#, 131_072));
    // Pretty-printed form counts: a compact body under the limit can still
    // print over it.
    let compact = format!("[{}]", vec!["1"; 40_000].join(","));
    assert!(oversized(compact.as_bytes(), 100_000));
}
