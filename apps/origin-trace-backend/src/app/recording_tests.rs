//! The recording routes against a recording written beside the event store:
//! each answer fits its contract schema, paging walks the executed
//! instructions the independent writer recorded, errors say what is missing,
//! and no answer carries a key that names content.

mod not_yet;

use super::recording::{MAX_BUDGET_MS, rest_of_sequence};
use super::*;
use crate::recording_stream::dispatch::From;
use crate::recording_stream::tests::{
    dispatch_labels::in_parts,
    dispatch_small::{LONG, built, read, switched, wasm_from_one_call},
    files::{Disk, StreamSpec},
    reader::{looped, scripted, scripted_at},
};
use crate::validation;
use clap::Parser;
use serde_json::Value;

pub(super) async fn app_in(folder: &std::path::Path) -> Arc<App> {
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = folder.join("events.jsonl");
    options.trace_store = folder.join("trace.jsonl");
    options.signal_store = folder.join("signals.jsonl");
    options.artifacts = folder.join("artifacts");
    options.api_collection = folder.join("collection.json");
    options.local_analyst = folder.join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    App::new(options, 0).await
}

/// The route, the schema its answer must fit, and the query.
async fn ask(app: &App, route: &str, query: &str) -> Result<Value> {
    let q = Query::new(query);
    let (answer, schema) = match route {
        "streams" => (
            app.recording_streams_route(q).await,
            "RecordingStreams".to_owned(),
        ),
        "functions" => {
            let schema = if query.contains("&function=") || query.contains("kind=js&id=") {
                "RecordingFunctionSummary"
            } else {
                "RecordingFunctions"
            };
            (app.recording_functions_route(q).await, schema.to_owned())
        }
        "steps" => (
            app.recording_steps_route(q).await,
            "RecordingSteps".to_owned(),
        ),
        "site" => (
            app.recording_site_route(q).await,
            "RecordingSite".to_owned(),
        ),
        "dispatchers" => (
            app.recording_dispatchers_route(q).await,
            if query.contains("&offset=") {
                "RecordingDispatchSequence".to_owned()
            } else {
                "RecordingDispatchers".to_owned()
            },
        ),
        "source" => (
            app.recording_source_route(q).await,
            "RecordingFunctionSource".to_owned(),
        ),
        "locate" => (
            app.recording_locate_route(q).await,
            "RecordingLocate".to_owned(),
        ),
        _ => unreachable!(),
    };
    let value = answer?;
    validation::schema(&schema, &value, 500).unwrap_or_else(|error| {
        panic!("{route}?{query} does not fit {schema}: {error:?}\n{value:#}")
    });
    // The one read of captured text is listed only with content.
    if route != "source" {
        keys_name_no_content(&value);
    }
    Ok(value)
}

/// The keys an MCP client withholds as content: none may name a field here.
fn keys_name_no_content(value: &Value) {
    const CONTENT: [&str; 23] = [
        "original_source",
        "transformed_source",
        "deobfuscated_source",
        "source_text",
        "representation",
        "bytecode",
        "bytecode_preview",
        "module_bytes",
        "base64",
        "disassembly",
        "text",
        "body",
        "source",
        "code",
        "script",
        "payload",
        "content",
        "hex",
        "preview",
        "literal",
        "expression",
        "raw",
        "value",
    ];
    match value {
        Value::Object(fields) => {
            for (key, inner) in fields {
                assert!(!CONTENT.contains(&key.as_str()), "{key} names content");
                keys_name_no_content(inner);
            }
        }
        Value::Array(items) => items.iter().for_each(keys_name_no_content),
        _ => {}
    }
}

fn status(result: Result<Value>) -> u16 {
    result.expect_err("an error answer").status
}

