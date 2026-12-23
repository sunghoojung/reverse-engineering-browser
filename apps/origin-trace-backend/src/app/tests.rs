//! Admission tests: requests wait for reader and cache permits without holding
//! others up, and abandoned requests give them back.

use super::http::handle;
use super::*;
use crate::{evidence_comparison, float32};
use axum::{
    body::{Body, to_bytes},
    extract::State,
    http::Request,
};
use clap::Parser;
use sha2::Digest;

#[tokio::test]
async fn event_cache_waiters_do_not_occupy_shared_reader_permits() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 0).await;
    let held = app.events.lock().await;
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            app.read_event_window(5000, None).await
        }));
    }
    // All polls can wait on the cache while unrelated artifact work retains
    // all four shared blocking-reader slots.
    tokio::task::yield_now().await;
    assert_eq!(app.io.available_permits(), 4);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), app.blocking(|| Ok(7)))
            .await
            .unwrap()
            .unwrap(),
        7
    );
    drop(held);
    for task in tasks {
        assert!(task.await.unwrap().unwrap().events.is_empty());
    }
    app.stop().await;
}

/// A read that only has to ask the request index waits for it without a
/// reader slot, so a slow fold holds up no read of anything else.
#[tokio::test]
async fn request_index_waiters_do_not_occupy_shared_reader_permits() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 0).await;
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (holding, held_now) = tokio::sync::oneshot::channel();
    let holder = {
        let app = app.clone();
        tokio::spawn(async move {
            app.requests
                .run(move |_| {
                    let _ = holding.send(());
                    let _ = held.recv();
                    Ok(())
                })
                .await
        })
    };
    held_now.await.unwrap();
    let mut readers = Vec::new();
    for path in [
        "/api/request-headers?session_id=1&request_id=2",
        "/api/request-cookies?session_id=1&request_id=2",
        "/api/cookie-provenance?session_id=1&name=sid",
        "/api/requests?limit=5",
        "/api/session/summary",
        "/api/requests/har",
    ] {
        let app = app.clone();
        readers.push(tokio::spawn(async move {
            let (path, query) = path.split_once('?').unwrap_or((path, ""));
            app.get(path, query, &HeaderMap::new()).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(readers.iter().all(|reader| !reader.is_finished()));
    assert_eq!(app.io.available_permits(), 4);
    assert_eq!(app.blocking(|| Ok(7)).await.unwrap(), 7);
    // A wait that runs out before its turn says so instead of queueing on.
    assert!(
        app.requests
            .run_by(tokio::time::Instant::now(), |_| Ok(()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(app.requests.now(|_| ()).is_none());
    // One that has to wait takes one of the eight slots all waiting reads
    // share, and is told how many there are when none is free.
    let headers = HeaderMap::new();
    let slots = event_query::MAX_WAITERS as u32;
    let taken = app.waiters.clone().acquire_many_owned(slots).await.unwrap();
    let refused = app.get("/api/requests", "wait_ms=5000", &headers).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.status, 503);
    assert!(refused.message.starts_with("8 reads already wait"));
    drop(taken);
    drop(release);
    holder.await.unwrap().unwrap();
    for reader in readers {
        assert_eq!(reader.await.unwrap().unwrap().status(), 200);
    }
    app.stop().await;
}

/// The sources of a page's initiating scripts can take a second to read. Other
/// reads of the request index go on meanwhile, and the next page waits for that
/// one without a reader slot.
#[tokio::test]
async fn reading_initiating_scripts_holds_up_no_other_read() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let mut stack = vec![0u8; 128];
    (stack[4], stack[64], stack[68]) = (1, 1, 7);
    let records = [
        ("request_initiated", b"GET api.test".to_vec(), "0"),
        ("request_initiator_stack", stack, "1"),
    ];
    let mut lines = String::new();
    for (at, (kind, payload, parent)) in records.into_iter().enumerate() {
        let event = json!({"protocol_version":3,"session_id":"1","sequence_number":(at + 1).to_string(),
            "monotonic_time_ns":(1000 * (at + 1)).to_string(),"navigation_id":"0","frame_id":"9",
            "artifact_id":"0","parent_event_id":parent,"request_id":"2","process_id":41,
            "thread_id":1,"tab_id":0,"category":"network","type":kind,"flags":0,"status_code":0,
            "error_code":0,"encoded_data_length":"0","decoded_body_length":"0","resource_type":0,
            "initiator_process_id":0,"initiator_request_id":0,"payload_encoding":"hex",
            "payload":hex::encode(&payload),"payload_size":payload.len(),"payload_truncated":false});
        lines += &format!("{event}\n");
    }
    std::fs::write(&options.store, lines).unwrap();
    let app = App::new(options, 0).await;
    let read = |path: &'static str, query: &'static str| {
        let app = app.clone();
        tokio::spawn(async move { app.get(path, query, &HeaderMap::new()).await })
    };
    let reading = app.initiator_frames.clone().lock_owned().await;
    let page = read("/api/requests", "limit=5&wait_ms=10000");
    for query in ["session_id=1&request_id=2", "session_id=1&request_id=3"] {
        let headers = read("/api/request-headers", query);
        let answer = tokio::time::timeout(Duration::from_secs(30), headers)
            .await
            .expect("a read of the request index answers");
        assert_eq!(answer.unwrap().unwrap().status(), 200);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!page.is_finished());
    assert_eq!(app.io.available_permits(), READER_SLOTS);
    drop(reading);
    let answer = page.await.unwrap().unwrap();
    let bytes = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
    let page: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        page["requests"][0]["initiator_frame"]["reason"],
        "script_identity_missing"
    );
    app.stop().await;
}

#[tokio::test]
async fn wasm_diff_waits_for_a_reader_without_a_deadline_and_stops_when_abandoned() {
    // A comparison has no deadline: one that waited for a reader still
    // answers in full, and one abandoned while it waits never runs and
    // keeps no reader.
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    std::fs::create_dir_all(artifacts.join("blobs")).unwrap();
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/wasm-module-diff");
    let mut manifest = String::new();
    for (id, name) in [("1", "build-a"), ("2", "build-b")] {
        let bytes = std::fs::read(fixtures.join(format!("{name}.wasm"))).unwrap();
        let hash = hex::encode(sha2::Sha256::digest(&bytes));
        std::fs::write(artifacts.join(format!("blobs/{hash}.bin")), &bytes).unwrap();
        manifest.push_str(&format!(
            "{}\n",
            json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"1",
                "frame_id":"1","parent_artifact_id":"0","creator_event_id":"0","kind":"wasm",
                "url":format!("fixture://{name}.wasm"),"mime_type":"application/wasm",
                "byte_size":bytes.len(),"sha256":hash,"sensitive":false,
                "content_path":format!("blobs/{hash}.bin")})
        ));
    }
    std::fs::write(artifacts.join("manifest.jsonl"), manifest).unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = artifacts;
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    let app = App::new(options, 0).await;
    let permits = app.io.available_permits();
    let held = app
        .io
        .clone()
        .acquire_many_owned(permits as u32)
        .await
        .unwrap();
    let spawn = || {
        let app = app.clone();
        tokio::spawn(async move {
            app.wasm_diff_route("artifact_id=1&compare_artifact_id=2")
                .await
        })
    };
    let abandoned = spawn();
    let request = spawn();
    tokio::time::sleep(Duration::from_millis(300)).await;
    abandoned.abort();
    assert!(abandoned.await.unwrap_err().is_cancelled());
    drop(held);
    let response = request.await.unwrap().unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["status"], "complete", "{}", body["omissions"]);
    assert!(body["limits"].get("deadline_ms").is_none());
    assert_eq!(app.io.available_permits(), permits);
    app.stop().await;
}

