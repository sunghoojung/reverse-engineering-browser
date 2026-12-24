//! An answer the browser holds back, as while a page has a dialog open: the
//! connection waits for it and goes on, and nothing is sent twice.
use super::*;
use crate::{
    error::Code,
    native_console::wire::{LATE_LIMIT, answer_deadline},
};

fn hold(directory: &TempDir) {
    std::fs::write(directory.path().join("held"), "").unwrap();
}
fn release(directory: &TempDir) {
    std::fs::remove_file(directory.path().join("held")).unwrap();
}
fn evaluate(identity: &str) -> Value {
    json!({"action":"runtime","session_id":identity,"target_id":"22",
        "command":{"operation":"evaluate","source":"1"}})
}
/// How many requests of one kind the browser was sent.
fn sent(directory: &TempDir, operation: u64) -> usize {
    requests(directory)
        .iter()
        .filter(|request| request["operation"] == operation)
        .count()
}

#[tokio::test]
async fn reading_the_console_under_a_dialog_says_busy_and_ends_nothing() {
    let (console, directory) = live_fixture().await;
    hold(&directory);
    let listed = sent(&directory, 1);
    for _ in 0..2 {
        let state = console.state().await;
        assert_eq!(state["binding_state"], "ready", "{state}");
        assert_eq!(state["busy"], true);
        assert_eq!(state["live_available"], true);
        assert_eq!(state["binding_id"], "42");
        assert_eq!(
            state["targets"].as_array().unwrap().len(),
            2,
            "the last list is kept"
        );
        let message = state["message"].as_str().unwrap();
        assert!(message.contains("a dialog is open"), "{message}");
        assert!(message.contains("connection is kept"), "{message}");
        crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    }
    assert_eq!(sent(&directory, 1), listed + 1, "one request is in flight");
    let error = console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":"22","confirm_live":true}))
        .await
        .unwrap_err();
    assert_eq!((error.status, error.reason.code), (408, Code::Timeout));
    release(&directory);
    let state = console.state().await;
    assert_eq!(state["binding_state"], "ready");
    assert!(state.get("busy").is_none(), "{state}");
    // The late answer was dropped, so each later one belongs to its request.
    let identity = connect_fixture(&console, "22").await;
    let result = console.action(&evaluate(&identity)).await.unwrap();
    assert_eq!(result["runtime"]["value"]["text"], "22", "{result}");
    console.stop().await;
}

#[tokio::test]
async fn a_connected_console_and_its_stop_wait_out_a_dialog() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let evaluate = evaluate(&identity);
    console.action(&evaluate).await.unwrap();
    let evaluated = sent(&directory, 3);
    hold(&directory);
    let error = console.action(&evaluate).await.unwrap_err();
    assert_eq!((error.status, error.reason.code), (408, Code::Timeout));
    assert!(
        error.message.contains("nothing was sent"),
        "{}",
        error.message
    );
    assert_eq!(sent(&directory, 3), evaluated, "the page was sent nothing");
    let state = console.state().await;
    assert_eq!(state["binding_state"], "connected");
    assert_eq!(state["busy"], true);
    assert_eq!(state["session_id"], identity.as_str());
    assert_eq!(state["selected_target_id"], "22");
    let stop = json!({"action":"stop","session_id":identity});
    let error = console.action(&stop).await.unwrap_err();
    assert_eq!(error.status, 408);
    assert!(
        error.message.contains("send stop again"),
        "{}",
        error.message
    );
    release(&directory);
    let state = console.state().await;
    assert_eq!(state["binding_state"], "connected");
    assert_eq!(state["session_id"], identity.as_str());
    // The values are still to be cleared, and are.
    console.action(&stop).await.unwrap();
    assert_eq!(
        requests(&directory).last().unwrap()["source"],
        r#"{"operation":"clear"}"#
    );
    assert_eq!(console.state().await["binding_state"], "ready");
    console.stop().await;
}

/// A page that never answers cannot hold the Console: a command that nobody
/// waits for any more is stopped once, which the browser answers for it.
#[tokio::test]
async fn a_command_a_page_does_not_answer_is_stopped_once() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    console.action(&evaluate(&identity)).await.unwrap();
    std::fs::write(directory.path().join("silent-page"), "").unwrap();
    let stop = json!({"action":"stop","session_id":identity});
    let started = std::time::Instant::now();
    let error = console.action(&stop).await.unwrap_err();
    assert_eq!(
        (error.status, error.reason.code),
        (408, Code::CommandOutcomeUnknown),
        "the page had begun with it"
    );
    assert!(
        started.elapsed() >= answer_deadline(false, 0),
        "it has its whole deadline first"
    );
    assert_eq!(sent(&directory, 5), 1, "one Stop, for one command");
    // The browser answered, so nothing is owed and the Console goes on.
    let state = console.state().await;
    assert_eq!(state["binding_state"], "connected", "{state}");
    assert!(state.get("busy").is_none(), "{state}");
    // Nothing was confirmed, so nothing is forgotten: the next Stop clears.
    std::fs::remove_file(directory.path().join("silent-page")).unwrap();
    console.action(&stop).await.unwrap();
    assert_eq!(console.state().await["binding_state"], "ready");
    console.stop().await;
}