#[tokio::test]
async fn a_session_without_a_recording_says_so_and_names_no_stream() {
    let folder = tempfile::tempdir().unwrap();
    let app = app_in(folder.path()).await;
    let streams = ask(&app, "streams", "").await.unwrap();
    assert_eq!(streams["recorded"], false);
    assert_eq!(streams["streams"], json!([]));
    for (route, query) in [
        ("functions", "stream=1"),
        ("steps", "stream=1"),
        ("site", "stream=1&kind=wasm&id=1&function=0&offset=0"),
        ("dispatchers", "stream=1"),
        ("locate", "stream=1&process_id=1&sequence=1"),
    ] {
        let answer = app_route(&app, route, query).await;
        assert_eq!(status(answer), 404, "{route}");
    }
    app.stop().await;
}

#[tokio::test]
async fn a_javascript_function_says_where_the_text_of_its_script_is() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, scripted(), "ended")], true);
    let app = app_in(disk.session()).await;
    let reader = app.recordings.reader(disk.session(), 1).unwrap();
    reader.set_checkpoint_interval(8);
    reader.build(None).unwrap();
    let listed = ask(&app, "functions", "stream=1&kind=js").await.unwrap();
    let functions = listed["functions"].as_array().unwrap();
    assert_eq!(functions.len(), 2, "{listed:#}");
    for (n, row) in functions.iter().enumerate() {
        let location = &row["function"]["text_location"];
        assert_eq!(location["script_id"], n + 1, "{row:#}");
        assert_eq!(location["missing"], false);
        assert!(location["blob"].as_u64().unwrap() > 0, "{row:#}");
        assert_eq!(location["sha256"].as_str().unwrap().len(), 64);
        assert!(location["utf16_units"].as_u64().unwrap() > 0);
        assert_eq!(location["name_sha256"].as_str().unwrap().len(), 64);
        // One function's summary says the same.
        let one = ask(&app, "functions", &format!("stream=1&kind=js&id={n}"))
            .await
            .unwrap();
        assert_eq!(
            one["summary"]["function"]["text_location"], *location,
            "{one:#}"
        );
    }
    // The text itself is in no answer: it is a script of this form.
    assert!(!listed.to_string().contains("function f0"), "{listed:#}");
    // A step names the function and no location.
    let steps = ask(&app, "steps", "stream=1&detail=call").await.unwrap();
    assert!(
        steps["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["function"].get("text_location").is_none()),
        "{steps:#}"
    );
    app.stop().await;
}

#[tokio::test]
async fn where_a_scripts_text_starts_is_in_the_answer_and_fits_the_schema() {
    // Two scripts: the first with negative offsets, the second with both 0.
    let disk = Disk::new();
    disk.write(
        &[StreamSpec::new(1, scripted_at([(-5, 9), (0, 0)]), "ended")],
        true,
    );
    let app = app_in(disk.session()).await;
    let reader = app.recordings.reader(disk.session(), 1).unwrap();
    reader.set_checkpoint_interval(8);
    reader.build(None).unwrap();
    let listed = ask(&app, "functions", "stream=1&kind=js").await.unwrap();
    let rows = listed["functions"].as_array().unwrap();
    let location = |n: usize| &rows[n]["function"]["text_location"];
    assert_eq!(location(0)["line_offset"], -5, "{listed:#}");
    assert_eq!(location(0)["column_offset"], 9);
    assert_eq!(location(1)["line_offset"], 0);
    assert_eq!(location(1)["column_offset"], 0);
    // No file, line or column of a position is in the answer.
    for key in ["file", "line", "column", "source_url"] {
        assert!(location(0).get(key).is_none(), "{key} is in {listed:#}");
    }
    // One function's summary says the same.
    let one = ask(&app, "functions", "stream=1&kind=js&id=0")
        .await
        .unwrap();
    assert_eq!(one["summary"]["function"]["text_location"], *location(0));
    app.stop().await;
}

