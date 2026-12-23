//! Smaller pages for results too large to inline, the page each continues, and
//! the arguments of the one after it.
use super::super::schema::{PART, defaults, input_schema, reads_parts, schema_violation};
use super::*;
use serde_json::{Map, Value};

fn full(base: &str) -> Connection<'_> {
    Connection {
        base,
        admission: Admission::flags(true, true, true),
        timeout: 5.0,
        expected_instance: None,
    }
}

fn query(line: &str, name: &str) -> Option<String> {
    let target = line.split(' ').nth(1)?;
    target.split_once('?')?.1.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// Whether some form of `schema` has a value at `steps`.
fn declares(spec: &Value, schema: &Value, steps: &[&str]) -> bool {
    let schema = super::super::resolve(spec, schema).unwrap();
    let Some((step, rest)) = steps.split_first() else {
        return true;
    };
    if *step == "*" {
        return declares(spec, &schema["items"], rest);
    }
    ["oneOf", "anyOf", "allOf"].iter().any(|form| {
        schema[*form]
            .as_array()
            .is_some_and(|forms| forms.iter().any(|form| declares(spec, form, steps)))
    }) || schema["properties"]
        .get(*step)
        .is_some_and(|field| declares(spec, field, rest))
        // A member required without a schema of its own.
        || schema["properties"].is_null()
            && schema["required"]
                .as_array()
                .is_some_and(|required| required.contains(&json!(step)))
}

/// Every read either pages with a rule for its next page or is read on in
/// parts, and what the paging rules name exists: the parameters in the
/// operation, the result fields in its response schema.
#[test]
fn every_read_can_be_read_to_its_end() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let mut paged = 0;
    for (name, (_, _, definition)) in &ops {
        if super::super::listing::binary_response(definition) {
            continue;
        }
        let input = input_schema(&spec, definition).unwrap();
        if read_only_eligible(&spec, definition) || definition.get("requestBody").is_none() {
            assert!(reads_parts(&spec, definition), "{name}");
            assert!(!input["properties"][PART].is_null(), "{name}");
        } else {
            assert!(input["properties"][PART].is_null(), "{name}");
        }
        let declared = |parameter: &str| {
            definition["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|listed| listed["name"] == parameter && listed["in"] == "query")
        };
        for parameter in definition["x-reb-mcp-defaults"]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
        {
            assert!(declared(parameter), "{name} sends undeclared {parameter}");
        }
        let extension = &definition["x-reb-mcp-page"];
        if extension.is_null() {
            continue;
        }
        paged += 1;
        let schema = &definition["responses"]["200"]["content"]["application/json"]["schema"];
        let field = |pointer: &Value| {
            let pointer = pointer.as_str().unwrap();
            let steps = pointer.trim_start_matches('/').split('/');
            assert!(
                declares(&spec, schema, &steps.collect::<Vec<_>>()),
                "{name} has no {pointer}"
            );
        };
        let page = Pages::of(&spec, definition, "x-reb-mcp-page").unwrap();
        for parameter in extension["parameters"].as_array().unwrap() {
            let parameter = parameter.as_str().unwrap();
            assert!(declared(parameter), "{name} pages undeclared {parameter}");
            // Without a value to start from, a page could not be lowered. This
            // one has a default for each form of its answer; only a limit the
            // call gave is lowered, and a page over the limit is cut otherwise.
            if name == "get_recording_dispatchers" {
                continue;
            }
            let started = BTreeMap::from_iter(defaults(definition));
            let said = page.describe(&Map::new(), &started, &Value::Null);
            assert!(
                said["limits"][parameter].as_u64() >= Some(1),
                "{name} has no default {parameter}"
            );
        }
        for (parameter, pinned) in extension["pin"].as_object().into_iter().flatten() {
            assert!(declared(parameter), "{name} pins undeclared {parameter}");
            assert!(
                !extension["parameters"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(parameter)),
                "{name} pins its own page parameter {parameter}"
            );
            field(pinned);
        }
        for parameter in extension["drop"].as_array().into_iter().flatten() {
            assert!(declared(parameter.as_str().unwrap()), "{name}");
        }
        let rules = extension["next"].as_array().unwrap();
        assert!(!rules.is_empty(), "{name} says no next page");
        for rule in rules {
            for parameter in rule["given"].as_object().into_iter().flat_map(Map::keys) {
                assert!(declared(parameter), "{name} asks for {parameter}");
            }
            for pointer in rule["when"].as_object().into_iter().flat_map(Map::keys) {
                field(&json!(pointer));
            }
            rule["more"]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(field);
            for (parameter, pointers) in rule["cursor"].as_object().unwrap() {
                assert!(declared(parameter), "{name} continues with {parameter}");
                match pointers {
                    Value::Array(pointers) => pointers.iter().for_each(field),
                    pointer => field(pointer),
                }
            }
            for (parameter, pointer) in rule["end"].as_object().into_iter().flatten() {
                assert!(!rule["cursor"][parameter].is_null(), "{name}");
                field(pointer);
            }
            for parameter in rule["set"].as_object().into_iter().flat_map(Map::keys) {
                assert!(declared(parameter), "{name} sets {parameter}");
            }
        }
    }
    assert!(paged >= 28, "{paged}");
}

/// A snapshot page too large to inline is asked again smaller, and every
/// smaller page carries the snapshot_id of the page it replaces, so the
/// backend pages the stored walk instead of walking the page once per
/// round.
#[tokio::test]
async fn smaller_snapshot_pages_continue_the_same_snapshot() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let page = |nodes: usize, next: Option<usize>| {
        let nodes: Vec<_> = (0..nodes)
            .map(|index| {
                json!({"ref": format!("e{}", index + 1), "role": "link",
                    "name": "n".repeat(2000), "depth": 1})
            })
            .collect();
        json!({"ok": true, "snapshot_id": "7", "url": "https://demo.example/",
            "viewport": {"width": 800, "height": 600}, "page_text": false,
            "nodes": nodes, "offset": 0, "returned": 0, "total": 400,
            "next_offset": next, "text_nodes_withheld": 0, "truncated": false,
            "truncation": null})
    };
    // 200 and 100 nodes of 2000 characters are over the inline limit;
    // one node is not.
    let bodies = vec![page(200, Some(200)), page(100, Some(100)), page(1, Some(1))];
    let (base, requests) = serve_recording(bodies);
    let call = json!({"name": "get_browser_snapshot", "arguments": {}});
    let result = call_tool(&spec, &ops, full(&base), &call).await;
    assert_eq!(result["isError"], false, "{result}");
    let lines: Vec<String> = requests.try_iter().collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(query(&lines[0], "snapshot_id"), None);
    let limits = lines[1..]
        .iter()
        .map(|line| {
            assert_eq!(query(line, "snapshot_id").as_deref(), Some("7"), "{line}");
            query(line, "limit").unwrap().parse::<u64>().unwrap()
        })
        .collect::<Vec<_>>();
    // In proportion to the answer's size, which reaches a page that fits in
    // fewer requests than halving, and never less than half.
    assert!(limits[0] < 100 && limits[0] > 40, "{limits:?}");
    assert!(limits[1] <= limits[0] / 2, "{limits:?}");
    let said = &result["structuredContent"]["mcp_page"];
    assert_eq!(said["limits"]["limit"], limits[1]);
    assert_eq!(said["lowered_from"]["limit"], 200);
    // The next page starts from what this call asked for, not from what one
    // large row lowered it to.
    assert_eq!(said["next"], json!({"offset": 1, "snapshot_id": "7"}));
    // A value the parameter's schema refuses is not pinned, so the
    // smaller page is a new request rather than a refused one.
    let pages = Pages::of(&spec, &ops["get_browser_snapshot"].2, "x-reb-mcp-page").unwrap();
    for (field, pinned) in [
        (json!("7"), Some("7")),
        (json!("0"), None),
        (json!("7; drop"), None),
        (json!(7), Some("7")),
        (json!(null), None),
    ] {
        let mut params = BTreeMap::from([("limit".to_owned(), "100".to_owned())]);
        pages.pin(&json!({"snapshot_id": field}), &mut params);
        assert_eq!(
            params.get("snapshot_id").map(String::as_str),
            pinned,
            "{field}"
        );
    }
}