#[tokio::test]
async fn artifact_cache_waiters_and_cancellation_preserve_reader_admission() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 0).await;
    let held = app.artifact_lookup.lock().await;
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let app = app.clone();
        tasks.push(tokio::spawn(async move { app.find_artifact("1").await }));
    }
    tokio::task::yield_now().await;
    assert_eq!(app.io.available_permits(), 4);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), app.blocking(|| Ok(7)))
            .await
            .unwrap()
            .unwrap(),
        7
    );
    for task in tasks.drain(..4) {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
    drop(held);
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap_err().status, 404);
    }
    assert_eq!(app.io.available_permits(), 4);
    assert_eq!(app.find_artifact("1").await.unwrap_err().status, 404);
    app.stop().await;
}

#[tokio::test]
async fn package_admission_reasons_preserve_limits_and_release_waiting_permits() {
    for (package_pool, closed) in [(true, true), (false, true), (true, false), (false, false)] {
        let root = tempfile::tempdir().unwrap();
        let mut options = Options::parse_from(["origin-trace-backend"]);
        options.store = root.path().join("events.jsonl");
        options.trace_store = root.path().join("trace.jsonl");
        options.signal_store = root.path().join("signals.jsonl");
        options.artifacts = root.path().join("artifacts");
        options.api_collection = root.path().join("collection.json");
        options.local_analyst = root.path().join("analyst.json");
        // Avoid even the analyst's startup availability subprocess. No
        // analysis is requested, so this executable is never launched.
        options.analyst_runner = Some(std::env::current_exe().unwrap());
        let app = App::new(options, 0).await;
        let pool = if package_pool {
            &app.package_io
        } else {
            &app.io
        };
        let held = if closed {
            pool.close();
            None
        } else {
            Some(
                pool.clone()
                    .acquire_many_owned(pool.available_permits() as u32)
                    .await
                    .unwrap(),
            )
        };
        let waiting = app.package_operation(b"{}".to_vec(), PackageOperation::Validate, None);
        if closed {
            let error = waiting.await.unwrap_err();
            assert_eq!(error.status, 503);
            assert_eq!(
                serde_json::to_value(&error).unwrap(),
                json!({"error": "Package operations are unavailable",
                    "code": "dependency_unavailable", "details": {}})
            );
        } else {
            // No admission deadline: the operation waits for its permits,
            // and one whose request goes away gives up its place.
            assert!(
                tokio::time::timeout(Duration::from_millis(200), waiting)
                    .await
                    .is_err()
            );
        }
        drop(held);
        if !closed {
            let bytes = app
                .package_operation(
                    include_bytes!("../../assets/evidence-packages/golden-v1.json").to_vec(),
                    PackageOperation::Validate,
                    None,
                )
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["status"], "valid");
            assert_eq!(app.package_io.available_permits(), 2);
            assert_eq!(app.io.available_permits(), 4);
        } else if !package_pool {
            assert_eq!(app.package_io.available_permits(), 2);
        }
        app.stop().await;
    }
}
#[tokio::test]
async fn float32_waits_for_a_reader_and_gives_it_back() {
    let request = || {
        float32::parse_reader(
            br#"{"protocol_version":1,"input":{"representation":"float32-le","channels":1,"frames":1,"source":{"kind":"bits","words":["3f800000"]}},"reference":null,"tolerances":{"absolute":0,"relative":0,"ulps":0},"detail":{"start":0,"limit":1}}"#
                .as_slice(),
        )
        .unwrap()
    };
    for closed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let mut options = Options::parse_from(["origin-trace-backend"]);
        options.artifacts = root.path().join("absent");
        options.analyst_runner = Some(std::env::current_exe().unwrap());
        let app = App::new(options, 0).await;
        let permit = app.io.clone().acquire_many_owned(4).await.unwrap();
        if closed {
            app.io.close();
            let error = app.float32_operation(request()).await.unwrap_err();
            assert_eq!(error.status, 503);
            assert_eq!(
                serde_json::to_value(&error).unwrap()["code"],
                "dependency_unavailable"
            );
        } else {
            // Past the second a busy reader pool once allowed, the
            // comparison is still waiting, and runs once a reader frees.
            let waiting = tokio::spawn({
                let app = app.clone();
                async move { app.float32_operation(request()).await }
            });
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert!(!waiting.is_finished());
            drop(permit);
            let bytes = waiting.await.unwrap().unwrap();
            let result: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(result["detail"]["rows"][0]["input"]["bits"], "3f800000");
            assert_eq!(app.io.available_permits(), 4);
            // A request that goes away leaves the queue with no permit held.
            let held = app.io.clone().acquire_many_owned(4).await.unwrap();
            let abandoned = tokio::spawn({
                let app = app.clone();
                async move { app.float32_operation(request()).await }
            });
            tokio::time::sleep(Duration::from_millis(50)).await;
            abandoned.abort();
            assert!(abandoned.await.unwrap_err().is_cancelled());
            drop(held);
            assert_eq!(app.io.available_permits(), 4);
        }
        app.stop().await;
    }
}
#[tokio::test]
async fn comparison_prebody_admission_waits_for_a_permit_and_releases_cancelled_bodies() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = App::new(options, address.port()).await;
    let router = app.router();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let wait_permits = |expected| {
        let app = app.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(2), async move {
                while app.package_io.available_permits() != expected {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        }
    };
    // A declared 8 MiB keeps the body deadline at its five-second floor.
    let declared = 8 << 20;
    let header = format!(
        "POST /api/evidence/packages/compare HTTP/1.1\r\nHost: {address}\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n{{"
    );
    let mut first = tokio::net::TcpStream::connect(address).await.unwrap();
    first.write_all(header.as_bytes()).await.unwrap();
    wait_permits(1).await;
    let mut second = tokio::net::TcpStream::connect(address).await.unwrap();
    second.write_all(header.as_bytes()).await.unwrap();
    wait_permits(0).await;
    // The asserted permits are an admission barrier, not a timing sleep.
    // These stalled requests have supplied one byte, not two large bodies.
    // A third comparison waits for a permit, with no admission deadline,
    // instead of the 503 that saturation once returned.
    let p: Value = serde_json::from_slice(include_bytes!(
        "../../assets/evidence-packages/golden-v1.json"
    ))
    .unwrap();
    let body=serde_json::to_vec(&json!({"left":p,"right":p,"normalization_profile":evidence_comparison::PROFILE,"facets":["events"]})).unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/api/evidence/packages/compare")
        .header("host", address.to_string())
        .header("content-length", body.len())
        .body(Body::from(body))
        .unwrap();
    let waiting = tokio::spawn(handle(State(app.clone()), request));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!waiting.is_finished());
    assert_eq!(app.package_io.available_permits(), 0);
    // Cancellation releases a pre-body lease, and the waiting comparison runs.
    first.shutdown().await.unwrap();
    drop(first);
    assert_eq!(waiting.await.unwrap().status(), 200);
    assert_eq!(app.package_io.available_permits(), 1);
    // The second stalled body reaches its real body deadline and releases
    // the lease, without blocking or launching any comparison worker.
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(7), second.read_to_end(&mut raw))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8(raw).unwrap().starts_with("HTTP/1.1 408 "));
    wait_permits(2).await;
    app.package_io.close();
    let request = Request::builder()
        .method("POST")
        .uri("/api/evidence/packages/compare")
        .header("host", address.to_string())
        .header("content-length", 100)
        .body(Body::empty())
        .unwrap();
    let rejected = handle(State(app.clone()), request).await;
    assert_eq!(rejected.status(), 503);
    let value: Value =
        serde_json::from_slice(&to_bytes(rejected.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(value["code"], "dependency_unavailable");
    app.stop().await;
    server.abort();
    let _ = server.await;
}

/// A carry compares two modules, so it waits for a reader like the module diff.
/// A plain annotation write does not, and a read never waits behind one.
#[tokio::test]
async fn an_annotation_carry_waits_for_a_reader_and_a_write_does_not() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 0).await;
    let permits = app.io.available_permits();
    let held = app
        .io
        .clone()
        .acquire_many_owned(permits as u32)
        .await
        .unwrap();
    let path = "/api/wasm/annotations/actions";
    let write = json!({"action": "set_wasm_annotations", "sha256": "a".repeat(64),
        "entries": [{"function": 1, "name": "one"}]});
    assert_eq!(app.post(path, &write).await.unwrap()["saved"], 1);
    let carry = json!({"action": "carry_wasm_annotations", "artifact_id": "1",
        "compare_artifact_id": "2"});
    let mut waiting = std::pin::pin!(app.post(path, &carry));
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut waiting)
            .await
            .is_err()
    );
    drop(held);
    assert_eq!(waiting.await.unwrap_err().status, 404);
    assert_eq!(app.io.available_permits(), permits);
    app.stop().await;
}