/// The route without the schema check, for answers that are errors.
async fn app_route(app: &App, route: &str, query: &str) -> Result<Value> {
    let q = Query::new(query);
    match route {
        "streams" => app.recording_streams_route(q).await,
        "functions" => app.recording_functions_route(q).await,
        "steps" => app.recording_steps_route(q).await,
        "site" => app.recording_site_route(q).await,
        "dispatchers" => app.recording_dispatchers_route(q).await,
        "locate" => app.recording_locate_route(q).await,
        "source" => app.recording_source_route(q).await,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn the_routes_walk_the_recorded_execution_and_refuse_what_is_not_asked_well() {
    let (words, truth) = looped(3, 2);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let app = app_in(disk.session()).await;
    // The index is built here, in small stretches, so a later read opens at a
    // checkpoint and not at the start.
    let reader = app.recordings.reader(disk.session(), 1).unwrap();
    reader.set_checkpoint_interval(8);
    reader.build(None).unwrap();

    let streams = ask(&app, "streams", "").await.unwrap();
    assert_eq!(streams["recorded"], true);
    assert_eq!(streams["streams"].as_array().unwrap().len(), 1);
    let stream = &streams["streams"][0];
    assert_eq!(stream["stream"], 1);
    assert_eq!(stream["verdict"]["verdict"], "whole", "{stream:#}");
    assert_eq!(stream["progress"]["complete"], true);

    // The functions the stream ran, then one function's counts.
    let listed = ask(&app, "functions", "stream=1").await.unwrap();
    let functions = listed["functions"].as_array().unwrap();
    assert_eq!(functions.len(), 2, "{listed:#}");
    assert!(listed["next_cursor"].is_null());
    let module = functions[0]["function"]["id"].as_u64().unwrap();
    let looping = functions
        .iter()
        .find(|f| f["function"]["function"] == 1)
        .expect("the looping function");
    assert_eq!(looping["entered"], 2);
    let summary = ask(
        &app,
        "functions",
        &format!("stream=1&kind=wasm&id={module}&function=1"),
    )
    .await
    .unwrap();
    assert_eq!(summary["summary"]["entered"], 2);
    let branches = summary["summary"]["branches"].as_array().unwrap();
    let site = branches
        .iter()
        .find(|b| b["loop_site"] == true)
        .expect("the loop's branch");
    // Two entries of a loop that runs three times take its back edge twice.
    assert_eq!(site["outcomes"], json!([[0, 2], [1, 4]]), "{site:#}");
    assert_eq!(summary["summary"]["callees"][0]["function"]["function"], 0);
    // A page of one function lists the rest by cursor.
    let first = ask(&app, "functions", "stream=1&limit=1").await.unwrap();
    assert_eq!(first["functions"].as_array().unwrap().len(), 1);
    let cursor = first["next_cursor"].as_str().expect("a second page");
    let second = ask(
        &app,
        "functions",
        &format!("stream=1&limit=1&cursor={cursor}"),
    )
    .await
    .unwrap();
    assert_eq!(second["functions"].as_array().unwrap().len(), 1);
    assert_ne!(first["functions"][0], second["functions"][0]);

    // Every executed instruction, in pages, equals what the writer ran.
    let mut seen = Vec::new();
    let mut query = "stream=1&detail=instruction&limit=7".to_owned();
    loop {
        let page = ask(&app, "steps", &query).await.unwrap();
        for item in page["items"].as_array().unwrap() {
            if item["kind"] == "instruction" {
                seen.push((
                    item["instance"].as_u64().unwrap() as u32,
                    item["function"]["function"].as_u64().unwrap() as u32,
                    item["offset"].as_u64().unwrap() as u32,
                ));
            }
        }
        match page["next"].as_object() {
            Some(next) => {
                query = format!(
                    "stream=1&detail=instruction&limit=7&from_step={}&skip={}",
                    next["step"], next["skip"]
                )
            }
            None => break,
        }
    }
    assert_eq!(seen, truth);

    // The same walk backward from the end reads the same last page.
    let back = ask(
        &app,
        "steps",
        &format!(
            "stream=1&detail=instruction&limit=5&before_step={}",
            truth.len() + 10
        ),
    )
    .await
    .unwrap();
    let last: Vec<_> = back["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "instruction")
        .map(|i| i["offset"].as_u64().unwrap() as u32)
        .collect();
    assert!(!last.is_empty() && last.len() <= 5);
    assert_eq!(
        last,
        truth[truth.len() - last.len()..]
            .iter()
            .map(|t| t.2)
            .collect::<Vec<_>>()
    );

    // Calls and branches are coarser readings of the same walk.
    let calls = ask(&app, "steps", "stream=1&detail=call&limit=1000")
        .await
        .unwrap();
    assert_eq!(
        calls["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "call")
            .count(),
        8
    );
    let branches = ask(&app, "steps", "stream=1&detail=branch&limit=1000")
        .await
        .unwrap();
    // Branch detail is the calls and returns with the decisions between them.
    let (decisions, others): (Vec<Value>, Vec<Value>) = branches["items"]
        .as_array()
        .unwrap()
        .iter()
        .cloned()
        .partition(|i| i["kind"] == "branch");
    assert_eq!(decisions.len(), 6, "{branches:#}");
    assert_eq!(json!(others), calls["items"]);

    // Every execution of one site, and the place of an event.
    let hits = ask(
        &app,
        "site",
        &format!(
            "stream=1&kind=wasm&id={module}&function=1&offset={}&limit=2",
            site["offset"]
        ),
    )
    .await
    .unwrap();
    assert_eq!(hits["site"]["hits"].as_array().unwrap().len(), 2);
    assert_eq!(hits["site"]["hits"][0]["outcome"], 1);
    let located = ask(&app, "locate", "stream=1&process_id=501&sequence=101")
        .await
        .unwrap();
    assert_eq!(located["located"]["event"]["sequence"], 101);
    assert!(
        located["located"]["stack"].as_array().unwrap().is_empty(),
        "{located:#}"
    );

    // What is not asked well, and what is not there.
    let bad = [
        ("steps", "stream=1&detail=bytes"),
        ("steps", "stream=1&before_step=5&from_step=2"),
        ("steps", "stream=1&before_skip=1"),
        ("steps", "stream=1&from_step=1&from_word=2"),
        ("steps", "stream=1&budget_ms=0"),
        ("steps", "stream=1&budget_ms=10001"),
        ("steps", "stream=1&nonsense=1"),
        ("steps", "stream=1&limit=nope"),
        ("steps", ""),
        ("functions", "stream=1&function=1"),
        ("functions", "stream=1&kind=js&id=1&function=1"),
        ("functions", "stream=1&cursor=bogus"),
        ("functions", "stream=1&kind=x"),
        ("site", "stream=1&id=1&function=0&offset=0"),
        ("site", "stream=1&kind=js&id=1&function=1&offset=0"),
        ("locate", "stream=1&process_id=1"),
        ("streams", "stream=1"),
    ];
    for (route, query) in bad {
        let answer = app_route(&app, route, query).await;
        assert_eq!(status(answer), 400, "{route}?{query}");
    }
    let missing = [
        ("steps", "stream=2"),
        (
            "functions",
            &format!("stream=1&kind=wasm&id={module}&function=99"),
        ),
        ("locate", "stream=1&process_id=501&sequence=999"),
        (
            "site",
            &format!("stream=1&kind=wasm&id={module}&function=1&offset=1"),
        ),
    ];
    for (route, query) in missing {
        let answer = app_route(&app, route, query).await;
        assert_eq!(status(answer), 404, "{route}?{query}");
    }
    // A function the stream does not define is a wrong question and no damage
    // of the recording, however it is asked.
    for function in [
        format!("kind=wasm&id={module}&function=99"),
        "kind=wasm&id=77&function=0".to_owned(),
        "kind=js&id=999".to_owned(),
    ] {
        for route in ["functions", "site", "dispatchers"] {
            let place = if route == "functions" {
                ""
            } else {
                "&offset=0"
            };
            let error = app_route(&app, route, &format!("stream=1&{function}{place}"))
                .await
                .unwrap_err();
            assert_eq!(
                (error.status, error.message.as_str()),
                (404, "The stream does not show that function running"),
                "{route} {function}"
            );
        }
    }
    let nowhere = format!("stream=1&kind=wasm&id={module}&function=1&offset=999999");
    assert_eq!(
        app_route(&app, "site", &nowhere).await.unwrap_err().message,
        "offset 999999 is no instruction of that function"
    );
    app.stop().await;
}

#[tokio::test]
async fn a_stream_the_reader_cannot_decode_is_an_error_about_the_recording() {
    let (words, _) = looped(3, 1);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    // A flipped byte in a chunk no longer matches the digest the manifest holds.
    let chunk = disk.chunk_path(1, 0);
    let mut bytes = std::fs::read(&chunk).unwrap();
    let last = bytes.len() - 20;
    bytes[last] ^= 0x40;
    std::fs::write(&chunk, bytes).unwrap();
    let app = app_in(disk.session()).await;
    let listed = ask(&app, "streams", "").await.unwrap();
    let verdict = &listed["streams"][0]["verdict"];
    assert_ne!(verdict["verdict"], "whole", "{verdict:#}");
    assert_eq!(verdict["first_failure"]["condition"], 2, "{verdict:#}");
    // Steps over damaged words are an answer about the recording or end at
    // the damage; never a page that hides it.
    match app_route(&app, "steps", "stream=1&detail=instruction&limit=1000").await {
        Err(error) => assert!(matches!(error.status, 422 | 500), "{}", error.message),
        Ok(page) => assert_eq!(page["at_end"], false, "{page:#}"),
    }
    app.stop().await;
}

#[tokio::test]
async fn the_dispatcher_and_the_order_of_its_handlers_are_answers_without_content() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, switched(), "ended")], true);
    let app = app_in(disk.session()).await;
    let reader = app.recordings.reader(disk.session(), 1).unwrap();
    reader.set_checkpoint_interval(8);
    reader.build(None).unwrap();
    let ranked = ask(&app, "dispatchers", "stream=1").await.unwrap();
    let best = &ranked["dispatchers"][0];
    assert_eq!(best["form"], "branch", "{ranked:#}");
    assert_eq!(best["executions"], 6);
    assert_eq!(best["handler_count"], 4);
    assert_eq!(ranked["complete"], true);
    assert_eq!(ranked["index"]["error"], Value::Null);
    let place = format!(
        "stream=1&kind=js&id={}&offset={}",
        best["function"]["id"], best["offset"]
    );
    // Two pages are the whole order, and name handlers the ranking listed.
    let first = ask(&app, "dispatchers", &format!("{place}&limit=4"))
        .await
        .unwrap();
    let cursor = first["sequence"]["next_cursor"].as_str().unwrap();
    let rest = ask(&app, "dispatchers", &format!("{place}&cursor={cursor}"))
        .await
        .unwrap();
    assert_eq!(rest["sequence"]["exhausted"], true, "{rest:#}");
    let names: Vec<&Value> = [&first, &rest]
        .iter()
        .flat_map(|page| page["sequence"]["choices"].as_array().unwrap())
        .map(|choice| &choice["handler"])
        .collect();
    assert_eq!(names.len(), 6);
    assert!(names[0] == names[1] && names[1] == names[2]);
    let handlers = best["handlers"].as_array().unwrap();
    for name in &names {
        assert!(handlers.iter().any(|h| h["handler"] == **name), "{name}");
    }
    for query in [
        "stream=1&kind=js",
        "stream=1&after_step=1",
        "stream=1&cursor=1.0123456789abcdef",
        "stream=1&budget_ms=0",
        "stream=1&kind=js&id=0&offset=1&cursor=7",
        "stream=1&kind=js&id=0&offset=1&after_step=1&cursor=1.0123456789abcdef",
        "stream=1&limit=nope",
        "stream=1&offset=1",
        "stream=1&kind=js&id=0&function=1&offset=1",
        "",
    ] {
        let answer = app_route(&app, "dispatchers", query).await;
        assert_eq!(status(answer), 400, "{query}");
    }
    // A page that was read another way is not gone on with.
    let (step, _) = cursor.split_once('.').unwrap();
    let other = format!("{place}&cursor={step}.0123456789abcdef");
    assert_eq!(status(app_route(&app, "dispatchers", &other).await), 409);
    let nowhere = app_route(&app, "dispatchers", "stream=1&kind=js&id=0&offset=1").await;
    assert_eq!(status(nowhere), 404);
    app.stop().await;
}

