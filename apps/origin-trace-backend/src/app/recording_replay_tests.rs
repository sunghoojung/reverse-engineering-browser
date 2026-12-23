//! A replay beside a light recording: the routes read what it wrote when they
//! are asked to, each answer says where it comes from and fits its schema, and
//! nothing of it shows in the answers about the recording.

use super::{recording_tests::app_in, *};
use crate::recording_stream::{
    replay_values::tests::{F0, before_each_switch},
    tests::{
        dispatch_small::switched,
        files::{Disk, StreamSpec},
    },
    wtf8::utf16_sha256,
};
use crate::validation;
use axum::body::to_bytes;
use serde_json::Value;
use std::path::Path;

/// A light stream that holds every outside input: its begin and its end.
fn light() -> Vec<u64> {
    let header =
        |kind: u64, count: u64, payload: u64| 1u64 << 63 | kind << 56 | count << 48 | payload;
    vec![
        header(0x01, 4, 2),
        1_000,
        0x000f_0007_0001_0002,
        0xabcd,
        4,
        header(0x08, 1, 2),
        5,
    ]
}

/// The folder a replay leaves, with the steps of `words` when there are any.
fn replay(session: &Path, number: u64, run: Option<Value>, words: Option<Vec<u64>>) {
    let folder = session.join("recording-replays").join(number.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    if let Some(words) = words {
        let written = Disk::new();
        written.write(&[StreamSpec::new(1, words, "ended")], true);
        std::fs::rename(
            written.session().join("recording"),
            folder.join("recording"),
        )
        .unwrap();
    }
    if let Some(run) = run {
        std::fs::write(folder.join("run.json"), run.to_string()).unwrap();
    }
}

fn run(verdict: &str) -> Value {
    run_to(verdict, 6)
}

fn run_to(verdict: &str, word: u64) -> Value {
    json!({
        "schema": "reb-recording-replay-run-v1", "derived": true, "verdict": verdict,
        "stream": 1, "word": word, "why": "https://owned.example/private", "place": "secretName",
    })
}

async fn get(app: &App, route: &str, query: &str) -> Result<Value> {
    let path = format!("/api/recording/{route}");
    let response = app.get(&path, query, &HeaderMap::new()).await?;
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Ok(serde_json::from_slice(&bytes).unwrap())
}

/// The answer read from the replay, once it is known to say so and to be what
/// the contract describes.
async fn from_replay(app: &App, route: &str, query: &str, schema: &str) -> Value {
    let answer = get(app, route, &format!("{query}&replay=3")).await.unwrap();
    validation::schema(schema, &answer, 500)
        .unwrap_or_else(|error| panic!("{route} does not fit {schema}: {error:?}\n{answer:#}"));
    assert_eq!(
        answer["replay"],
        json!({"number": 3, "derived": true, "verdict": "matched", "recorded_stream": 1, "agreed_to_word": 6}),
        "{route}"
    );
    answer
}

#[tokio::test]
async fn a_replay_of_a_light_recording_is_read_with_its_steps_and_says_what_it_is() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, light(), "ended")], true);
    let session = disk.session();
    replay(session, 1, Some(run("failed")), Some(switched()));
    replay(session, 2, None, None);
    replay(session, 3, Some(run("matched")), Some(switched()));
    replay(session, 10, Some(run("refused")), None);
    replay(session, 11, Some(json!({"verdict": "matched"})), None);
    std::fs::write(session.join("recording-replays/notes.txt"), b"mine").unwrap();
    std::os::unix::fs::symlink(
        session.join("recording-replays/3"),
        session.join("recording-replays/4"),
    )
    .unwrap();
    let app = app_in(session).await;
    let recorded = app.recordings.reader(session, 1).unwrap();
    recorded.build(None).unwrap();
    let replayed = app
        .recordings
        .reader(&session.join("recording-replays/3"), 1)
        .unwrap();
    replayed.build(None).unwrap();

    // The recording's own answer lists the replays and is about the recording.
    let listed = get(&app, "streams", "").await.unwrap();
    validation::schema("RecordingStreams", &listed, 500).unwrap();
    assert!(listed.get("replay").is_none(), "{listed:#}");
    assert_eq!(listed["streams"][0]["verdict"]["records"], "inputs_only");
    let replays: Vec<_> = listed["replays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|replay| (replay["number"].as_u64(), replay["verdict"].as_str()))
        .map(|(number, verdict)| (number.unwrap(), verdict.unwrap()))
        .collect();
    assert_eq!(
        replays,
        [
            (1, "failed"),
            (2, "unfinished"),
            (3, "matched"),
            (10, "refused"),
            (11, "unfinished")
        ]
    );
    // Why and where a replay stopped can name what the page held.
    let text = listed.to_string();
    assert!(!text.contains("owned.example") && !text.contains("secretName"));
    let refused = get(&app, "steps", "stream=1").await.unwrap_err();
    assert_eq!(refused.status, 409);
    assert!(refused.message.contains("replay"), "{}", refused.message);

    // The same questions about the replay have the steps for an answer.
    let streams = from_replay(&app, "streams", "", "RecordingStreams").await;
    assert_eq!(streams["streams"][0]["verdict"]["verdict"], "whole");
    assert!(streams.get("replays").is_none(), "{streams:#}");
    let functions = from_replay(&app, "functions", "stream=1", "RecordingFunctions").await;
    let function = functions["functions"][0]["function"]["id"]
        .as_u64()
        .unwrap();
    from_replay(
        &app,
        "functions",
        &format!("stream=1&kind=js&id={function}"),
        "RecordingFunctionSummary",
    )
    .await;
    let steps = from_replay(
        &app,
        "steps",
        "stream=1&detail=instruction",
        "RecordingSteps",
    )
    .await;
    assert!(!steps["items"].as_array().unwrap().is_empty());
    let ranked = from_replay(&app, "dispatchers", "stream=1", "RecordingDispatchers").await;
    let best = &ranked["dispatchers"][0];
    assert_eq!(best["executions"], 6, "{ranked:#}");
    let place = format!(
        "stream=1&kind=js&id={}&offset={}",
        best["function"]["id"], best["offset"]
    );
    let sequence = from_replay(&app, "dispatchers", &place, "RecordingDispatchSequence").await;
    assert_eq!(sequence["sequence"]["choices"].as_array().unwrap().len(), 6);
    let site = from_replay(&app, "site", &place, "RecordingSite").await;
    assert_eq!(site["site"]["hits"].as_array().unwrap().len(), 6);

    let texts = from_replay(&app, "source", &place, "RecordingFunctionSource").await;
    assert!(
        !texts["functions"].as_array().unwrap().is_empty(),
        "{texts:#}"
    );

    // What the reader keeps of a replay is in the replay's folder.
    assert!(
        session
            .join("recording-replays/3/recording-index/1.sqlite")
            .is_file()
    );

    // A replay without a verdict, a link in a folder's place, one that is not
    // there, one that wrote nothing, and a question a replay cannot answer.
    for (route, query, status) in [
        ("streams", "replay=1", 404),
        ("streams", "replay=2", 404),
        ("streams", "replay=4", 404),
        ("streams", "replay=5", 404),
        ("steps", "stream=1&replay=1", 404),
        ("steps", "stream=1&replay=10", 404),
        ("steps", "stream=2&replay=3", 404),
        ("streams", "replay=", 400),
        ("streams", "replay=..", 400),
        ("streams", "replay=3&replay=3", 400),
        ("locate", "stream=1&process_id=1&sequence=1&replay=3", 400),
    ] {
        let error = get(&app, route, query).await.unwrap_err();
        assert_eq!(error.status, status, "{route}?{query}: {}", error.message);
    }
    let nothing = get(&app, "streams", "replay=10").await.unwrap();
    assert_eq!(nothing["recorded"], false);
    assert_eq!(nothing["replay"]["verdict"], "refused");

    // A clear drops the readers of the replays with the replays.
    drop((recorded, replayed));
    app.recordings.clear_derived(session).unwrap();
    assert!(!session.join("recording-replays").exists());
    assert_eq!(
        get(&app, "streams", "replay=3").await.unwrap_err().status,
        404
    );
    let listed = get(&app, "streams", "").await.unwrap();
    assert_eq!(listed["replays"], json!([]));
    app.stop().await;
}