/// Health has to answer when nothing else does, and name what is waiting: here
/// every reader slot and the request index are held.
#[tokio::test]
async fn health_names_the_oldest_unanswered_call_while_every_slot_is_held() {
    async fn get(app: &Arc<App>, target: &str) -> Response {
        let request = Request::builder()
            .uri(target)
            .header("host", "127.0.0.1")
            .body(Body::empty())
            .unwrap();
        handle(State(app.clone()), request).await
    }
    async fn calls(app: &Arc<App>) -> Value {
        let response = tokio::time::timeout(Duration::from_secs(30), get(app, "/api/health"))
            .await
            .expect("health answers while every other call waits");
        assert_eq!(response.status(), 200);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()["api_calls"].clone()
    }
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 80).await;
    assert_eq!(
        calls(&app).await,
        json!({"reader_slots":4,"free_reader_slots":4,"answered":0,"unanswered":0,
            "oldest_unanswered":null,"export_places":2,"free_export_places":2,
            "streaming":0,"oldest_streaming":null})
    );
    assert_eq!(get(&app, "/api/no-such-read").await.status(), 404);
    let slots = app.io.clone().acquire_many_owned(4).await.unwrap();
    let mut waiting = Vec::new();
    for target in [
        // Waits on purpose for a minute, so it is not late.
        "/api/requests?wait_ms=60000",
        "/api/request-headers?session_id=1&request_id=2",
        "/api/request-cookies?session_id=1&request_id=2",
    ] {
        let app = app.clone();
        waiting.push(tokio::spawn(async move { get(&app, target).await }));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let first = calls(&app).await;
    assert_eq!(first["free_reader_slots"], 0);
    assert_eq!(first["answered"], 1);
    assert_eq!(first["unanswered"], 3);
    let oldest = &first["oldest_unanswered"];
    assert_eq!(oldest["method"], "GET");
    assert_eq!(oldest["path"], "/api/request-headers");
    tokio::time::sleep(Duration::from_millis(20)).await;
    let later = calls(&app).await;
    assert!(
        later["oldest_unanswered"]["waiting_ms"].as_u64() > oldest["waiting_ms"].as_u64(),
        "{first} {later}"
    );
    // A client that goes away is no longer waiting, and got no answer.
    waiting.pop().unwrap().abort();
    drop(slots);
    for read in waiting {
        read.await.unwrap();
    }
    assert_eq!(
        calls(&app).await,
        json!({"reader_slots":4,"free_reader_slots":4,"answered":3,"unanswered":0,
            "oldest_unanswered":null,"export_places":2,"free_export_places":2,
            "streaming":0,"oldest_streaming":null})
    );
}