/// A handler without source text is counted, not passed over.
#[tokio::test]
async fn a_source_read_says_how_many_handlers_are_wasm() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, wasm_from_one_call(), "ended")], true);
    let app = app_in(disk.session()).await;
    let ranked = ask(&app, "dispatchers", "stream=1&wait_ms=60000")
        .await
        .unwrap();
    let best = &ranked["dispatchers"][0];
    assert_eq!(
        (&best["function"]["kind"], &best["handler_count"]),
        (&json!("js"), &json!(3))
    );
    let place = format!("stream=1&kind=js&id=0&offset={}", best["offset"]);
    let source = ask(&app, "source", &place).await.unwrap();
    assert_eq!(source["functions"], json!([]));
    let said = source["not_javascript"].as_str().unwrap();
    assert!(said.starts_with("3 handlers are Wasm functions"), "{said}");
    app.stop().await;
}

/// A `switch` whose way from label to label cannot be read is ranked in parts.
/// The answer, the row and the order each say so.
#[tokio::test]
async fn a_switch_in_parts_is_named_wherever_it_is_read() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, in_parts(), "ended")], true);
    let app = app_in(disk.session()).await;
    let ranked = ask(&app, "dispatchers", "stream=1&wait_ms=60000")
        .await
        .unwrap();
    assert_eq!(ranked["index"]["complete"], true, "{ranked:#}");
    assert_eq!(ranked["complete"], false);
    let row = &ranked["dispatchers"][0];
    let said = ranked["incomplete"].as_str().unwrap();
    let named = |at: &Value| {
        said.contains(" js:4 at offsets ")
            && said.contains(&format!(" {at}"))
            && !said.contains("more")
    };
    assert!(named(&row["offset"]), "{ranked:#}");
    let part = row["incomplete"].as_str().unwrap();
    assert!(part.starts_with("This is one part of a switch"), "{part}");
    let place = format!("stream=1&kind=js&id=4&offset={}", row["offset"]);
    let order = ask(&app, "dispatchers", &place).await.unwrap();
    assert_eq!(order["incomplete"], part);
    app.stop().await;
}