/// A browser from before 2026-12-23 ends its Console connection, which it makes
/// once, over a Stop that the page does not answer. So it gets none, and its
/// answer is waited for.
#[tokio::test]
async fn an_older_browser_is_waited_for_and_sent_no_stop() {
    let (console, directory) = live_fixture().await;
    std::fs::write(directory.path().join("older-browser"), "").unwrap();
    console.state().await;
    let identity = connect_fixture(&console, "22").await;
    console.action(&evaluate(&identity)).await.unwrap();
    std::fs::write(directory.path().join("silent-page"), "").unwrap();
    let stop = json!({"action":"stop","session_id":identity});
    assert_eq!(console.action(&stop).await.unwrap_err().status, 408);
    for _ in 0..2 {
        let state = console.state().await;
        assert_eq!(state["binding_state"], "connected", "{state}");
        assert_eq!(state["busy"], true, "{state}");
    }
    assert_eq!(sent(&directory, 5), 0, "it would end the connection");
    std::fs::remove_file(directory.path().join("silent-page")).unwrap();
    console.action(&stop).await.unwrap();
    assert_eq!(console.state().await["binding_state"], "ready");
    console.stop().await;
}

/// An answer that never comes ends the binding with a reason, not another wait.
#[tokio::test]
async fn an_answer_owed_past_the_limit_ends_the_binding() {
    let (console, directory) = live_fixture().await;
    hold(&directory);
    assert_eq!(console.state().await["busy"], true);
    if let LiveBridge::Ready(session) = &mut *console.inner.live.lock().await {
        let late = session.late.as_mut().unwrap();
        late.since = late.since.checked_sub(LATE_LIMIT).unwrap();
    }
    let state = console.state().await;
    assert_eq!(state["binding_state"], "lost", "{state}");
    assert!(state.get("busy").is_none());
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
}

#[tokio::test]
async fn a_dialog_at_the_start_delays_the_handshake_and_does_not_fail_it() {
    let (mut session, directory) = live_peer();
    // Past the longer deadline that only the first request has.
    session.next_request = 2;
    hold(&directory);
    let mut options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    options.native_console_live_directory = Some(directory.path().into());
    let console = NativeConsole::new(&options);
    console.inner.handshake(session).await;
    tokio::time::sleep(answer_deadline(false, 0) + Duration::from_millis(1500)).await;
    assert_eq!(binding(&console), "connecting");
    release(&directory);
    settle(&console).await;
    assert_eq!(console.state().await["binding_state"], "ready");
    console.stop().await;
}

#[tokio::test]
async fn a_browser_gone_while_it_owed_an_answer_is_lost_and_not_busy() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    hold(&directory);
    assert_eq!(console.state().await["busy"], true);
    if let Some(session) = console.inner.session.lock().await.as_mut() {
        session.bridge.stop().await;
    }
    let state = console.state().await;
    assert_eq!(state["binding_state"], "lost", "{state}");
    assert!(state.get("busy").is_none());
    assert_ne!(state["session_id"], identity.as_str());
}

/// The debugger's state asks for the documents in passing: a Console that is
/// held up costs it its own limit, not the listing's.
#[tokio::test]
async fn a_reader_with_a_limit_gets_the_last_list_and_leaves_one_read_going() {
    let (console, directory) = live_fixture().await;
    let limit = Duration::from_millis(300);
    assert!(console.state_within(limit).await.get("busy").is_none());
    let listed = sent(&directory, 1);
    hold(&directory);
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let state = console.state_within(limit).await;
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(state["busy"], true, "{state}");
        assert_eq!(state["targets"].as_array().unwrap().len(), 2);
    }
    assert_eq!(sent(&directory, 1), listed + 1, "one request is in flight");
    release(&directory);
    settle(&console).await;
    assert!(console.state().await.get("busy").is_none());
    console.stop().await;
}

/// Has the browser refuse to begin with the next `times` requests.
fn too_busy(directory: &TempDir, times: usize) {
    std::fs::write(directory.path().join("busy"), times.to_string()).unwrap();
}

#[tokio::test]
async fn a_browser_too_busy_to_begin_is_asked_again() {
    let (console, directory) = live_fixture().await;
    std::fs::write(directory.path().join("document-start"), "").unwrap();
    too_busy(&directory, 1);
    let state = console.state().await;
    assert_eq!(state["binding_state"], "ready", "{state}");
    assert_eq!(state["targets"].as_array().unwrap().len(), 2);
    too_busy(&directory, 2);
    let identity = connect_fixture(&console, "22").await;
    too_busy(&directory, 1);
    let armed = console
        .action(&json!({"action":"arm_document_start","session_id":identity,"confirm_document_start":true,
            "scripts":[{"origin":"https://same.test","frame":"top","source":"report(1);"}]}))
        .await
        .unwrap();
    assert_eq!(armed["document_start"]["scripts"][0]["script_id"], "1");
    too_busy(&directory, 1);
    let read = console.document_start(0).await.unwrap();
    crate::validation::schema("NativeConsoleDocumentStart", &read, 500).unwrap();
    assert_eq!(read["document_start"]["status"], "ok", "{read}");
    too_busy(&directory, 2);
    console.stop().await;
}

#[tokio::test]
async fn a_browser_that_stays_too_busy_says_so_and_keeps_the_console() {
    let (console, directory) = live_fixture().await;
    std::fs::write(directory.path().join("document-start"), "").unwrap();
    let identity = connect_fixture(&console, "22").await;
    too_busy(&directory, 1_000);
    let (read, state) = tokio::join!(console.document_start(0), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        console.state().await
    });
    let error = read.unwrap_err();
    assert_eq!((error.status, error.reason.code), (408, Code::Timeout));
    assert!(error.message.contains("too busy"), "{}", error.message);
    assert_eq!(state["binding_state"], "connected", "{state}");
    assert_eq!(state["busy"], true);
    assert_eq!(state["targets"].as_array().unwrap().len(), 2);
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    too_busy(&directory, 0);
    let result = console.action(&evaluate(&identity)).await.unwrap();
    assert_eq!(result["runtime"]["value"]["text"], "22", "{result}");
    console.stop().await;
}