/// Neither the VM analysis nor a call that waits for it takes a reader slot:
/// more of them than there are slots are all answered while every slot is held.
#[tokio::test]
async fn waiting_for_the_vm_analysis_takes_no_reader_slot() {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    let app = App::new(options, 80).await;
    let slots = app.io.clone().acquire_many_owned(4).await.unwrap();
    let ask = |_| {
        let request = Request::builder()
            .uri("/api/analysis/vm/opcodes?wait_ms=60000")
            .header("host", "127.0.0.1")
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        tokio::spawn(async move { handle(State(app), request).await.status() })
    };
    for call in (0..8).map(ask).collect::<Vec<_>>() {
        let status = tokio::time::timeout(Duration::from_secs(30), call).await;
        assert_eq!(status.expect("it needs no slot").unwrap(), 200);
    }
    drop(slots);
    assert_eq!(app.io.available_permits(), 4);
    app.stop().await;
}

/// An app over a store of requests to one host, whose capture is over, and the
/// folder that holds it.
async fn app_with_requests(requests: u64) -> (tempfile::TempDir, Arc<App>) {
    let root = tempfile::tempdir().unwrap();
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    options.analyst_runner = Some(std::env::current_exe().unwrap());
    options.socket = Some(root.path().join("absent.sock"));
    options.broker_pid = Some(i32::MAX);
    for store in ["events", "trace", "signals"] {
        use std::os::unix::fs::OpenOptionsExt;
        let guard = root.path().join(format!("{store}.jsonl.reb-lock-v1"));
        let mut private = std::fs::OpenOptions::new();
        let mut file = private
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(guard)
            .unwrap();
        std::io::Write::write_all(&mut file, b"REB_EVIDENCE_GUARD_V1\n").unwrap();
    }
    let mut lines = String::new();
    for at in 1..=requests {
        let payload = b"GET api.test";
        let event = json!({"protocol_version":3,"session_id":"1","sequence_number":at.to_string(),
            "monotonic_time_ns":(1000 * at).to_string(),"navigation_id":"0","frame_id":"9",
            "artifact_id":"0","parent_event_id":"0","request_id":at.to_string(),"process_id":41,
            "thread_id":1,"tab_id":0,"category":"network","type":"request_started","flags":0,
            "status_code":0,"error_code":0,"encoded_data_length":"0","decoded_body_length":"0",
            "resource_type":0,"initiator_process_id":0,"initiator_request_id":0,
            "payload_encoding":"hex","payload":hex::encode(payload),"payload_size":payload.len(),
            "payload_truncated":false});
        lines += &format!("{event}\n");
    }
    std::fs::write(&options.store, lines).unwrap();
    let app = App::new(options, 0).await;
    (root, app)
}