/// The first request waits for the index. The smaller pages and the next one
/// continue what it found, so none of them waits again.
#[tokio::test]
async fn only_the_first_page_waits_for_the_index() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let page = |rows: usize| {
        json!({"through": "9", "next_offset": rows, "total": 9,
            "requests": vec![json!({"path": "p".repeat(2000)}); rows]})
    };
    let (base, requests) = serve_recording(vec![page(100), page(2)]);
    let call = json!({"name": "get_requests", "arguments": {"wait_ms": 1000}});
    let result = call_tool(&spec, &ops, full(&base), &call).await;
    assert_eq!(result["isError"], false, "{result}");
    let lines: Vec<String> = requests.try_iter().collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(query(&lines[0], "wait_ms").as_deref(), Some("1000"));
    assert_eq!(query(&lines[1], "wait_ms"), None);
    assert_eq!(query(&lines[1], "through").as_deref(), Some("9"));
    assert_eq!(
        result["structuredContent"]["mcp_page"]["next"],
        json!({"offset": "2", "through": "9"})
    );
}

/// An answer over what one response may hold in memory is asked for again
/// smaller too, where it used to be an error.
#[tokio::test]
async fn a_page_over_the_memory_limit_is_lowered() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let huge = json!({"log": {"entries": ["x".repeat(65 * 1024 * 1024)]}});
    let small = json!({"log": {"version": "1.2", "entries": [], "_reb": {
        "index": {"through": "90"},
        "page": {"offset": 0, "limit": 1, "totals": {"rows": 3}, "next_offset": 1}}}});
    let (base, requests) = serve_recording(vec![huge, small]);
    let call = json!({"name": "export_requests_har", "arguments": {}});
    let result = call_tool(&spec, &ops, full(&base), &call).await;
    assert_eq!(result["isError"], false);
    let lines: Vec<String> = requests.try_iter().collect();
    assert_eq!(query(&lines[0], "limit").as_deref(), Some("50"));
    assert_eq!(query(&lines[1], "limit").as_deref(), Some("1"));
    let page = &result["structuredContent"]["mcp_page"];
    assert_eq!(page["lowered_from"]["limit"], 50);
    assert_eq!(page["next"]["offset"], 1);
    assert_eq!(page["next"]["through"], "90");
    // One row that is too large on its own is named as missing, and the pages
    // after it stay in reach.
    let huge = json!({"log": {"entries": ["x".repeat(65 * 1024 * 1024)]}});
    let (base, requests) = serve_recording(vec![huge.clone(), huge]);
    let call = json!({"name": "export_requests_har",
        "arguments": {"offset": 7, "through": "90"}});
    let result = call_tool(&spec, &ops, full(&base), &call).await;
    assert_eq!(requests.try_iter().count(), 2);
    assert_eq!(result["isError"], true);
    let answer = &result["structuredContent"];
    let error = answer["error"].as_str().unwrap();
    assert!(
        error.contains("offset 7") && error.contains("--output"),
        "{error}"
    );
    assert_eq!(
        answer["mcp_page"]["next"],
        json!({"offset": 8, "through": "90"})
    );
}