/// V8 writes "no case of this switch" as the largest number, and a return as a
/// bit like a branch's. Neither may be read as a decision the program took.
#[tokio::test]
async fn a_switch_without_a_case_and_a_return_are_shown_as_such() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, switched(), "ended")], true);
    let app = app_in(disk.session()).await;
    let reader = app.recordings.reader(disk.session(), 1).unwrap();
    reader.build(None).unwrap();

    let steps = ask(&app, "steps", "stream=1&detail=branch&limit=1000")
        .await
        .unwrap();
    let items = steps["items"].as_array().unwrap();
    let missed: Vec<&Value> = items.iter().filter(|i| i["outcome"] == "none").collect();
    assert_eq!(missed.len(), 3, "6, 5 and 4 have no case: {steps:#}");
    let last = items.last().unwrap();
    assert_eq!(
        (&last["kind"], &last["outcome"]),
        (&json!("return"), &Value::Null)
    );
    let every = ask(&app, "steps", "stream=1&detail=instruction&limit=1000")
        .await
        .unwrap();
    let decided = |items: &[Value]| -> Vec<Value> {
        items
            .iter()
            .filter(|i| !i["outcome"].is_null())
            .map(|i| json!([i["step"], i["offset"], i["outcome"]]))
            .collect()
    };
    let end = every["items"].as_array().unwrap().last().unwrap();
    assert_eq!(end["offset"], last["offset"]);
    assert_eq!(end["outcome"], Value::Null, "a return decides nothing");
    assert_eq!(decided(every["items"].as_array().unwrap()), decided(items));

    // The counts and the runs of the site say the same.
    let summary = ask(&app, "functions", "stream=1&kind=js&id=0&function=0")
        .await
        .unwrap();
    let branches = summary["summary"]["branches"].as_array().unwrap();
    assert!(
        branches.iter().all(|b| b["offset"] != end["offset"]),
        "{summary:#}"
    );
    let switch = branches
        .iter()
        .find(|b| b["offset"] == missed[0]["offset"])
        .unwrap();
    assert_eq!(
        switch["outcomes"],
        json!([[0, 1], [1, 1], [2, 1], ["none", 3]])
    );
    let runs = ask(
        &app,
        "site",
        &format!("stream=1&kind=js&id=0&offset={}", missed[0]["offset"]),
    )
    .await
    .unwrap();
    let outcomes: Vec<&Value> = runs["site"]["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| &hit["outcome"])
        .collect();
    assert_eq!(json!(outcomes), json!(["none", "none", "none", 2, 1, 0]));

    // A function has the name its source gives it wherever a read lists it.
    assert_eq!(steps["function_names"], json!({"js:0": "f0"}));
    let range = &summary["summary"]["source_range"];
    assert_eq!(range["name"], "f0", "{summary:#}");
    let listed = ask(&app, "functions", "stream=1").await.unwrap();
    assert_eq!(listed["functions"][0]["source_range"], *range);
    app.stop().await;
}

