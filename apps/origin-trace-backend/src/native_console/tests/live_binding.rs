//! The live capture's Console binding: exact document ids, selection and
//! its staleness, reconnecting, the first handshake, and a missing binding.
use super::*;
use crate::native_console::live::{LOST_EXITED, LOST_HANDSHAKE};

#[tokio::test]
async fn connect_live_does_not_launch_a_browser_when_the_capture_has_no_binding() {
    let directory = tempfile::tempdir().unwrap();
    let mut options = Options::try_parse_from([
        "origin-trace-backend",
        "--native-console-live-directory",
        directory.path().to_str().unwrap(),
    ])
    .unwrap();
    // --brave-binary also reads REB_BRAVE_BINARY, which a developer who runs
    // live checks has set; this case is a backend with no browser.
    options.brave_binary = None;
    let console = NativeConsole::new(&options);
    let state = console.state().await;
    assert_eq!(state["state"], "idle");
    assert_eq!(state["document_source"], "live_capture");
    assert_eq!(state["available"], false);
    assert_eq!(state["targets"], json!([]));
    let error = console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":"12","confirm_live":true}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 409);
    assert!(
        error
            .message
            .contains("second browser profile was not launched")
    );
    assert!(console.inner.session.lock().await.is_none());
}

#[tokio::test]
async fn live_exact_ids_ignore_duplicate_urls_and_keep_metadata_whole() {
    let (console, directory) = live_fixture().await;
    let long_url = format!("https://same.test/{}", "a".repeat(1024 * 1024));
    std::fs::write(
        directory.path().join("targets.json"),
        json!([
            {"id":11,"url":format!("{long_url}first")},
            {"id":22,"url":format!("{long_url}second")}
        ])
        .to_string(),
    )
    .unwrap();
    let state = console.state().await;
    assert_eq!(state["targets"][0]["url"], format!("{long_url}first"));
    assert_eq!(state["targets"][1]["url"], format!("{long_url}second"));
    assert_eq!(state["truncated"], false);
    assert_eq!(state["targets"][0]["id"], "11");
    assert_eq!(state["targets"][1]["id"], "22");
    let before = requests(&directory).len();
    for confirmation in [json!(false), Value::Null] {
        let error = console
            .action(
                &json!({"action":"connect_live","binding_id":"42","target_id":"22","confirm_live":confirmation}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.status, 400);
    }
    assert_eq!(
        requests(&directory).len(),
        before,
        "unconfirmed connection must not dispatch"
    );
    let identity = connect_fixture(&console, "22").await;
    let connected = console.state().await;
    assert_eq!(connected["selected_target_id"], "22");
    let before = requests(&directory).len();
    let wrong = console.action(&json!({"action":"runtime","session_id":identity,"target_id":"11","command":{"operation":"evaluate","source":"location.href"}})).await.unwrap();
    assert_eq!(wrong["status"], "stale_target");
    assert_eq!(
        requests(&directory).len(),
        before,
        "another eligible tab is not authorized"
    );
    let result = console.action(&json!({"action":"runtime","session_id":identity,"target_id":"22","command":{"operation":"evaluate","source":"location.href"}})).await.unwrap();
    assert_eq!(result["runtime"]["value"]["text"], "22");
    assert_eq!(requests(&directory).last().unwrap()["target"], 22);
    let refreshed = console
        .action(&json!({"action":"targets","session_id":identity}))
        .await
        .unwrap();
    assert_eq!(refreshed["selected_target_id"], "22");
    console.stop().await;
}

#[tokio::test]
async fn live_replaced_binding_rejects_reused_document_id_before_dispatch() {
    let (console, directory) = live_fixture().await;
    assert_eq!(console.state().await["binding_id"], "42");
    if let LiveBridge::Ready(session) = &mut *console.inner.live.lock().await {
        session.binding_id = "99".into();
    }
    let before = requests(&directory).len();
    let error = console.action(&json!({"action":"connect_live","binding_id":"42","target_id":"22","confirm_live":true})).await.unwrap_err();
    assert_eq!(error.status, 409);
    assert_eq!(requests(&directory).len(), before);
    assert!(console.inner.session.lock().await.is_none());
    let state = console.state().await;
    assert_eq!(state["binding_id"], "99");
    assert_eq!(state["targets"][1]["id"], "22");
    console.stop().await;
}

#[tokio::test]
async fn live_navigation_reload_close_revoke_authorization_without_dispatch() {
    for replacement in [
        json!([{"id":33,"url":"https://same.test/other"}]),
        json!([{"id":33,"url":"https://same.test/page"}]),
        json!([]),
    ] {
        let (console, directory) = live_fixture().await;
        let identity = connect_fixture(&console, "22").await;
        std::fs::write(
            directory.path().join("targets.json"),
            replacement.to_string(),
        )
        .unwrap();
        let before = requests(&directory).len();
        let result = console.action(&json!({"action":"runtime","session_id":identity,"target_id":"22","command":{"operation":"inspect","handle":"7","offset":0}})).await.unwrap();
        assert_eq!(result["status"], "stale_target");
        let after = requests(&directory);
        assert_eq!(after.len(), before + 1);
        assert_eq!(
            after.last().unwrap()["operation"],
            1,
            "no runtime dispatched after document invalidation"
        );
        // Even a faulty peer reintroducing the old number cannot revive consent.
        std::fs::write(
            directory.path().join("targets.json"),
            r#"[{"id":22,"url":"https://same.test/page"}]"#,
        )
        .unwrap();
        let result = console.action(&json!({"action":"evaluate","session_id":identity,"target_id":"22","source":"location.href"})).await.unwrap();
        assert_eq!(result["status"], "stale_target");
        assert_eq!(requests(&directory).len(), after.len());
        console.stop().await;
    }
}

#[tokio::test]
async fn live_selection_goes_stale_visibly_and_refusals_name_the_next_step() {
    let (console, directory) = live_fixture().await;
    let identity = connect_fixture(&console, "22").await;
    let listing = console.state().await;
    assert_eq!(
        listing["selection"],
        json!({"status":"selected","target_id":"22"})
    );
    // Another listed document is refused before the wire, not remapped.
    let before = requests(&directory).len();
    let other = console
        .action(&json!({"action":"evaluate","session_id":identity,"target_id":"11","source":"1"}))
        .await
        .unwrap();
    assert_eq!(other["status"], "stale_target");
    assert!(
        other["text"]
            .as_str()
            .unwrap()
            .contains("connect_live with target_id 11")
    );
    assert_eq!(requests(&directory).len(), before);
    let busy = console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":"11","confirm_live":true}))
        .await
        .unwrap_err();
    assert!(busy.message.contains(&identity) && busy.message.contains("send stop"));
    // A navigation replaces document 22; the listing says so until stop.
    std::fs::write(
        directory.path().join("targets.json"),
        r#"[{"id":11,"url":"https://same.test/page"},{"id":33,"url":"https://same.test/page"}]"#,
    )
    .unwrap();
    let stale = console.state().await;
    assert!(stale["selected_target_id"].is_null());
    assert_eq!(stale["selection"]["status"], "stale");
    assert_eq!(stale["selection"]["target_id"], "22");
    let refused = console
        .action(&json!({"action":"evaluate","session_id":identity,"target_id":"22","source":"1"}))
        .await
        .unwrap();
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("replaced or closed")
    );
    console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap();
    assert_eq!(console.state().await["selection"], json!({"status":"none"}));
    // A session without the browser-session permission and a browser that
    // lacks the overlay are different next steps.
    let identity = connect_fixture(&console, "33").await;
    let arm = json!({"action":"arm_document_start","session_id":identity,"confirm_document_start":true,
        "scripts":[{"origin":"https://same.test","frame":"child","source":"report(1);"}]});
    let missing = console.action(&arm).await.unwrap_err();
    assert_eq!(missing.status, 503);
    assert!(
        missing
            .message
            .contains("Allow document-start Console scripts")
    );
    assert!(missing.message.contains("disposable Console session"));
    let mut console = console;
    Arc::get_mut(&mut console.inner)
        .expect("no task holds the console")
        .live_document_start_permitted = true;
    let unsupported = console.action(&arm).await.unwrap_err();
    assert!(
        unsupported
            .message
            .contains("Brave Browser Development has them from v0.5.1 on")
    );
    let read = console.document_start(0).await.unwrap();
    assert_eq!(read["document_start"]["status"], "unavailable");
    assert!(
        read["document_start"]["message"]
            .as_str()
            .unwrap()
            .contains("Brave Browser Development has them from v0.5.1 on")
    );
    console.stop().await;
}