/// A ranking has no cursor, so a smaller page would drop places that nothing
/// leads to. It is cut instead, and its parts hold every one.
#[tokio::test]
async fn an_answer_without_pages_is_cut_and_not_lowered() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let places = vec![json!({"handlers": "h".repeat(10_000)}); 20];
    let ranking = json!({"stream": "1", "dispatchers": places, "complete": true});
    let (base, requests) = serve_recording(vec![ranking]);
    let call = json!({"name": "get_recording_dispatchers",
        "arguments": {"stream": "1", "limit": "20"}});
    let result = call_tool(&spec, &ops, full(&base), &call).await;
    assert_eq!(requests.try_iter().count(), 1);
    let answer = &result["structuredContent"];
    assert!(answer.get("mcp_page").is_none(), "{answer}");
    let places = answer["document"]["dispatchers"].as_array().unwrap();
    assert_eq!(places.len(), 20);
    assert!(
        places
            .iter()
            .all(|place| place["handlers"]["part"].is_string())
    );
    assert_eq!(answer["arguments"]["limit"], "20");
}

#[test]
fn page_parameters_are_lowered_by_the_answer_size_down_to_one() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let pages = |name: &str| Pages::of(&spec, &ops[name].2, "x-reb-mcp-page");
    let flow = pages("get_wasm_value_flow").unwrap();
    let given = BTreeMap::from([("node_limit".to_owned(), "1000".to_owned())]);
    let halved = flow.shrunk(&given, 110, 100).unwrap();
    assert_eq!(halved["node_limit"], "500");
    assert_eq!(
        halved["source_limit"], "50",
        "from the schema default of 100"
    );
    assert_eq!(halved["sink_limit"], "50");
    assert_eq!(halved["join_limit"], "32");
    // Ten times too large: a tenth of the page, less a tenth for uneven rows.
    let tenth = flow.shrunk(&given, 1_000, 100).unwrap();
    assert_eq!(tenth["node_limit"], "90");
    let floor = BTreeMap::from_iter(
        ["node_limit", "source_limit", "sink_limit", "join_limit"]
            .map(|name| (name.to_owned(), "1".to_owned())),
    );
    assert!(flow.shrunk(&floor, 1_000, 100).is_none());
    assert!(pages("get_health").is_none());
}

