//! Reads of the VM analysis while it runs: none of them holds a reader other
//! reads need, one that waited long enough is told how far the analysis is,
//! and all of them get the one result.

use super::http::handle;
use super::*;
use crate::validation::now_ms;
use axum::{
    body::{Body, to_bytes},
    extract::State,
    http::Request,
};
use clap::Parser;

const ROUTES: [&str; 3] = [
    "/api/analysis/vm",
    "/api/analysis/vm/opcodes",
    "/api/analysis/vm/host-links",
];

/// A backend of an empty session.
async fn backend(root: &tempfile::TempDir) -> Arc<App> {
    let mut options = Options::parse_from(["origin-trace-backend"]);
    options.store = root.path().join("events.jsonl");
    options.trace_store = root.path().join("trace.jsonl");
    options.signal_store = root.path().join("signals.jsonl");
    options.artifacts = root.path().join("artifacts");
    options.api_collection = root.path().join("collection.json");
    options.local_analyst = root.path().join("analyst.json");
    std::fs::create_dir(&options.artifacts).unwrap();
    std::fs::write(options.artifacts.join("manifest.jsonl"), "").unwrap();
    std::fs::write(&options.store, "").unwrap();
    App::new(options, 1).await
}

fn get(app: &Arc<App>, path: &str, tag: Option<&str>) -> tokio::task::JoinHandle<Response> {
    let mut request = Request::builder().uri(path).header("host", "127.0.0.1:1");
    if let Some(tag) = tag {
        request = request.header("if-none-match", tag);
    }
    let request = request.body(Body::empty()).unwrap();
    tokio::spawn(handle(State(app.clone()), request))
}

async fn json_of(response: Response) -> Value {
    serde_json::from_slice(&to_bytes(response.into_body(), 1 << 24).await.unwrap()).unwrap()
}