#[tokio::test]
async fn live_reconnect_clears_values_rotates_identity_and_rejects_stale_handles() {
    let (console, directory) = live_fixture().await;
    let first = connect_fixture(&console, "22").await;
    console.action(&json!({"action":"runtime","session_id":first,"target_id":"22","command":{"operation":"evaluate","source":"({a:1})"}})).await.unwrap();
    console
        .action(&json!({"action":"stop","session_id":first}))
        .await
        .unwrap();
    let last = requests(&directory).pop().unwrap();
    assert_eq!(last["target"], 22);
    assert_eq!(last["source"], r#"{"operation":"clear"}"#);
    assert!(matches!(
        &*console.inner.live.lock().await,
        LiveBridge::Ready(session) if session.browser.is_none()
    ));
    let second = connect_fixture(&console, "11").await;
    assert_ne!(first, second);
    let before = requests(&directory).len();
    let error = console.action(&json!({"action":"runtime","session_id":first,"target_id":"22","command":{"operation":"inspect","handle":"7","offset":0}})).await.unwrap_err();
    assert_eq!(error.status, 409);
    assert_eq!(requests(&directory).len(), before);
    // Binding loss stays live/unavailable and cannot spawn or bind a replacement.
    console
        .inner
        .session
        .lock()
        .await
        .as_mut()
        .unwrap()
        .bridge
        .stop()
        .await;
    let state = console.state().await;
    assert_eq!(state["document_source"], "live_capture");
    assert_eq!(state["live_available"], false);
    assert_eq!(state["binding_state"], "lost");
    assert!(state["message"].as_str().unwrap().contains(LOST_EXITED));
    assert_eq!(state["targets"], json!([]));
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    assert!(
        console
            .action(&json!({"action":"connect_live","binding_id":"42","target_id":"11","confirm_live":true}))
            .await
            .is_err()
    );
    assert_eq!(requests(&directory).len(), before);
    console.stop().await;
}

#[tokio::test]
async fn the_first_browser_answer_waits_in_the_handshake_and_a_failed_one_is_reported() {
    let (session, directory) = live_peer();
    std::fs::write(directory.path().join("slow-listing"), "0.4").unwrap();
    let mut options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    options.native_console_live_directory = Some(directory.path().into());
    let console = NativeConsole::new(&options);
    console.inner.handshake(session).await;
    let started = std::time::Instant::now();
    let state = console.state().await;
    assert!(
        started.elapsed() < Duration::from_millis(300),
        "a read never waits for the browser"
    );
    assert_eq!(state["binding_state"], "connecting");
    assert_eq!(state["live_available"], false);
    assert!(
        state["message"]
            .as_str()
            .unwrap()
            .contains("Waiting for the capture browser")
    );
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    let error = console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":"22","confirm_live":true}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 409);
    std::fs::remove_file(directory.path().join("slow-listing")).unwrap();
    settle(&console).await;
    let state = console.state().await;
    assert_eq!(state["binding_state"], "ready");
    assert_eq!(state["targets"][1]["id"], "22");
    console.stop().await;
    assert_eq!(console.state().await["binding_state"], "lost");

    // A bridge that never answers is reported lost, with why.
    let (mut session, directory) = live_peer();
    session.bridge.stop().await;
    let mut options = Options::try_parse_from(["origin-trace-backend"]).unwrap();
    options.native_console_live_directory = Some(directory.path().into());
    let console = NativeConsole::new(&options);
    console.inner.handshake(session).await;
    settle(&console).await;
    let state = console.state().await;
    assert_eq!(state["binding_state"], "lost");
    let message = state["message"].as_str().unwrap();
    assert!(message.contains(LOST_HANDSHAKE), "{message}");
    assert!(message.contains("restart the capture"), "{message}");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
    let error = console
        .action(&json!({"action":"connect_live","binding_id":"42","target_id":"22","confirm_live":true}))
        .await
        .unwrap_err();
    assert!(error.message.contains(LOST_HANDSHAKE), "{}", error.message);
}

#[tokio::test]
async fn arming_in_a_reused_directory_leaves_exactly_one_marker() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        directory.path().join("binding"),
        "1\n/tmp/earlier/console.sock\n/tmp/earlier/token\n",
    )
    .unwrap();
    let options = Options::try_parse_from([
        "origin-trace-backend",
        "--native-console",
        "/nonexistent/reb-console",
        "--native-console-live-directory",
        directory.path().to_str().unwrap(),
    ])
    .unwrap();
    let console = NativeConsole::new(&options);
    console.arm_live_bridge().await;
    assert!(!directory.path().join("binding").exists());
    assert!(directory.path().join("binding.absent").is_file());
    let state = console.state().await;
    assert_eq!(state["binding_state"], "absent");
    crate::validation::schema("NativeConsoleState", &state, 500).unwrap();
}
