//! Commands on a live binding: watch rules, a renderer or client that goes
//! away mid-command, interrupt, and reads that wait for actions.
use super::*;

#[tokio::test]
async fn live_watch_is_tracked_disarmed_on_stop_and_cleared_by_navigation() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let rules = json!({"events":["click"],"exceptions":"uncaught"});
    let watch = |session: &str, operation: &str| {
        let mut command = json!({"operation": operation});
        if operation == "watch" {
            command["rules"] = rules.clone();
        }
        json!({"action":"runtime","session_id":session,"target_id":"22","command":command})
    };
    let none = json!({"armed": null, "kept": null, "unknown": false});
    console.action(&watch(&identity, "watch")).await.unwrap();
    assert_eq!(
        console.watch().unwrap(),
        json!({"armed":{"session_id":identity,"target_id":"22","rules":rules},"kept":null,"unknown":false})
    );
    console.action(&watch(&identity, "unwatch")).await.unwrap();
    assert_eq!(console.watch().unwrap(), none);
    console.action(&watch(&identity, "watch")).await.unwrap();
    console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap();
    let sent: Vec<Value> = requests(&directory)
        .into_iter()
        .map(|request| request["source"].clone())
        .collect();
    let unwatch = sent.iter().rposition(|s| s == r#"{"operation":"unwatch"}"#);
    let clear = sent.iter().rposition(|s| s == r#"{"operation":"clear"}"#);
    assert!(unwatch.unwrap() < clear.unwrap(), "{sent:?}");
    assert_eq!(console.watch().unwrap(), none);

    // A kept scope: the browser names the document's origin and frame
    // kind, and the backend keeps the rules without their DOM rules.
    let second = connect_fixture(&console, "22").await;
    let mut keep = watch(&second, "watch");
    keep["command"]["keep"] = json!(true);
    keep["command"]["rules"]["dom"] = json!([{"handle":"7","removal":true}]);
    console.action(&keep).await.unwrap();
    let kept = json!({"origin":"https://same.test","frame":"top","rules":rules,
        "session_id":second,"target_id":"22"});
    assert_eq!(console.watch().unwrap()["kept"], kept);
    let mut refused = keep.clone();
    refused["command"]["keep"] = json!("yes");
    assert!(console.action(&refused).await.is_err());
    // Navigation ends the document's own arm; the scope stays, and Stop
    // still forgets it through that document.
    std::fs::write(
        directory.path().join("targets.json"),
        r#"[{"id":11,"url":"https://same.test/page"}]"#,
    )
    .unwrap();
    console.state().await;
    assert_eq!(console.watch().unwrap()["armed"], Value::Null);
    assert_eq!(console.watch().unwrap()["kept"], kept);
    let before = requests(&directory).len();
    console
        .action(&json!({"action":"stop","session_id":second}))
        .await
        .unwrap();
    let after = requests(&directory);
    assert!(
        after[before..]
            .iter()
            .any(|request| request["source"] == r#"{"operation":"unwatch"}"#
                && request["target"] == 22),
        "{after:?}"
    );
    assert_eq!(console.watch().unwrap(), none);

    // A watch without keep on the same document clears the scope.
    let third = connect_fixture(&console, "11").await;
    let mut keep = watch(&third, "watch");
    keep["target_id"] = json!("11");
    keep["command"]["keep"] = json!(true);
    console.action(&keep).await.unwrap();
    assert_eq!(console.watch().unwrap()["kept"]["target_id"], "11");
    keep["command"].as_object_mut().unwrap().remove("keep");
    console.action(&keep).await.unwrap();
    assert_eq!(console.watch().unwrap()["kept"], Value::Null);
    assert_eq!(console.watch().unwrap()["armed"]["target_id"], "11");
    console.stop().await;
}

#[tokio::test]
async fn a_renderer_that_goes_away_mid_command_does_not_end_the_live_binding() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let gone = console
        .action(
            &json!({"action":"runtime","session_id":identity,"target_id":"22",
        "command":{"operation":"evaluate","source":"__renderer_gone__"}}),
        )
        .await
        .unwrap();
    assert_eq!(gone["status"], "disconnected");
    assert_eq!(gone["code"], "command_outcome_unknown");
    assert_eq!(gone["text"], "Renderer disconnected");
    let evaluations = |directory: &TempDir| {
        requests(directory)
            .iter()
            .filter(|request| request["operation"] == 3)
            .count()
    };
    assert_eq!(
        evaluations(&directory),
        1,
        "an unknown outcome is never retried"
    );
    let state = console.state().await;
    assert_eq!(state["session_id"], identity);
    assert_eq!(state["binding_state"], "connected");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    let next = console
        .action(
            &json!({"action":"runtime","session_id":identity,"target_id":"22",
        "command":{"operation":"evaluate","source":"1"}}),
        )
        .await
        .unwrap();
    assert_eq!(next["runtime"]["status"], "ok");
    console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap();
    assert_eq!(binding(&console), "ready");
    console.stop().await;
}