#[tokio::test]
async fn reads_of_a_running_analysis_leave_every_reader_free() {
    let root = tempfile::tempdir().unwrap();
    let app = backend(&root).await;
    let held = app.vm_analysis.hold();
    // More than the eight waits the event and request reads share.
    let mut reads = ROUTES
        .iter()
        .cycle()
        .take(12)
        .map(|route| get(&app, &format!("{route}?wait_ms=60000"), None))
        .collect::<Vec<_>>();
    tokio::time::sleep(Duration::from_millis(200)).await;
    for read in reads.drain(6..) {
        read.abort();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(app.io.available_permits(), 4);
    assert_eq!(
        app.waiters.available_permits(),
        crate::event_query::MAX_WAITERS
    );
    let events = get(&app, "/api/events?limit=1", None);
    assert_eq!(events.await.unwrap().status(), 200);
    // A caller that cannot wait hears that the analysis runs, even when it
    // names the tag of an earlier answer.
    for route in ROUTES {
        let response = get(&app, &format!("{route}?wait_ms=0"), Some("\"old\""))
            .await
            .unwrap();
        assert_eq!(response.status(), 202);
        assert!(response.headers().get("etag").is_none());
        let document = json_of(response).await;
        assert_eq!(document["status"], "running", "{document}");
        assert!(document["next_step"].is_string(), "{document}");
    }
    drop(held);
    for read in reads {
        let response = read.await.unwrap();
        assert_eq!(response.status(), 200);
        assert!(response.headers().get("etag").is_some());
        let document = json_of(response).await;
        assert!(document.get("store_changed").is_none(), "{document}");
        assert!(document["document_digest"].is_string(), "{document}");
    }
    for route in ROUTES {
        let path = format!("{route}?wait_ms=0");
        let tag = get(&app, &path, None).await.unwrap().headers()["etag"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(get(&app, &path, Some(&tag)).await.unwrap().status(), 304);
        for bad in ["60001", "-1", "soon"] {
            let path = format!("{route}?wait_ms={bad}");
            assert_eq!(
                get(&app, &path, None).await.unwrap().status(),
                400,
                "{path}"
            );
        }
    }
    app.stop().await;
}

/// The word that an analysis is of an earlier state is part of the answer and
/// of its tag, and of nothing the analysis published.
#[tokio::test]
async fn an_answer_of_an_earlier_state_says_so_in_every_form() {
    let root = tempfile::tempdir().unwrap();
    let app = backend(&root).await;
    let forms = [
        "/api/analysis/vm?wait_ms=0",
        "/api/analysis/vm?wait_ms=0&view=findings",
        "/api/analysis/vm?wait_ms=0&limit=5",
        "/api/analysis/vm?wait_ms=0&request_id=1&session_id=1&root_process_id=1&root_sequence_number=1",
        "/api/analysis/vm/opcodes?wait_ms=0",
        "/api/analysis/vm/host-links?wait_ms=0",
    ];
    get(&app, "/api/analysis/vm", None).await.unwrap();
    let started = now_ms();
    let mut current = Vec::new();
    for form in forms {
        let response = get(&app, form, None).await.unwrap();
        let tag = response.headers()["etag"].to_str().unwrap().to_owned();
        current.push((tag, json_of(response).await));
    }
    let changed_at = now_ms();
    std::fs::write(root.path().join("events.jsonl"), "{}\n").unwrap();
    let held = app.vm_analysis.hold();
    for (form, (tag, mut document)) in forms.into_iter().zip(current) {
        let response = get(&app, form, Some(&tag)).await.unwrap();
        assert_eq!(response.status(), 200, "{form}");
        let changed = response.headers()["etag"].to_str().unwrap().to_owned();
        let length = response
            .headers()
            .get("content-length")
            .map(|length| length.to_str().unwrap().parse::<usize>().unwrap());
        let bytes = to_bytes(response.into_body(), 1 << 24).await.unwrap();
        assert!(length.is_none_or(|length| length == bytes.len()), "{form}");
        let marked: Value = serde_json::from_slice(&bytes).unwrap();
        // The last time the stores were seen as this analysis read them.
        let up_to = marked["analyzed_up_to_ms"].as_u64().unwrap();
        assert!((started..=changed_at).contains(&up_to), "{form}: {up_to}");
        document["store_changed"] = json!(true);
        document["analyzed_up_to_ms"] = json!(up_to);
        assert_eq!(marked, document, "{form}");
        assert_eq!(
            get(&app, form, Some(&changed)).await.unwrap().status(),
            304,
            "{form}"
        );
    }
    let error = app
        .experiment_workspace(Duration::ZERO)
        .await
        .err()
        .expect("only an earlier workspace");
    assert_eq!(error.status, 503);
    drop(held);
    app.stop().await;
}

#[tokio::test]
async fn documents_derived_from_an_analysis_come_from_its_run() {
    let root = tempfile::tempdir().unwrap();
    let app = backend(&root).await;
    let analysis = json_of(get(&app, "/api/analysis/vm", None).await.unwrap()).await;
    let digest = analysis["document_digest"].as_str().unwrap().to_owned();
    std::fs::write(root.path().join("events.jsonl"), "{}\n").unwrap();
    // The analysis of what was stored since is held: none of these wait for it.
    let held = app.vm_analysis.hold();
    let named = |route: &str| format!("{route}?wait_ms=0&analysis_digest={digest}");
    let workspace = json_of(get(&app, &named(ROUTES[1]), None).await.unwrap()).await;
    assert_eq!(workspace["analysis_digest"], *digest);
    let links = json_of(get(&app, &named(ROUTES[2]), None).await.unwrap()).await;
    assert_eq!(
        links["workspace_document_digest"],
        workspace["document_digest"]
    );
    drop(held);
    // Once a later analysis is published the earlier one is gone.
    let later = json_of(get(&app, "/api/analysis/vm", None).await.unwrap()).await;
    assert_ne!(later["document_digest"], *digest);
    let workspace = json_of(get(&app, &named(ROUTES[1]), None).await.unwrap()).await;
    assert_eq!(workspace["analysis_digest"], later["document_digest"]);
    for route in &ROUTES[1..] {
        let path = format!("{route}?analysis_digest=none");
        assert_eq!(get(&app, &path, None).await.unwrap().status(), 400);
    }
    app.stop().await;
}

#[tokio::test]
async fn an_experiment_without_its_workspace_says_that_nothing_was_run() {
    let root = tempfile::tempdir().unwrap();
    let app = backend(&root).await;
    let held = app.vm_analysis.hold();
    let error = app
        .experiment_workspace(Duration::from_millis(50))
        .await
        .err()
        .expect("the analysis was held");
    assert_eq!(error.status, 503);
    assert_eq!(error.reason.code as u8, Code::DependencyUnavailable as u8);
    assert!(
        error.message.starts_with("No experiment was run"),
        "{error}"
    );
    drop(held);
    assert!(
        app.experiment_workspace(Duration::from_secs(60))
            .await
            .is_ok()
    );
    app.stop().await;
}

/// `reb-api` and the MCP tools add the declared wait to their own timeout, so
/// a read without `wait_ms` is answered before they give up.
#[test]
fn the_declared_wait_is_the_one_a_read_makes() {
    let contract: Value =
        serde_json::from_str(include_str!("../../../../protocol/openapi.json")).unwrap();
    for route in ROUTES {
        let read = &contract["paths"][route]["get"];
        assert_eq!(read["x-reb-wait-parameter"], "wait_ms", "{route}");
        let wait = read["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == "wait_ms")
            .unwrap();
        assert_eq!(
            wait["schema"]["default"],
            crate::vm::service::DEFAULT_WAIT_MS,
            "{route}"
        );
    }
}
