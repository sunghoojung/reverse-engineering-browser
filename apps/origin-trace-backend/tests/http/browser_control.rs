//! Session actions and browser tools drive only this session's capture
//! browser.
use crate::support::broker::{FakeBroker, capture_action};
use crate::support::{Server, assert_contract_response, metadata_event};
use serde_json::{Value, json};
use std::process::Command;

#[cfg(unix)]
#[tokio::test]
async fn session_actions_drive_only_this_sessions_capture_browser() {
    use std::os::unix::fs::PermissionsExt;
    let idle = Server::start().await;
    let open = json!({"action":"open_url","url":"https://example.test/"});
    let response = idle.action("/api/session/actions", open.clone()).await;
    let bytes = assert_contract_response(response, "post", "/api/session/actions", 409).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["code"],
        "idle_backend"
    );

    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let profile = root.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let record = root.path().join("brave-args");
    let brave = root.path().join("brave.sh");
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--brave-binary".into(),
        brave.display().to_string(),
        "--brave-profile".into(),
        profile.display().to_string(),
        // PID 1 is never this backend's parent, so end must refuse.
        "--launcher-pid".into(),
        "1".into(),
    ])
    .await;
    let _broker = FakeBroker::start(server.root.path(), &socket);
    let call = |body: Value| server.action("/api/session/actions", body);
    let code = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap()["code"].clone();

    let stopped = assert_contract_response(
        call(open.clone()).await,
        "post",
        "/api/session/actions",
        409,
    )
    .await;
    assert_eq!(code(stopped), "target_unavailable");
    assert!(
        !record.exists(),
        "no browser may start without the capture browser"
    );
    for body in [
        json!({"action":"open_url"}),
        json!({"action":"open_url","url":"ftp://example.test/"}),
        json!({"action":"open_url","url":"https://user:pw@example.test/"}),
        json!({"action":"end"}),
        json!({"action":"reload"}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/session/actions", 400).await;
    }
    // A stand-in capture browser: it records how it was invoked and, as a
    // connected capture browser would, a native record lands in the store.
    std::fs::write(
        &brave,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' '{}' >> '{}'\n",
            record.display(),
            metadata_event(1),
            server.root.path().join("events.jsonl").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&brave, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(
        format!("test-host-{}", std::process::id()),
        profile.join("SingletonLock"),
    )
    .unwrap();
    let opened =
        assert_contract_response(call(open).await, "post", "/api/session/actions", 200).await;
    assert_eq!(
        serde_json::from_slice::<Value>(&opened).unwrap(),
        json!({"ok":true,"action":"open_url","opened":"new_tab","capture_observed":true})
    );
    let arguments = std::fs::read_to_string(&record).unwrap();
    assert!(arguments.contains(&format!("--user-data-dir={}", profile.display())));
    assert!(
        arguments
            .lines()
            .any(|line| line == "https://example.test/")
    );
    // If the relay ever became a browser of its own, it would have no network.
    for isolation in [
        "--proxy-server=http://127.0.0.1:9",
        "--proxy-bypass-list=<-loopback>",
    ] {
        assert!(
            arguments.lines().any(|line| line == isolation),
            "{isolation}"
        );
    }
    // Input never reaches the screen from a test: CI and agent shells lack
    // macOS Accessibility, other platforms have no input path, and a trusted
    // developer shell finds no window for this test process.
    for body in [
        json!({"action":"list_inputs"}),
        json!({"action":"click","x":5,"y":5}),
        json!({"action":"click","role":"checkbox","name":"hCaptcha"}),
        json!({"action":"type","text":"hello"}),
        json!({"action":"press","key":"Enter"}),
        json!({"action":"scroll","dy":200}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/session/actions", 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{body}: {reason}"
        );
    }
    for body in [
        json!({"action":"click"}),
        json!({"action":"click","x":5}),
        json!({"action":"click","role":"AXButton"}),
        json!({"action":"press","key":"F13"}),
        json!({"action":"scroll","dy":0}),
        json!({"action":"type","text":""}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/session/actions", 400).await;
    }
    let end = call(json!({"action":"end","confirm":true})).await;
    let refused = assert_contract_response(end, "post", "/api/session/actions", 409).await;
    assert_eq!(code(refused), "target_unavailable");
    // A relay killed as it launches never reached the browser, so it is
    // launched again; one the browser turned down is not.
    let launches = root.path().join("launches");
    let killed_until = |last: u32| {
        format!(
            "#!/bin/sh\necho x >> '{0}'\n[ \"$(wc -l < '{0}')\" -ge {last} ] || kill -ABRT $$\nexit 0\n",
            launches.display()
        )
    };
    let launched = || std::fs::read_to_string(&launches).map_or(0, |text| text.lines().count());
    for (script, status, count) in [
        (killed_until(3), 200, 3),
        (killed_until(9), 502, 3),
        (
            format!("#!/bin/sh\necho x >> '{}'\nexit 21\n", launches.display()),
            502,
            1,
        ),
    ] {
        let _ = std::fs::remove_file(&launches);
        std::fs::write(&brave, script).unwrap();
        let again = json!({"action":"open_url","url":"https://example.test/again"});
        assert_contract_response(call(again).await, "post", "/api/session/actions", status).await;
        assert_eq!(launched(), count, "status {status}");
    }
    // A relay that has not returned by its deadline is stopped. It may already
    // have handed the URL over, so the outcome is unknown, and the session is
    // left running rather than declared lost.
    std::fs::write(&brave, "#!/bin/sh\nexec sleep 60\n").unwrap();
    let late = json!({"action":"open_url","url":"https://example.test/late"});
    let stuck =
        assert_contract_response(call(late).await, "post", "/api/session/actions", 409).await;
    let stuck = serde_json::from_slice::<Value>(&stuck).unwrap();
    assert_eq!(stuck["code"], "command_outcome_unknown");
    let text = stuck["error"].as_str().unwrap();
    assert!(text.contains("the session is still running"), "{text}");
    assert!(!text.contains("Start a new live session"), "{text}");
    assert_eq!(server.get("/api/health").await.status(), 200);
}

/// The browser tools act only on this backend's own live capture browser,
/// validate every request before anything platform specific runs, and say
/// where in the store an action's evidence starts.
#[cfg(unix)]
#[tokio::test]
async fn browser_tools_drive_only_this_sessions_capture_browser() {
    use std::os::unix::fs::PermissionsExt;
    let code = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap()["code"].clone();
    let reads = [
        "/api/browser/tabs",
        "/api/browser/snapshot",
        "/api/browser/screenshot",
    ];
    let idle = Server::start().await;
    for route in reads {
        let bytes = assert_contract_response(idle.get(route).await, "get", route, 409).await;
        assert_eq!(code(bytes), "idle_backend", "{route}");
    }
    let wait = json!({"action":"wait","until":"network_idle","quiet_ms":100,"timeout_ms":2000});
    let response = idle.action("/api/browser/actions", wait.clone()).await;
    let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
    assert_eq!(code(bytes), "idle_backend");
    // Queries are checked before the backend is asked anything.
    for route in [
        "/api/browser/tabs?index=1",
        "/api/browser/snapshot?offset=3",
        "/api/browser/snapshot?limit=0",
        "/api/browser/snapshot?limit=1001",
        "/api/browser/snapshot?page_text=yes",
        "/api/browser/screenshot?max_width=100",
        "/api/browser/screenshot?format=gif",
        "/api/browser/screenshot?refs=2",
    ] {
        let path = route.split('?').next().unwrap();
        assert_contract_response(idle.get(route).await, "get", path, 400).await;
    }

    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("broker.sock");
    let profile = root.path().join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let record = root.path().join("brave-args");
    let brave = root.path().join("brave.sh");
    // SIGUSR1 ends `sleep` as it ends the real broker, so capture can stop.
    let mut broker_process = Command::new("sleep").arg("60").spawn().unwrap();
    let server = Server::start_with_args(&[
        "--socket".into(),
        socket.display().to_string(),
        "--broker-pid".into(),
        broker_process.id().to_string(),
        "--brave-binary".into(),
        brave.display().to_string(),
        "--brave-profile".into(),
        profile.display().to_string(),
        "--launcher-pid".into(),
        "1".into(),
    ])
    .await;
    let mut broker = FakeBroker::start(server.root.path(), &socket);
    let call = |body: Value| server.action("/api/browser/actions", body);
    // Session actions, unknown fields and unsafe URLs never reach a browser.
    for body in [
        json!({"action":"list_inputs"}),
        json!({"action":"open_url","url":"https://example.test/"}),
        json!({"action":"end","confirm":true}),
        json!({"action":"reset_wasm_sample_budgets"}),
        json!({"action":"click"}),
        json!({"action":"click","ref":"12"}),
        json!({"action":"click","ref":"e0"}),
        json!({"action":"click","ref":"e1","x":1,"y":1}),
        json!({"action":"type","text":"a","ref":"e1","clear":"yes"}),
        json!({"action":"navigate","url":"javascript:alert(1)"}),
        json!({"action":"navigate","url":"chrome://settings"}),
        json!({"action":"navigate","url":"https://user:pw@example.test/"}),
        json!({"action":"new_tab"}),
        json!({"action":"back","steps":2}),
        json!({"action":"switch_tab"}),
        json!({"action":"switch_tab","index":200}),
        json!({"action":"close_tab","index":-1}),
        json!({"action":"answer_dialog"}),
        json!({"action":"answer_dialog","accept":false,"text":"Ada"}),
        json!({"action":"wait","until":"idle"}),
        json!({"action":"wait","timeout_ms":60000}),
    ] {
        let response = call(body.clone()).await;
        assert_contract_response(response, "post", "/api/browser/actions", 400).await;
    }
    assert!(!record.exists(), "no request may reach the browser");
    // No process holds the profile yet.
    for route in reads {
        let bytes = assert_contract_response(server.get(route).await, "get", route, 409).await;
        assert_eq!(code(bytes), "target_unavailable", "{route}");
    }
    let bytes = assert_contract_response(
        call(wait.clone()).await,
        "post",
        "/api/browser/actions",
        409,
    )
    .await;
    assert_eq!(code(bytes), "target_unavailable");

    // A stand-in capture browser, as in the session action test: it records
    // how it was invoked and a native record lands in the store.
    std::fs::write(
        &brave,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nprintf '%s\\n' '{}' >> '{}'\n",
            record.display(),
            metadata_event(1),
            server.root.path().join("events.jsonl").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&brave, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(
        format!("test-host-{}", std::process::id()),
        profile.join("SingletonLock"),
    )
    .unwrap();
    // A wait reads only the store, so it runs anywhere.
    let settled = assert_contract_response(
        call(wait.clone()).await,
        "post",
        "/api/browser/actions",
        200,
    )
    .await;
    let settled = serde_json::from_slice::<Value>(&settled).unwrap();
    assert_eq!(settled["settled"], true);
    assert_eq!(settled["network_records"], 0);
    assert_eq!(settled["events_after"], "0");
    // A wait that cannot settle answers at timeout_ms, its last poll
    // included, so a client never times out first.
    let short = json!({"action":"wait","quiet_ms":10000,"timeout_ms":400});
    let unsettled =
        assert_contract_response(call(short).await, "post", "/api/browser/actions", 200).await;
    let unsettled = serde_json::from_slice::<Value>(&unsettled).unwrap();
    assert_eq!(unsettled["settled"], false);
    let waited = unsettled["waited_ms"].as_u64().unwrap();
    assert!((400..1400).contains(&waited), "{unsettled}");
    let longest = json!({"action":"wait","timeout_ms":20001});
    assert_contract_response(call(longest).await, "post", "/api/browser/actions", 400).await;
    // new_tab is the open_url relay, and events_after finds what was stored after it.
    let opened = call(json!({"action":"new_tab","url":"https://example.test/a"})).await;
    let opened = assert_contract_response(opened, "post", "/api/browser/actions", 200).await;
    let opened = serde_json::from_slice::<Value>(&opened).unwrap();
    assert_eq!(opened["capture_observed"], true);
    assert!(
        std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .any(|line| line == "https://example.test/a")
    );
    let after = opened["events_after"].as_str().unwrap();
    let caused: Value = server
        .get(&format!("/api/events?after={after}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(caused["events"].as_array().unwrap().len(), 1, "{caused}");
    // A ref names an element of the latest snapshot and there is none, so
    // the answer is a new snapshot, before any Accessibility check. Other
    // platforms have no browser control at all.
    std::fs::remove_file(&record).unwrap();
    let no_snapshot = if cfg!(target_os = "macos") {
        "state_conflict"
    } else {
        "dependency_unavailable"
    };
    for body in [
        json!({"action":"click","ref":"e1"}),
        json!({"action":"type","text":"hello","ref":"e2","clear":true,"submit":true}),
        json!({"action":"scroll","ref":"e3"}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        assert_eq!(code(bytes), no_snapshot, "{body}");
    }
    // Everything else needs Accessibility (and the screenshot Screen
    // Recording), which a test process never has, or a window this test
    // process does not own. navigate checks them before it opens anything.
    for body in [
        json!({"action":"navigate","url":"https://example.test/b"}),
        json!({"action":"press","key":"Enter"}),
        json!({"action":"back"}),
        json!({"action":"reload"}),
        json!({"action":"switch_tab","index":0}),
        json!({"action":"close_tab"}),
        json!({"action":"answer_dialog","accept":true}),
        json!({"action":"wait","until":"load","timeout_ms":500}),
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{body}: {reason}"
        );
    }
    assert!(!record.exists(), "a refused navigate opens nothing");
    for route in reads {
        let bytes = assert_contract_response(server.get(route).await, "get", route, 409).await;
        let reason = code(bytes);
        assert!(
            reason == "dependency_unavailable" || reason == "target_unavailable",
            "{route}: {reason}"
        );
    }
    // With capture stopped, driving the browser would leave no evidence, so
    // nothing reaches it, not even the relay that needs no Accessibility.
    let exited = std::thread::spawn(move || {
        broker_process.wait().unwrap();
        broker.exit();
    });
    capture_action(&server, json!({"action":"stop"}), 200).await;
    exited.join().unwrap();
    for body in [
        json!({"action":"new_tab","url":"https://example.test/stopped"}),
        json!({"action":"navigate","url":"https://example.test/stopped"}),
        json!({"action":"click","ref":"e1"}),
        wait,
    ] {
        let response = call(body.clone()).await;
        let bytes = assert_contract_response(response, "post", "/api/browser/actions", 409).await;
        assert_eq!(code(bytes), "native_capture_unavailable", "{body}");
    }
    assert!(!record.exists(), "a refused new_tab relays nothing");
}
