//! A replay beside a light recording: the routes read what it wrote when they
//! are asked to, each answer says where it comes from and fits its schema, and
//! nothing of it shows in the answers about the recording.

use super::{recording_tests::app_in, *};
use crate::recording_stream::tests::{
    dispatch_small::switched,
    files::{Disk, StreamSpec},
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
    json!({
        "schema": "reb-recording-replay-run-v1", "derived": true, "verdict": verdict,
        "stream": 1, "word": 6, "why": "https://owned.example/private", "place": "secretName",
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