#[tokio::test]
async fn a_dispatcher_names_the_next_calls_its_keys_and_its_text() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, switched(), "ended")], true);
    let app = app_in(disk.session()).await;

    // A waited read has the whole index, with no mark of a partial one.
    let ranked = ask(&app, "dispatchers", "stream=1&wait_ms=60000")
        .await
        .unwrap();
    assert_eq!(ranked["complete"], true, "{ranked:#}");
    assert_eq!(ranked["index"]["wait"]["timed_out"], false);
    assert_eq!(ranked["index"]["wait"]["timeout_ms"], 60000);
    assert!(ranked.get("incomplete").is_none(), "{ranked:#}");
    let streams = ask(&app, "streams", "wait_ms=60000").await.unwrap();
    assert_eq!(streams["index"]["percent"], 100, "{streams:#}");
    assert_eq!(streams["index"]["complete"], true);
    assert_eq!(streams["index"]["wait"]["timed_out"], false);
    // No wait is the default.
    let at_once = ask(&app, "streams", "wait_ms=0").await.unwrap();
    assert!(at_once["index"].get("wait").is_none(), "{at_once:#}");
    let rests = streams["recording"]["verdict_rests_on"].as_str().unwrap();
    assert!(rests.contains("conditions 1 to 5"), "{rests}");

    // A row's own arguments are accepted as they stand.
    let best = &ranked["dispatchers"][0];
    let arguments = best["sequence_call"]["arguments"].as_object().unwrap();
    assert!(!arguments.contains_key("function"), "{best:#}");
    assert!(best["function"].get("function").is_none(), "{best:#}");
    let place: Vec<String> = arguments
        .iter()
        .map(|(key, value)| format!("{key}={}", value.as_str().unwrap()))
        .collect();
    let place = place.join("&");
    let full = ask(&app, "dispatchers", &place).await.unwrap();
    assert_eq!(full["total_choices"], 6, "{full:#}");
    assert_eq!(full["returned"], 6);
    assert!(full.get("more").is_none());
    // A function index of 0 says nothing and is taken.
    let zero = ask(&app, "dispatchers", &format!("{place}&function=0"))
        .await
        .unwrap();
    assert_eq!(zero["sequence"], full["sequence"]);
    let page = ask(&app, "dispatchers", &format!("{place}&limit=4"))
        .await
        .unwrap();
    assert_eq!(page["total_choices"], 6);
    assert_eq!(page["budget_exhausted"], false);
    let more = page["more"].as_str().unwrap();
    assert!(more.starts_with("4 of 6 choices"), "{more}");
    assert!(more.contains("format=compact"), "{more}");
    // The advice is never what the caller already did.
    let page = ask(
        &app,
        "dispatchers",
        &format!("{place}&format=compact&limit=4"),
    )
    .await
    .unwrap();
    let more = page["more"].as_str().unwrap();
    assert!(!more.contains("format=compact"), "{more}");
    assert!(more.ends_with("or limit up to 10000"), "{more}");

    // The compact form is the same order as columns.
    let compact = ask(&app, "dispatchers", &format!("{place}&format=compact"))
        .await
        .unwrap();
    let columns = &compact["sequence"];
    let mut step = 0;
    for (n, choice) in full["sequence"]["choices"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        step += columns["step_deltas"][n].as_u64().unwrap();
        assert_eq!(choice["step"], step);
        let index = columns["choices"][n].as_u64().unwrap() as usize;
        assert_eq!(choice["handler"], columns["handlers"][index]);
        assert_eq!(choice["depth"], columns["depth"]);
    }

    // A switch's case values are recorded, so they are the keys.
    assert!(
        best["handler_keys"]
            .as_str()
            .unwrap()
            .starts_with("recorded"),
        "{best:#}"
    );
    let mut keys: Vec<i64> = Vec::new();
    let mut defaults = 0;
    for handler in best["handlers"].as_array().unwrap() {
        let selected = &handler["selected_by"];
        assert_eq!(selected["kind"], "switch_case", "{best:#}");
        keys.extend(
            selected["values"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_i64),
        );
        defaults += u32::from(selected["default"] == true);
    }
    keys.sort_unstable();
    assert_eq!((keys, defaults), (vec![1, 2, 3], 1));

    // A wrong offset names the right ones, with no stray word before it.
    let wrong = app_route(&app, "dispatchers", "stream=1&kind=js&id=0&offset=1")
        .await
        .unwrap_err();
    assert_eq!(
        wrong.message,
        format!(
            "offset 1 chooses between no handlers in that function; the offsets that do are {}",
            best["offset"]
        )
    );

    // The range cuts the script's own bytes, and the text is that cut.
    let range = &best["source_range"];
    assert_eq!(range["name"], "f0", "{best:#}");
    assert_eq!(range["artifact_id"], Value::Null);
    let script = "function f0(a) { return a + 0; }";
    assert_eq!(range["start_byte"], 0);
    assert_eq!(range["end_byte"], script.len());
    let source = ask(&app, "source", "stream=1&kind=js&id=0").await.unwrap();
    assert_eq!(source["functions"][0]["source_text"], script, "{source:#}");
    assert_eq!(source["next_cursor"], Value::Null);
    // The handlers of this dispatcher are places inside it.
    let offset = best["offset"].as_u64().unwrap();
    let handlers = ask(
        &app,
        "source",
        &format!("stream=1&kind=js&id=0&offset={offset}"),
    )
    .await
    .unwrap();
    assert_eq!(handlers["total_functions"], 1);
    assert_eq!(handlers["functions"][0]["role"], "dispatcher");

    for (query, expected) in [
        ("stream=1&kind=wasm&id=1", 400),
        ("stream=1&kind=js&id=0&cursor=x", 400),
        ("stream=1&kind=js&id=9", 404),
        ("stream=1&kind=js&id=0&offset=1", 404),
    ] {
        let answer = app_route(&app, "source", query).await;
        assert_eq!(status(answer), expected, "{query}");
    }
    for query in [
        "stream=1&wait_ms=60001",
        "stream=1&format=compact",
        "stream=1&format=short",
    ] {
        let answer = app_route(&app, "dispatchers", query).await;
        assert_eq!(status(answer), 400, "{query}");
    }
    app.stop().await;
}

#[test]
fn a_page_that_ran_out_of_time_does_not_ask_for_a_larger_limit() {
    let (_disk, reader) = built(switched());
    let best = reader.dispatchers(1, LONG).unwrap().dispatchers.remove(0);
    let mut page = read(&reader, &best, From::Start, 4, LONG);
    assert!(!page.exhausted && !page.budget_exhausted);
    page.budget_exhausted = true;
    let two = Duration::from_secs(2);
    let more = rest_of_sequence(&page, true, 1000, two);
    assert_eq!(
        more,
        "4 of 6 choices on this page: pass cursor=sequence.next_cursor, or budget_ms up to 10000 (the page ended at budget_ms=2000, not at its limit)"
    );
    let most = Duration::from_millis(MAX_BUDGET_MS);
    let more = rest_of_sequence(&page, false, 1000, most);
    assert!(!more.contains("up to"), "{more}");
}
