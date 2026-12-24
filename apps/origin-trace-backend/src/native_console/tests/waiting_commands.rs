//! Commands for a page that is busy: each waits for as long as its page is, runs
//! once, and until it began a Stop takes it back, so that nothing of it runs.
use super::*;
use crate::native_console::wire::{BUSY_LIMIT, NEVER_BEGAN, answer_deadline};
use std::time::Instant;

fn occupy(directory: &TempDir) {
    std::fs::write(directory.path().join("busy-page"), "").unwrap();
}
fn free(directory: &TempDir) {
    std::fs::remove_file(directory.path().join("busy-page")).unwrap();
}
fn runtime(identity: &str, command: Value) -> Value {
    json!({"action":"runtime","session_id":identity,"target_id":"22","command":command})
}
fn evaluate(identity: &str) -> Value {
    runtime(identity, json!({"operation":"evaluate","source":"1"}))
}
fn interrupt(identity: &str) -> Value {
    json!({"action":"interrupt","session_id":identity})
}
fn start(
    console: &Arc<NativeConsole>,
    request: Value,
) -> tokio::task::JoinHandle<crate::error::Result<Value>> {
    let console = console.clone();
    tokio::spawn(async move { console.action(&request).await })
}
/// Until the browser holds the command, which a state read says.
async fn waiting(console: &NativeConsole) -> Value {
    loop {
        let state = console.state().await;
        if state.get("command").is_some() {
            return state;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_command_waits_for_a_page_that_is_busy_past_every_limit_and_runs_once() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    let identity = connect_fixture(&console, "22").await;
    occupy(&directory);
    let command = start(&console, evaluate(&identity));
    waiting(&console).await;
    let begun = Instant::now();
    let limit = answer_deadline(false, 0).max(BUSY_LIMIT) + Duration::from_secs(1);
    while begun.elapsed() < limit {
        // A state read waits for nothing meanwhile, and says what goes on.
        let read = Instant::now();
        let state = console.state().await;
        assert!(read.elapsed() < Duration::from_secs(1));
        assert_eq!(state["command"]["status"], "running", "{state}");
        assert_eq!(state["binding_state"], "connected");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(!command.is_finished(), "it still waits");
    assert_eq!(ran(&directory).len(), 0);
    free(&directory);
    let result = command.await.unwrap().unwrap();
    assert_eq!(result["runtime"]["value"]["text"], "22", "{result}");
    assert_eq!(ran(&directory).len(), 1, "once");
    console.stop().await;
}

#[tokio::test]
async fn a_stop_takes_back_a_command_that_has_not_begun() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    let identity = connect_fixture(&console, "22").await;
    let expression =
        json!({"action":"evaluate","session_id":identity,"target_id":"22","source":"1"});
    for request in [evaluate(&identity), expression] {
        occupy(&directory);
        let command = start(&console, request);
        waiting(&console).await;
        let asked = Instant::now();
        let stopping = console.action(&interrupt(&identity)).await.unwrap();
        assert_eq!(stopping["command"], "stopping");
        let result = command.await.unwrap().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(1), "at once");
        assert_eq!(result["status"], "stopped");
        assert_eq!(result["code"], "cancelled");
        assert_eq!(result["text"], NEVER_BEGAN);
        crate::validation::schema("NativeConsoleEvaluation", &result, 500).unwrap();
        // The page is still busy, and the Console goes on.
        let state = console.state().await;
        assert_eq!(state["binding_state"], "connected", "{state}");
        assert!(state.get("busy").is_none(), "{state}");
        free(&directory);
    }
    console.action(&evaluate(&identity)).await.unwrap();
    assert_eq!(
        ran(&directory).len(),
        1,
        "only the one that was not stopped"
    );
    console.stop().await;
}

#[tokio::test]
async fn a_backend_that_ends_takes_its_command_back() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    let identity = connect_fixture(&console, "22").await;
    occupy(&directory);
    let command = start(&console, evaluate(&identity));
    waiting(&console).await;
    let asked = Instant::now();
    console.stop().await;
    assert!(asked.elapsed() < Duration::from_secs(5), "the page is busy");
    assert_eq!(command.await.unwrap().unwrap()["text"], NEVER_BEGAN);
    free(&directory);
    assert_eq!(ran(&directory).len(), 0);
}

