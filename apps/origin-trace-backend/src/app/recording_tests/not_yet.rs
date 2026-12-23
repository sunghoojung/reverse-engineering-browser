//! What a read says of a function or an event the stream does not hold yet: a
//! recording that is still written or indexed can get it, so that is no wrong
//! question.
use super::{super::recording::note_partial, *};
use crate::recording_stream::{query::NOT_RUN, tests::reader::open, walk::FuncKey};

/// A finished stream, a function it runs and the offset of a branch there.
fn finished() -> (Vec<u64>, FuncKey, u32) {
    let (words, _) = looped(3, 2);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
    let reader = open(&disk, 1);
    reader.build(None).unwrap();
    let (function, _, _) = reader
        .functions(Some(true), None, None, 1)
        .unwrap()
        .remove(0);
    let key = FuncKey {
        wasm: true,
        id: function.id,
        func: 1,
    };
    let summary = reader.function_summary(key, 1).unwrap().unwrap();
    (words, key, summary.branches[0].offset)
}

/// Every read that names one function or event, about ones only the finished
/// stream holds, with what its answer has in place of a result.
fn reads(key: FuncKey, offset: u32) -> Vec<(&'static str, String, &'static str, Value)> {
    let function = format!("stream=1&kind=wasm&id={}&function=1", key.id);
    vec![
        ("functions", function.clone(), "/summary/entered", json!(0)),
        (
            "site",
            format!("{function}&offset={offset}"),
            "/site/hits",
            json!([]),
        ),
        (
            "dispatchers",
            format!("{function}&offset={offset}"),
            "/sequence/form",
            Value::Null,
        ),
        (
            "dispatchers",
            format!("{function}&offset={offset}&format=compact"),
            "/sequence/form",
            Value::Null,
        ),
        (
            "source",
            "stream=1&kind=js&id=900".into(),
            "/functions",
            json!([]),
        ),
        (
            "locate",
            "stream=1&process_id=501&sequence=101".into(),
            "/located",
            Value::Null,
        ),
    ]
}

#[tokio::test]
async fn a_recording_still_written_says_not_yet_and_then_answers() {
    let (words, key, offset) = finished();
    let write = |disk: &Disk, count: usize, ended: bool| {
        let state = if ended { "ended" } else { "writing" };
        let mut spec = StreamSpec::new(1, words[..count].to_vec(), state);
        spec.open_chunk = !ended;
        disk.write(&[spec], ended);
    };
    let disk = Disk::new();
    write(&disk, 0, false);
    let app = app_in(disk.session()).await;
    for (route, query, place, nothing) in reads(key, offset) {
        let answer = ask(&app, route, &format!("{query}&wait_ms=20000"))
            .await
            .unwrap_or_else(|error| panic!("{route}?{query}: {error:?}"));
        assert_eq!(answer.pointer(place), Some(&nothing), "{answer:#}");
        let said = answer["incomplete"].as_str().unwrap();
        assert!(
            said.contains("is not in the stream yet, and the recording is still being written"),
            "{route}: {said}"
        );
        assert!(answer.get("more").is_none(), "{answer:#}");
        assert_eq!(answer["index"]["wait"]["timed_out"], false, "{answer:#}");
    }
    let empty = ask(&app, "site", &reads(key, offset)[1].1).await.unwrap();
    assert_eq!(empty["site"]["exhausted"], false);
    assert_eq!(empty["site"]["next_after_step"], Value::Null);

    // The same questions, once the recorder has ended the stream.
    write(&disk, words.len(), true);
    for (route, query, place, nothing) in reads(key, offset) {
        let answer = app_route(&app, route, &format!("{query}&wait_ms=20000")).await;
        match route {
            // Neither is in this recording at all.
            "source" => assert_eq!(status(answer), 404),
            "dispatchers" => assert_eq!(status(answer), 404),
            _ => {
                let answer = answer.unwrap();
                assert_ne!(answer.pointer(place), Some(&nothing), "{answer:#}");
                assert!(answer.get("incomplete").is_none(), "{answer:#}");
            }
        }
    }
    app.stop().await;
}

#[test]
fn a_stream_that_is_not_indexed_yet_is_no_place_where_nothing_ran() {
    let (words, key, offset) = finished();
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    let page = reader.site(key, offset, None, 10, LONG).unwrap();
    assert!(page.not_yet && !page.exhausted && !page.index_complete);
    let mut answer = json!({});
    note_partial(&mut answer, &page.progress, Some("function"));
    assert_eq!(
        answer["incomplete"],
        "That function is not in the 0% of the stream that is indexed so far. Ask again with wait_ms."
    );
    reader.build(None).unwrap();
    let page = reader.site(key, offset, None, 10, LONG);
    assert!(!page.unwrap().not_yet);
    let nobody = FuncKey { func: 99, ..key };
    let refused = reader.site(nobody, 0, None, 10, LONG).unwrap_err();
    assert_eq!(refused.message, NOT_RUN);
}