/// The next page each operation's answer leads to, and that its arguments are
/// ones the tool accepts.
#[test]
fn the_next_page_follows_the_answers_own_cursor() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    for (name, arguments, answer, next) in [
        // A store read forward goes on while it was cut, and ends when it was not.
        (
            "get_events",
            json!({"after": "0", "type": "gap"}),
            json!({"query": {"direction": "forward", "limited": true, "budget_exhausted": false,
                "next_after": "41"}}),
            json!({"after": "41", "type": "gap"}),
        ),
        (
            "get_events",
            json!({"after": "0"}),
            json!({"query": {"direction": "forward", "limited": false, "budget_exhausted": false,
                "next_after": "41"}}),
            Value::Null,
        ),
        // A read that stopped at its budget with no row still goes on.
        (
            "get_artifacts",
            json!({"after": "0"}),
            json!({"query": {"direction": "forward", "limited": false, "budget_exhausted": true,
                "next_after": "9000"}}),
            json!({"after": "9000"}),
        ),
        (
            "get_events",
            json!({"before": "90"}),
            json!({"query": {"direction": "backward", "limited": true, "next_before": "50"}}),
            json!({"before": "50"}),
        ),
        // The newest window leads into the older records.
        (
            "get_events",
            json!({}),
            json!({"event_window": {"next_before": "700"}, "events": []}),
            json!({"before": "700"}),
        ),
        // The joins of a page are read to their end before the next page of
        // nodes, which starts its own joins over.
        (
            "get_wasm_value_flow",
            json!({"artifact_id": "3", "function": 1, "node_offset": 256}),
            json!({"node_count": 900, "next_node_offset": 512,
                "joins": [{"next_incoming_offset": null}, {"next_incoming_offset": 64}]}),
            json!({"artifact_id": "3", "function": 1, "node_offset": 256, "join_offset": 64}),
        ),
        // Three lists of one answer: a finished one goes past its end instead
        // of starting over.
        (
            "get_wasm_value_flow",
            json!({"artifact_id": "3", "function": 1, "join_offset": 64}),
            json!({"node_count": 900, "next_node_offset": 500, "joins": [],
                "sources": {"filtered_count": 4, "next_offset": null},
                "sinks": {"filtered_count": 150, "next_offset": 100}}),
            json!({"artifact_id": "3", "function": 1, "node_offset": 500, "source_offset": 4,
                "sink_offset": 100, "join_offset": 0}),
        ),
        (
            "get_xrefs",
            json!({"kind": "artifact", "session_id": "7", "artifact_id": "3"}),
            json!({"snapshot": "77", "pages": {"in": {"next_offset": null},
                "out": {"next_offset": 100}}}),
            json!({"kind": "artifact", "session_id": "7", "artifact_id": "3", "snapshot": "77",
                "offset": 100}),
        ),
        // A byte offset finds the first page; the pages after it name the
        // function and line it found.
        (
            "get_wasm_pseudocode",
            json!({"artifact_id": "3", "byte_offset": 4096, "view": "text"}),
            json!({"function_index": 12,
                "window": {"line_offset": 40, "next_line_offset": 240}}),
            json!({"artifact_id": "3", "view": "text", "function": 12, "line_offset": 240}),
        ),
        // A recording is read on in the direction it was read in, and a place
        // that only found the first page is left behind.
        (
            "get_recording_steps",
            json!({"stream": "1", "from_word": "90"}),
            json!({"next": {"step": 40, "skip": 1}, "previous": {"step": 7, "skip": 0}}),
            json!({"stream": "1", "from_step": "40", "skip": "1"}),
        ),
        (
            "get_recording_steps",
            json!({"stream": "1", "before_step": "90"}),
            json!({"next": {"step": 90, "skip": 0}, "previous": {"step": 7, "skip": 2}}),
            json!({"stream": "1", "before_step": "7", "before_skip": "2"}),
        ),
        (
            "get_recording_steps",
            json!({"stream": "1", "before_step": "7"}),
            json!({"next": {"step": 7, "skip": 0}, "previous": null}),
            Value::Null,
        ),
        (
            "get_recording_dispatchers",
            json!({"stream": "1", "kind": "js", "id": "4", "offset": "9", "after_step": "30"}),
            json!({"sequence": {"next_cursor": "77.0123456789abcdef"}}),
            json!({"stream": "1", "kind": "js", "id": "4", "offset": "9",
                "cursor": "77.0123456789abcdef"}),
        ),
        (
            "get_wasm_pseudocode",
            json!({"artifact_id": "3", "function": 12}),
            json!({"function_index": 12, "window": {"line_offset": 0, "next_line_offset": null}}),
            Value::Null,
        ),
    ] {
        let definition = &ops[name].2;
        let pages = Pages::of(&spec, definition, "x-reb-mcp-page").unwrap();
        let said =
            pages.describe(arguments.as_object().unwrap(), &BTreeMap::new(), &answer)["next"]
                .clone();
        if !said.is_null() {
            let schema = input_schema(&spec, definition).unwrap();
            assert_eq!(schema_violation(&schema, &said), Ok(None), "{name}: {said}");
        }
        assert_eq!(said, next, "{name} {arguments}");
    }
}

/// What narrows a read is named from the operation, without the parameters the
/// call already gave or that only choose a page.
#[test]
fn a_cut_answer_names_the_filters_that_narrow_it() {
    let spec = specification().unwrap();
    let ops = operations(&spec).unwrap();
    let narrow = |name: &str, arguments: Value, limit: &str| {
        let params = BTreeMap::from([("limit".to_owned(), limit.to_owned())]);
        let definition = &ops[name].2;
        let pages = Pages::of(&spec, definition, "x-reb-mcp-page");
        narrowing(
            &spec,
            definition,
            pages,
            arguments.as_object().unwrap(),
            &params,
        )
    };
    let text = narrow("get_events", json!({"type": "gap"}), "1");
    assert!(text.contains("limit cannot be lower"), "{text}");
    assert!(text.contains("category"), "{text}");
    for given in ["type,", "after", "before"] {
        assert!(!text.contains(given), "{given}: {text}");
    }
    // A page that can still be smaller names its size among what to set.
    let text = narrow("get_events", json!({"type": "gap"}), "5");
    assert!(!text.contains("cannot be lower"), "{text}");
    assert!(text.contains("limit"), "{text}");
    assert_eq!(narrow("get_health", json!({}), "1"), "");
}