/// Disconnect has to tell the page to forget its values and rules. A busy page
/// cannot be told, so nothing is forgotten, and nothing is owed either: the
/// Console goes on, and the next Disconnect does it.
#[tokio::test]
async fn a_disconnect_from_a_busy_page_owes_nothing_and_is_sent_again() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let watch = json!({"operation":"watch","keep":true,"rules":{"events":["click"]}});
    console.action(&runtime(&identity, watch)).await.unwrap();
    let armed = console.watch().unwrap();
    assert_eq!(armed["armed"]["target_id"], "22");
    assert_eq!(armed["kept"]["target_id"], "22");
    let before = ran(&directory).len();
    occupy(&directory);
    let stop = json!({"action":"stop","session_id":identity});
    let error = console.action(&stop).await.unwrap_err();
    assert_eq!((error.status, error.reason.code), (408, Code::Timeout));
    assert!(
        error.message.contains("nothing was done"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("send stop again"),
        "{}",
        error.message
    );
    let read = Instant::now();
    let state = console.state().await;
    assert!(read.elapsed() < Duration::from_secs(1));
    assert_eq!(state["binding_state"], "connected", "{state}");
    assert_eq!(state["session_id"], identity.as_str());
    assert!(state.get("busy").is_none(), "{state}");
    assert_eq!(console.watch().unwrap(), armed);
    free(&directory);
    assert_eq!(ran(&directory).len(), before);
    console.action(&stop).await.unwrap();
    let sources: Vec<Value> = ran(&directory)[before..]
        .iter()
        .map(|command| command["source"].clone())
        .collect();
    assert_eq!(
        sources,
        [r#"{"operation":"unwatch"}"#, r#"{"operation":"clear"}"#]
    );
    assert_eq!(console.state().await["binding_state"], "ready");
    console.stop().await;
}

/// Rules that were armed and kept still are after a `watch` or an `unwatch` that
/// never began, and so a Console Stop still disarms them.
#[tokio::test]
async fn a_watch_that_never_began_leaves_the_rules_as_they_were() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    let identity = connect_fixture(&console, "22").await;
    let watch = json!({"operation":"watch","keep":true,"rules":{"events":["click"]}});
    console.action(&runtime(&identity, watch)).await.unwrap();
    let before = console.watch().unwrap();
    assert_eq!(before["kept"]["origin"], "https://same.test");
    for command in [
        json!({"operation":"unwatch"}),
        json!({"operation":"watch","rules":{"timers":true}}),
    ] {
        occupy(&directory);
        let command = start(&console, runtime(&identity, command));
        waiting(&console).await;
        console.action(&interrupt(&identity)).await.unwrap();
        assert_eq!(command.await.unwrap().unwrap()["text"], NEVER_BEGAN);
        assert_eq!(console.watch().unwrap(), before);
        free(&directory);
    }
    console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap();
    assert!(
        ran(&directory)
            .iter()
            .any(|command| command["source"] == r#"{"operation":"unwatch"}"#)
    );
    console.stop().await;
}

/// A `watch` or an `unwatch` whose page never said what became of it may have
/// left rules armed. The state says so, and a Disconnect disarms them.
#[tokio::test]
async fn a_disconnect_disarms_rules_nobody_knows_of() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    let known = json!({"armed":null,"kept":null,"unknown":false});
    let unknown = json!({"armed":null,"kept":null,"unknown":true});
    let watch = json!({"operation":"watch","rules":{"events":["click"]}});
    let unwatch = json!({"operation":"unwatch"});
    let disarmed = |since: usize| {
        ran(&directory)[since..]
            .iter()
            .filter(|command| command["source"] == r#"{"operation":"unwatch"}"#)
            .count()
    };
    // A page that does not answer its Stop, and one that says the command was
    // stopped on its way.
    for (page, ends, armed) in [
        ("silent-page", "timeout", false),
        ("endless-command", "stopped", false),
        ("silent-page", "timeout", true),
    ] {
        let identity = connect_fixture(&console, "22").await;
        assert_eq!(console.watch().unwrap(), known);
        if armed {
            let answer = console.action(&runtime(&identity, watch.clone())).await;
            assert_eq!(answer.unwrap()["runtime"]["status"], "ok");
        }
        std::fs::write(directory.path().join(page), "").unwrap();
        let command = if armed { &unwatch } else { &watch };
        let command = start(&console, runtime(&identity, command.clone()));
        waiting(&console).await;
        console.action(&interrupt(&identity)).await.unwrap();
        assert_eq!(command.await.unwrap().unwrap()["status"], ends);
        std::fs::remove_file(directory.path().join(page)).unwrap();
        assert_eq!(console.watch().unwrap(), unknown);
        // Commands that say nothing of the rules leave it so.
        console.action(&evaluate(&identity)).await.unwrap();
        assert_eq!(console.watch().unwrap(), unknown);
        let before = ran(&directory).len();
        let stop = json!({"action":"stop","session_id":identity});
        console.action(&stop).await.unwrap();
        assert_eq!(disarmed(before), 1, "{page}, armed before: {armed}");
        assert_eq!(console.watch().unwrap(), known);
    }
    // The next answer of the page settles it, and so does the end of the page.
    let refused = json!({"operation":"watch","rules":{"events":["__refused__"]}});
    let gone = json!({"operation":"evaluate","source":"1"});
    for (next, settled) in [(&watch, 1), (&unwatch, 0), (&refused, 0), (&gone, 0)] {
        let identity = connect_fixture(&console, "22").await;
        let lost = json!({"operation":"watch","rules":{"events":["__renderer_gone__"]}});
        let answer = console.action(&runtime(&identity, lost)).await.unwrap();
        assert_eq!(answer["status"], "disconnected");
        assert_eq!(console.watch().unwrap(), unknown);
        if next == &gone {
            std::fs::write(
                directory.path().join("targets.json"),
                r#"[{"id":11,"url":"https://same.test/page"}]"#,
            )
            .unwrap();
        }
        console
            .action(&runtime(&identity, next.clone()))
            .await
            .unwrap();
        assert_eq!(console.watch().unwrap()["unknown"], false, "{next}");
        let before = ran(&directory).len();
        let stop = json!({"action":"stop","session_id":identity});
        console.action(&stop).await.unwrap();
        assert_eq!(disarmed(before), settled, "{next}");
    }
    console.stop().await;
}

/// Only the browser knows whether a command had begun when its document went, so
/// what it says is what the caller reads.
#[tokio::test]
async fn a_document_that_goes_under_a_command_is_not_said_to_have_run_nothing() {
    let (console, _directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let command = json!({"operation":"evaluate","source":"__document_gone__"});
    let result = console.action(&runtime(&identity, command)).await.unwrap();
    assert_eq!(result["status"], "stale_target");
    assert_eq!(result["code"], "target_unavailable");
    let text = result["text"].as_str().unwrap();
    assert!(
        text.contains("document 22 was replaced or closed"),
        "{text}"
    );
    assert!(text.contains("side effects may have occurred"), "{text}");
    assert!(!text.contains("Nothing was run"), "{text}");
    // The next one is refused here and says so.
    let result = console.action(&evaluate(&identity)).await.unwrap();
    assert_eq!(result["status"], "stale_target");
    assert!(result["text"].as_str().unwrap().contains("Nothing was run"));
    console.stop().await;
}