/// What the clock gave the page, as an outside input record.
fn clock(value: u64) -> [u64; 2] {
    [1 << 63 | 0x39 << 56 | 1 << 48 | 1, value]
}

/// The switch that chose six times, with a clock read just before the fourth.
fn switched_around_a_clock_read() -> Vec<u64> {
    let kind = |word: u64| (word >> 62 == 2).then_some(word >> 56 & 0x3f);
    let mut words = switched();
    let choices: Vec<usize> = (0..words.len())
        .filter(|at| kind(words[*at]) == Some(0x12))
        .collect();
    assert_eq!(choices.len(), 6);
    words.splice(choices[3]..choices[3], clock(77));
    // The end of a stream names its own word.
    let end = words.len() - 2;
    assert_eq!(kind(words[end]), Some(0x08));
    words[end + 1] = end as u64;
    words
}

/// A replay that left goes on with steps of its own, and the stream it wrote is
/// as whole as any. Its answers say from which step on that is so, in the steps
/// of the replay: the word its report names is one of the recording.
#[tokio::test]
async fn a_replay_that_left_says_which_of_its_steps_are_the_pages() {
    let disk = Disk::new();
    let mut recorded = light();
    recorded.splice(5..5, [clock(77), clock(78)].concat());
    recorded[10] = 9;
    disk.write(
        &[
            StreamSpec::new(1, recorded, "ended"),
            StreamSpec::new(17, light(), "ended"),
        ],
        true,
    );
    let session = disk.session();
    replay(
        session,
        1,
        Some(run_to("left", 7)),
        Some(switched_around_a_clock_read()),
    );
    replay(
        session,
        2,
        Some(run_to("left", 5)),
        Some(switched_around_a_clock_read()),
    );
    replay(
        session,
        3,
        Some(run_to("matched_incomplete", 9)),
        Some(switched_around_a_clock_read()),
    );
    let mut other = run_to("matched", 5);
    other["stream"] = json!(17);
    replay(session, 4, Some(other), None);
    let app = app_in(session).await;
    for number in 1..=3 {
        let folder = session.join(format!("recording-replays/{number}"));
        let reader = app.recordings.reader(&folder, 1).unwrap();
        reader.build(None).unwrap();
    }

    let listed = get(&app, "streams", "replay=1").await.unwrap();
    validation::schema("RecordingStreams", &listed, 500).unwrap();
    let recording = &listed["recording"];
    assert_eq!(recording["verdict"], "not_complete", "{listed:#}");
    assert_eq!(recording["complete"], false);
    let reasons = recording["reasons"].to_string();
    assert!(
        reasons.contains("replay 1 left the recording at word 7 of stream 1"),
        "{reasons}"
    );
    let proven = listed["replay"]["proven_to_step"].as_u64().unwrap();
    let said = format!("only its steps below {proven} are proven to be what the page did");
    assert!(
        listed["incomplete"].as_str().unwrap().contains(&said),
        "{listed:#}"
    );

    // The calls an answer gives lead back to the same replay.
    let ranked = get(&app, "dispatchers", "stream=1&replay=1").await.unwrap();
    validation::schema("RecordingDispatchers", &ranked, 500).unwrap();
    assert_eq!(ranked["complete"], false, "{ranked:#}");
    assert!(ranked["incomplete"].as_str().unwrap().contains(&said));
    let follow = |call: &str| -> String {
        ranked["dispatchers"][0][call]["arguments"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, value)| format!("{name}={}", value.as_str().unwrap()))
            .collect::<Vec<_>>()
            .join("&")
    };
    let texts = get(&app, "source", &follow("source_call")).await.unwrap();
    assert_eq!(texts["replay"]["number"], 1, "{texts:#}");
    let sequence = get(&app, "dispatchers", &follow("sequence_call"))
        .await
        .unwrap();
    assert_eq!(sequence["replay"]["number"], 1, "{sequence:#}");
    let choices = sequence["sequence"]["choices"].as_array().unwrap();
    let proven_choices = choices
        .iter()
        .filter(|choice| choice["step"].as_u64().unwrap() < proven)
        .count();
    assert_eq!((choices.len(), proven_choices), (6, 3), "{sequence:#}");
    let steps = get(&app, "steps", "stream=1&replay=1").await.unwrap();
    validation::schema("RecordingSteps", &steps, 500).unwrap();
    assert!(steps["incomplete"].as_str().unwrap().contains(&said));

    // Nothing was compared before the first input, so nothing is proven.
    let steps = get(&app, "steps", "stream=1&replay=2").await.unwrap();
    assert_eq!(steps["replay"]["proven_to_step"], 0, "{steps:#}");
    let said = steps["incomplete"].as_str().unwrap();
    assert!(said.contains("none of its steps is proven"), "{said}");

    // All that the recording holds matched, and it does not hold everything.
    let listed = get(&app, "streams", "replay=3").await.unwrap();
    assert_eq!(listed["recording"]["verdict"], "not_complete");
    assert!(listed.get("incomplete").is_none(), "{listed:#}");
    assert!(listed["replay"].get("proven_to_step").is_none());

    // A replay holds the one stream it played.
    let error = get(&app, "steps", "stream=17&replay=1").await.unwrap_err();
    assert_eq!(
        (error.status, error.message.as_str()),
        (
            404,
            "Replay 1 played stream 1 and holds no stream 17: stream 17 is in replay 4 (matched)"
        )
    );
    let error = get(&app, "steps", "stream=5&replay=4").await.unwrap_err();
    assert_eq!(error.status, 404, "{}", error.message);
    app.stop().await;
}