#[tokio::test]
async fn interrupt_stops_a_running_command_without_waiting_for_its_action() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let interrupt = json!({"action":"interrupt","session_id":identity});
    // With nothing running, nothing is sent.
    let idle = console.action(&interrupt).await.unwrap();
    assert_eq!(idle["command"], "none");
    crate::validation::schema("NativeConsoleInterrupt", &idle, 500).unwrap();
    let stale = console
        .action(&json!({"action":"interrupt","session_id":"9"}))
        .await
        .unwrap_err();
    assert_eq!(stale.status, 409);
    std::fs::write(directory.path().join("endless-command"), "").unwrap();
    let inner = console.inner.clone();
    let evaluate = json!({"action":"runtime","session_id":identity,"target_id":"22",
        "command":{"operation":"evaluate","source":"for (;;);"}});
    let running = tokio::spawn(async move { inner.action(&evaluate).await });
    let state = loop {
        let state = console.state().await;
        if state.get("command").is_some() {
            break state;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(state["command"]["status"], "running");
    assert_eq!(state["binding_state"], "connected");
    assert_eq!(state["selected_target_id"], "22");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    let request = state["command"]["request_id"].as_str().unwrap().to_owned();
    // Another action is refused while the command holds the session.
    let busy = console
        .action(&json!({"action":"targets","session_id":identity}))
        .await
        .unwrap_err();
    assert_eq!(busy.status, 409);
    let sent = console.action(&interrupt).await.unwrap();
    assert_eq!(sent["command"], "stopping");
    crate::validation::schema("NativeConsoleInterrupt", &sent, 500).unwrap();
    let stopped = running.await.unwrap().unwrap();
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["code"], "cancelled");
    crate::validation::schema("NativeConsoleEvaluation", &stopped, 500).unwrap();
    let stop = requests(&directory)
        .into_iter()
        .find(|request| request["operation"] == 5)
        .unwrap();
    assert_eq!(stop["request"].to_string(), request);
    assert!(console.state().await.get("command").is_none());
    // The session stays usable after a stopped command.
    std::fs::remove_file(directory.path().join("endless-command")).unwrap();
    let next = console
        .action(
            &json!({"action":"runtime","session_id":identity,"target_id":"22",
            "command":{"operation":"evaluate","source":"1"}}),
        )
        .await
        .unwrap();
    assert_eq!(next["runtime"]["status"], "ok");
    console.stop().await;
}

#[tokio::test]
async fn a_client_that_disconnects_mid_command_does_not_end_the_live_binding() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    std::fs::write(directory.path().join("slow-command"), "0.4").unwrap();
    let evaluate = json!({"action":"runtime","session_id":identity,"target_id":"22",
        "command":{"operation":"evaluate","source":"1"}});
    // The HTTP future is dropped while the browser is still answering.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), console.action(&evaluate))
            .await
            .is_err()
    );
    std::fs::remove_file(directory.path().join("slow-command")).unwrap();
    // The command finishes on its own. A read reports it while it runs
    // rather than waiting for it.
    let state = console.state().await;
    assert_eq!(state["state"], "ready");
    assert_eq!(state["session_id"], identity);
    assert_eq!(state["binding_state"], "connected");
    assert_eq!(state["command"]["status"], "running");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    while console.state().await.get("command").is_some() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let before = requests(&directory).len();
    let next = console.action(&evaluate).await.unwrap();
    assert_eq!(next["runtime"]["status"], "ok");
    assert_eq!(
        requests(&directory)[before..]
            .iter()
            .filter(|request| request["operation"] == 3)
            .count(),
        1
    );
    console.stop().await;
}

#[tokio::test]
async fn state_reads_wait_for_actions_instead_of_failing_them() {
    let (console, directory) = live_fixture().await;
    let console = Arc::new(console);
    std::fs::write(directory.path().join("slow-listing"), "0.3").unwrap();
    let reader = console.clone();
    let read = tokio::spawn(async move { reader.state().await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Connecting waits for the read's listing instead of failing.
    let identity = connect_fixture(&console, "22").await;
    assert_eq!(read.await.unwrap()["binding_state"], "ready");
    std::fs::remove_file(directory.path().join("slow-listing")).unwrap();
    // A connected read lists once, so the selection it reports is current.
    let before = requests(&directory).len();
    let state = console.state().await;
    assert_eq!(state["binding_state"], "connected");
    assert_eq!(state["selected_target_id"], "22");
    assert_eq!(state["targets"][1]["id"], "22");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    let listed = &requests(&directory)[before..];
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["operation"], 1);
    // A read during a running command waits for it and leaves it alone.
    std::fs::write(directory.path().join("slow-command"), "0.3").unwrap();
    let actor = console.clone();
    let command = tokio::spawn(async move {
        actor
            .action(
                &json!({"action":"runtime","session_id":identity,"target_id":"22",
            "command":{"operation":"evaluate","source":"1"}}),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(console.state().await["binding_state"], "connected");
    assert_eq!(command.await.unwrap().unwrap()["runtime"]["status"], "ok");
    console.stop().await;
}