/// Two exports or maps run at once. What ends soon waits for its turn; a whole
/// archive runs for as long as its client reads, so another one is refused.
#[tokio::test]
async fn pages_and_bounded_maps_wait_for_an_export_place_and_archives_do_not() {
    let (_root, app) = app_with_requests(3).await;
    let read = |path: &'static str, query: &'static str| {
        let app = app.clone();
        tokio::spawn(async move { app.get(path, query, &HeaderMap::new()).await })
    };
    let answer = async |reading: tokio::task::JoinHandle<Result<Response>>| {
        let answer = reading.await.unwrap().unwrap();
        assert_eq!(answer.status(), 200);
        let bytes = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    let places = app.exports.clone();
    let mut taken = places.acquire_many_owned(EXPORT_PLACES as u32).await;
    // A map waits as long as it was asked to, and one without a bound not at all.
    for (path, query) in [
        ("/api/requests/har", ""),
        ("/api/backend-map", ""),
        ("/api/backend-map", "wait_ms=0"),
        ("/api/backend-map", "wait_ms=50"),
    ] {
        let refused = read(path, query).await.unwrap().unwrap_err();
        assert_eq!(refused.status, 429, "{path}?{query}");
        assert_eq!(refused.reason.code, Code::ResourceLimit, "{path}?{query}");
    }
    let pages = ["offset=0&limit=1", "offset=1&limit=1", "offset=2&limit=1"]
        .map(|page| read("/api/requests/har", page));
    let left = read("/api/requests/har", "limit=1");
    let maps = [(); 3].map(|()| read("/api/backend-map", "wait_ms=60000"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(pages.iter().chain(&maps).all(|read| !read.is_finished()));
    // A caller that leaves gives up its turn.
    left.abort();
    assert!(left.await.unwrap_err().is_cancelled());
    // One place is enough for all of them: they take it one after another, and
    // the maps of one selection are one map.
    drop(taken.as_mut().unwrap().split(1));
    for page in pages {
        assert_eq!(
            answer(page).await["log"]["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    for map in maps {
        assert_eq!(answer(map).await["coverage"]["rows"], 3);
    }
    drop(taken);
    let free = async || {
        while app.exports.available_permits() < EXPORT_PLACES {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), free())
        .await
        .unwrap();
    app.stop().await;
}

/// Nothing a map said of cleared evidence stays in memory.
#[tokio::test]
async fn a_clear_forgets_the_maps_that_were_kept() {
    let (_root, app) = app_with_requests(3).await;
    let headers = HeaderMap::new();
    for query in ["", "wait_ms=60000"] {
        app.get("/api/backend-map", query, &headers).await.unwrap();
    }
    assert!(!app.backend_maps().is_empty());
    let clear = json!({"action":"clear","confirm":true});
    app.capture_action(&clear).await.unwrap();
    assert!(app.backend_maps().is_empty());
    app.stop().await;
}
