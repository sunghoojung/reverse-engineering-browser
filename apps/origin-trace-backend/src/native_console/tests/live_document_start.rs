//! Document-start scripts on a live binding: changing the armed set, and a
//! Stop that clears it or reports that the clear was not confirmed.
use super::*;

async fn arm_fixture(console: &NativeConsole, directory: &TempDir) -> String {
    std::fs::write(directory.path().join("document-start"), "").unwrap();
    let identity = connect_fixture(console, "22").await;
    let armed = console
        .action(&json!({"action":"arm_document_start","session_id":identity,"confirm_document_start":true,
            "scripts":[{"origin":"https://same.test","frame":"top","source":"report(1);"}]}))
        .await
        .unwrap();
    assert_eq!(armed["document_start"]["scripts"][0]["script_id"], "1");
    identity
}

#[tokio::test]
async fn live_add_and_remove_change_the_armed_set_without_replacing_it() {
    let (console, directory) = live_fixture().await;
    let identity = arm_fixture(&console, &directory).await;
    let ids = |result: &Value| {
        result["document_start"]["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|script| script["script_id"].clone())
            .collect::<Vec<_>>()
    };
    let added = console
        .action(&json!({"action":"add_document_start","session_id":identity,"confirm_document_start":true,
            "scripts":[{"origin":"https://same.test","frame":"child","source":"report(2);"}]}))
        .await
        .unwrap();
    crate::validation::schema("NativeConsoleDocumentStartResult", &added, 500).unwrap();
    assert_eq!(ids(&added), [json!("1"), json!("2")]);
    let sent = requests(&directory).pop().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(sent["source"].as_str().unwrap()).unwrap()["operation"],
        "add"
    );
    // An add runs snippets as an arm does, so it needs the same
    // confirmation, and a malformed removal sends nothing.
    let before = requests(&directory).len();
    let error = console
        .action(&json!({"action":"add_document_start","session_id":identity,
            "scripts":[{"origin":"https://same.test","frame":"top","source":"report(3);"}]}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 400);
    for script_ids in [
        json!([]),
        json!(["1", "1"]),
        json!(["01"]),
        json!([1]),
        json!("1"),
    ] {
        let error = console
            .action(&json!({"action":"remove_document_start","session_id":identity,"script_ids":script_ids}))
            .await
            .unwrap_err();
        assert_eq!(error.status, 400, "{script_ids}");
    }
    assert_eq!(requests(&directory).len(), before);
    let removed = console
        .action(&json!({"action":"remove_document_start","session_id":identity,"script_ids":["1"]}))
        .await
        .unwrap();
    crate::validation::schema("NativeConsoleDocumentStartResult", &removed, 500).unwrap();
    assert_eq!(ids(&removed), [json!("2")]);
    assert_eq!(
        requests(&directory).pop().unwrap()["source"],
        r#"{"operation":"remove","script_ids":["1"]}"#
    );
    console.stop().await;
}

#[tokio::test]
async fn live_stop_clears_armed_document_start_scripts_before_reporting_idle() {
    let (console, directory) = live_fixture().await;
    let identity = arm_fixture(&console, &directory).await;
    let stopped = console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap();
    assert_eq!(stopped["state"], "idle");
    // The capture browser keeps its registry across Console connections,
    // so Stop itself must have cleared it before reporting idle.
    let last = requests(&directory).pop().unwrap();
    assert_eq!(last["operation"], 4);
    assert_eq!(last["source"], r#"{"operation":"clear"}"#);
    let idle = console.document_start(0).await.unwrap();
    assert_eq!(idle["document_start"]["status"], "idle");
    crate::validation::schema("NativeConsoleDocumentStart", &idle, 500).unwrap();
    let second = connect_fixture(&console, "22").await;
    let state = console.document_start(0).await.unwrap();
    assert_eq!(state["session_id"], second);
    assert_eq!(state["document_start"]["scripts"], json!([]));
    // Nothing armed means nothing to clear: Stop sends no extra request.
    let before = requests(&directory).len();
    console
        .action(&json!({"action":"stop","session_id":second}))
        .await
        .unwrap();
    assert!(
        requests(&directory)[before..]
            .iter()
            .all(|request| request["operation"] != 4)
    );
    console.stop().await;
}

#[tokio::test]
async fn live_stop_reports_an_unconfirmed_clear_instead_of_idle() {
    let (console, directory) = live_fixture().await;
    let identity = arm_fixture(&console, &directory).await;
    std::fs::write(directory.path().join("clear-refused"), "").unwrap();
    let error = console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 409);
    assert!(
        error.message.contains("did not confirm"),
        "{}",
        error.message
    );
    // The binding is ended rather than handed back with a set still armed.
    assert_eq!(binding(&console), "lost");
    let state = console.document_start(0).await.unwrap();
    assert_eq!(state["state"], "idle");
    assert_eq!(state["document_start"]["status"], "unconfirmed");
    assert!(
        state["document_start"]["message"]
            .as_str()
            .unwrap()
            .contains("Restart the capture")
    );
    crate::validation::schema("NativeConsoleDocumentStart", &state, 500).unwrap();
    assert_eq!(console.state().await["live_available"], false);
    console.stop().await;
}

#[tokio::test]
async fn live_stop_of_a_failed_connection_never_reports_an_armed_set_gone() {
    let (console, directory) = live_fixture().await;
    let identity = arm_fixture(&console, &directory).await;
    console
        .inner
        .session
        .lock()
        .await
        .as_mut()
        .unwrap()
        .poisoned = true;
    let state = console.document_start(0).await.unwrap();
    assert_eq!(state["document_start"]["status"], "unconfirmed");
    crate::validation::schema("NativeConsoleDocumentStart", &state, 500).unwrap();
    let before = requests(&directory).len();
    let error = console
        .action(&json!({"action":"stop","session_id":identity}))
        .await
        .unwrap_err();
    assert_eq!(error.status, 409);
    // A failed connection is never reused to send the clear.
    assert_eq!(requests(&directory).len(), before);
    assert_eq!(
        console.document_start(0).await.unwrap()["document_start"]["status"],
        "unconfirmed"
    );
    console.stop().await;
}