/// What a replay read at a dispatcher comes with the steps of that replay, so a
/// value and the instruction that was about to run are in one answer.
#[tokio::test]
async fn the_values_a_replay_read_come_with_its_steps() {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, light(), "ended")], true);
    let session = disk.session();
    replay(session, 3, Some(run("matched")), Some(switched()));
    replay(session, 4, Some(run("matched")), Some(switched()));
    let app = app_in(session).await;
    let folder = session.join("recording-replays/3");
    let reader = app.recordings.reader(&folder, 1).unwrap();
    reader.build(None).unwrap();
    let ranked = from_replay(&app, "dispatchers", "stream=1", "RecordingDispatchers").await;
    let best = &ranked["dispatchers"][0];
    let place = format!(
        "stream=1&kind=js&id={}&offset={}",
        best["function"]["id"], best["offset"]
    );
    let sequence = from_replay(&app, "dispatchers", &place, "RecordingDispatchSequence").await;
    let choices = sequence["sequence"]["choices"].as_array().unwrap();
    // A choice is told with the step it led to, the one after its dispatcher's.
    let steps: Vec<_> = choices
        .iter()
        .map(|choice| choice["step"].as_u64().unwrap() - 1)
        .collect();

    // The replay paused there each time, and once somewhere it had no step.
    let position = &best["source_position"];
    let script = utf16_sha256(F0);
    let site = |at: u64, offset: &Value, states: u64, names: Value| {
        json!({"site": at, "language": "javascript", "sha256": script, "names": names,
            "follow": false, "found": true, "copies": 1, "asked": offset, "offset": offset,
            "states": states, "left_out": 0, "problem": ""})
    };
    let head = json!({"schema": "reb-replayed-values-v1", "verdict": "matched", "sites": [
        site(0, position, 6, json!(["pc", "key"])), site(1, &json!(3), 1, json!(["x"])),
    ]});
    let mut rows = format!("{head}\n");
    for (state, (word, bits)) in before_each_switch(&switched()).into_iter().enumerate() {
        rows += &format!(
            "{{\"site\": 0, \"step\": {state}, \"word\": {word}, \"bits\": {bits}, \"agreed\": true, \"values\": [{}, \"k\"]}}\n",
            6 - state
        );
    }
    rows += "{\"site\": 1, \"step\": 6, \"word\": 9999, \"bits\": 0, \"agreed\": false, \"values\": [{\"is\": \"number\", \"value\": \"NaN\"}]}\n";
    rows += "{\"cut\": \"it would be larger than 1024 MiB\", \"states\": 7}\n";
    std::fs::write(folder.join("values.jsonl"), &rows).unwrap();

    let whole = from_replay(&app, "values", "stream=1", "RecordingValues").await;
    assert_eq!(whole["total_rows"], 7, "{whole:#}");
    assert_eq!(whole["rows_without_step"], 1, "{whole:#}");
    assert_eq!(whole["next_cursor"], Value::Null);
    assert_eq!(whole["sites"], head["sites"]);
    assert_eq!(whole["cut"], "it would be larger than 1024 MiB");
    let all = whole["rows"].as_array().unwrap();
    let joined: Vec<_> = all[..6]
        .iter()
        .map(|row| row["step"].as_u64().unwrap())
        .collect();
    assert_eq!(joined, steps, "{whole:#}");
    assert_eq!(all[0]["values"], json!([6, "k"]));
    assert_eq!(all[6]["values"], json!([{"is": "number", "value": "NaN"}]));
    assert_eq!(
        (&all[0]["agreed"], &all[6]["agreed"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(all[6]["state"], 6);
    assert_eq!(all[6]["step"], Value::Null);

    // The same rows in pages, of one place, and from a word on.
    let (mut query, mut paged) = ("stream=1&limit=2".to_owned(), Vec::new());
    loop {
        let page = from_replay(&app, "values", &query, "RecordingValues").await;
        paged.extend(page["rows"].as_array().unwrap().clone());
        let Some(next) = page["next_cursor"].as_str() else {
            break;
        };
        query = format!("stream=1&limit=2&cursor={next}");
    }
    assert_eq!(&paged, all);
    let one = from_replay(&app, "values", "stream=1&site=1", "RecordingValues").await;
    assert_eq!(one["rows"], json!([all[6]]));
    let from = format!("stream=1&from_word={}", all[4]["word"]);
    let late = from_replay(&app, "values", &from, "RecordingValues").await;
    assert_eq!(late["rows"].as_array().unwrap().last(), all.last());
    assert!(late["rows"][0]["word"].as_u64() >= all[4]["word"].as_u64());

    for (query, status, why) in [
        ("stream=1", 400, "replay is required"),
        ("stream=1&replay=4", 404, "wrote no values"),
        ("stream=1&replay=9", 404, "9"),
        ("stream=1&replay=3&site=2", 400, "has no site 2"),
        ("stream=1&replay=3&cursor=1", 400, "next_cursor"),
        ("stream=1&replay=3&cursor=0&from_word=1", 400, "not both"),
    ] {
        let error = get(&app, "values", query).await.unwrap_err();
        assert_eq!(error.status, status, "{query}: {}", error.message);
        assert!(error.message.contains(why), "{query}: {}", error.message);
    }

    // What an earlier replay-recording.py wrote is not guessed at.
    let earlier = "{\"word\":3,\"bits\":0,\"site\":0,\"step\":0,\"values\":[undefined]}\n";
    std::fs::write(folder.join("values.jsonl"), earlier).unwrap();
    let error = get(&app, "values", "stream=1&replay=3").await.unwrap_err();
    assert_eq!(error.status, 409, "{}", error.message);
    assert!(
        error.message.contains("play the recording again"),
        "{}",
        error.message
    );
    app.stop().await;
}
