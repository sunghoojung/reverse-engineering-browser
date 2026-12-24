//! Agent sessions: driving the capture browser, starting and ending a
//! live session, and the connection an ended session returns to.
use crate::support::agent::AgentFixture;
use crate::support::{Mcp, repo_path, tool_names, tool_text};
use serde_json::{Value, json};
use std::{
    process::Command,
    time::{Duration, Instant},
};

/// Browser use end to end on a session this connection started: the
/// browser tools are listed at full, page text is never a model parameter,
/// an action reports where its evidence starts and get_events reads what
/// was stored after it, and what needs Accessibility or Screen Recording is
/// refused by name rather than half done.
#[cfg(unix)]
#[test]
fn an_agent_drives_its_browser_and_reads_what_each_action_caused() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["result"]["tools"].as_array().unwrap();
    let tool = |name: &str| {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is listed at full"))
    };
    for name in [
        "get_browser_tabs",
        "get_browser_snapshot",
        "get_browser_screenshot",
        "browser_action",
    ] {
        assert_eq!(tool(name)["annotations"]["readOnlyHint"], false, "{name}");
    }
    let snapshot = &tool("get_browser_snapshot")["inputSchema"]["properties"];
    assert!(snapshot.get("page_text").is_none() && snapshot.get("limit").is_some());
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let opened = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "new_tab", "url": "https://example.test/next"
        }}}),
    );
    assert_eq!(opened["result"]["isError"], false, "{}", tool_text(&opened));
    let opened = &opened["result"]["structuredContent"];
    assert_eq!(opened["capture_observed"], true);
    let after = opened["events_after"].as_str().unwrap();
    let caused = mcp.request(
        "tools/call",
        json!({"name": "get_events", "arguments": {"after": after}}),
    );
    assert_eq!(caused["result"]["isError"], false, "{}", tool_text(&caused));
    assert_eq!(
        caused["result"]["structuredContent"]["events"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "the new tab's one stored record"
    );
    let waited = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "wait", "quiet_ms": 100, "timeout_ms": 3000
        }}}),
    );
    assert_eq!(waited["result"]["isError"], false, "{}", tool_text(&waited));
    assert_eq!(waited["result"]["structuredContent"]["settled"], true);
    // No snapshot was taken, so a ref is stale before any Accessibility
    // check: the model is told to snapshot again, not to restart.
    let stale = mcp.request(
        "tools/call",
        json!({"name": "browser_action", "arguments": {"body": {"action": "click", "ref": "e1"}}}),
    );
    assert_eq!(stale["result"]["isError"], true);
    let expected = if cfg!(target_os = "macos") {
        "state_conflict"
    } else {
        "dependency_unavailable"
    };
    let text = tool_text(&stale);
    assert!(text.contains(expected), "{text}");
    assert!(!text.contains("target_unavailable"), "{text}");
    // A test process has neither Accessibility nor Screen Recording, so
    // these are refused with a reason a model can act on.
    for call in [
        json!({"name": "get_browser_tabs"}),
        json!({"name": "get_browser_snapshot"}),
        json!({"name": "get_browser_screenshot", "arguments": {"refs": "1"}}),
        json!({"name": "browser_action", "arguments": {"body": {
            "action": "navigate", "url": "https://example.test/other"
        }}}),
    ] {
        let refused = mcp.request("tools/call", call.clone());
        assert_eq!(refused["result"]["isError"], true, "{call}");
        let text = tool_text(&refused);
        assert!(
            text.contains("dependency_unavailable") || text.contains("target_unavailable"),
            "{call}: {text}"
        );
    }
    let arguments = std::fs::read_to_string(&fixture.record).unwrap();
    assert!(
        !arguments.contains("https://example.test/other"),
        "a refused navigate opens nothing"
    );
    let end = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(end["result"]["isError"], false, "{}", tool_text(&end));
    fixture.wait_ended("4242");
}

/// A start that answered before the browser held its profile made every agent's
/// first page a refusal.
#[cfg(unix)]
#[test]
fn a_page_opens_right_after_the_start_of_a_slow_browser() {
    let fixture = AgentFixture::new();
    std::fs::write(fixture.home().join("browser-is-slow"), b"").unwrap();
    let mut mcp = fixture.mcp();
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let opened = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {
            "action": "open_url", "url": "https://example.test/first"
        }}}),
    );
    assert_eq!(opened["result"]["isError"], false, "{}", tool_text(&opened));
    let end = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(end["result"]["isError"], false, "{}", tool_text(&end));
    fixture.wait_ended("4242");
}

/// The agent path end to end: an unbound connection starts a session with
/// named options, is moved to that exact backend, opens a URL in its capture
/// browser, ends it, and is unbound again.
#[cfg(unix)]
#[test]
fn an_agent_starts_drives_and_ends_its_own_live_session() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let listed = mcp.request("tools/list", json!({}));
    let names = tool_names(&listed);
    assert!(names.iter().any(|name| name == "start_live_session"));
    assert!(names.iter().any(|name| name == "session_action"));
    let start = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "start_live_session")
        .unwrap();
    assert_eq!(start["annotations"]["openWorldHint"], true);
    assert_eq!(start["inputSchema"]["additionalProperties"], false);
    // Sensitive capture is offered, and on by default as in the app.
    for option in ["canvas_images", "request_content", "js_invocation_digests"] {
        assert!(start["inputSchema"]["properties"].get(option).is_some());
    }
    for option in [
        "browser_internal",
        "extension_traffic",
        "fresh_profile",
        "promise_stacks",
    ] {
        assert_eq!(start["inputSchema"]["properties"][option]["default"], false);
    }

    let unbound = mcp.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(unbound["result"]["isError"], true);
    assert!(tool_text(&unbound).contains("No live session is bound"));

    let refused = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {
            "guest_adapter": "/tmp/recipe.json", "wasm_dispatch": false
        }}),
    );
    assert_eq!(refused["result"]["isError"], true);
    assert!(tool_text(&refused).contains("requires wasm_dispatch"));
    let sessions = &fixture.sessions;
    assert!(!sessions.exists() || std::fs::read_dir(sessions).unwrap().next().is_none());

    // Only a url: every capture switch takes the app's default.
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {
            "url": "https://example.test/page", "timeout_seconds": 30
        }}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let session = &started["result"]["structuredContent"];
    assert_eq!(session["session_id"], "4242");
    // This stand-in launcher does not say how many sites it left out, which
    // the answer gives as null and never as 0.
    assert_eq!(
        session.get("js_dispatch_sites_left_out"),
        Some(&Value::Null)
    );
    assert_eq!(session["url_opened"], true);
    assert_eq!(session["capture_observed"], true);
    assert_eq!(session["canonical_endpoint"], false);
    for (option, value) in [
        ("wasm_dispatch", json!(true)),
        ("wasm_call_indirect", json!(true)),
        ("quiet", json!(true)),
        ("request_content", json!(true)),
        ("canvas_images", json!(true)),
        ("request_stacks", json!(true)),
        ("document_start", json!(true)),
        ("js_invocation_digests", json!(false)),
        ("browser_internal", json!(false)),
        ("extension_traffic", json!(false)),
        ("fresh_profile", json!(false)),
        ("promise_stacks", json!(false)),
        ("native_debugger", json!(false)),
        ("complete_recording", json!(false)),
        ("light_recording", json!(false)),
        ("wasm_every_record", json!(false)),
        ("confirm_sensitive_capture", json!(true)),
    ] {
        assert_eq!(session["options"][option], value, "{option}");
    }
    assert!(
        session["options"].get("duration_seconds").is_none(),
        "the session runs until it is ended"
    );
    // The evidence folder is named, without the user's home folder.
    assert_eq!(session["session_dir"], "~/sessions/4242");
    for local in ["endpoint_file", "log_file"] {
        assert!(session.get(local).is_none(), "{local}");
    }
    assert!(!tool_text(&started).contains(fixture.root.path().to_str().unwrap()));
    let profile = fixture.session("4242").join("profile");
    let arguments = std::fs::read_to_string(&fixture.record).unwrap();
    assert!(arguments.contains(&format!("--user-data-dir={}", profile.display())));
    assert!(
        arguments
            .lines()
            .any(|line| line == "https://example.test/page")
    );
    // The app's defaults, and nothing inherited: not the shell's invocation
    // sites, digests, duration, profile or browser-internal capture.
    // The default request stacks are dropped by a Brave without the flag,
    // and the shell's Promise stacks switch is replaced by the option's off.
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("options")).unwrap(),
        "1 4095 0 1 1 unset 0\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("stacks")).unwrap(),
        "1 1 0\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("session")).unwrap(),
        format!(
            "{} 0 unset 1 1 0 0 0\n",
            fixture.agent_sessions().join("research-profiles").display()
        ),
        "the agent sessions' own profile, no time limit, and no pausing debugger from the shell"
    );
    // Nor may it read or change the app's saved invocation sites.
    let store = std::fs::read_to_string(fixture.session("4242").join("site-store")).unwrap();
    assert_eq!(
        store,
        format!(
            "unset {}\n",
            fixture
                .agent_sessions()
                .join("js-invocation-sites-v1.json")
                .display()
        )
    );

    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(context["result"]["isError"], false);
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(context["instance_id"], session["instance_id"]);
    assert_eq!(context["live_admission"], "ready");
    assert_eq!(context["capture_options"]["request_content"], true);
    assert_eq!(context["capture_options"]["request_stacks"], true);
    assert_eq!(context["capture_options"]["document_start"], "permitted");
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"not_armed","live":false,"count":0,"digests":false})
    );
    let summary = mcp.request("tools/call", json!({"name": "get_session_summary"}));
    assert_eq!(summary["result"]["isError"], false);

    let bad = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "open_url", "url": "ftp://example.test/"}}}),
    );
    assert_eq!(bad["result"]["isError"], true);
    // Starting again replaces the session this connection started.
    let again = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}}),
    );
    assert_eq!(again["result"]["isError"], false, "{}", tool_text(&again));
    assert_eq!(again["result"]["structuredContent"]["session_id"], "4243");
    assert_eq!(
        again["result"]["structuredContent"]["capture_observed"],
        Value::Null
    );
    fixture.wait_ended("4242");
    // When the broker stops on its own it removes its socket and exits. Under
    // --require-live other tools are then refused, but ending must still work.
    std::fs::remove_file(&fixture.socket).unwrap();
    let broker = std::fs::read_to_string(fixture.session("4243").join("broker.pid")).unwrap();
    assert!(
        Command::new("kill")
            .arg(broker.trim())
            .status()
            .unwrap()
            .success()
    );
    {
        use std::os::fd::AsRawFd;
        let guard =
            std::fs::File::open(fixture.session("4243").join("events.jsonl.reb-lock-v1")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 {
            assert!(Instant::now() < deadline, "stand-in broker kept its lock");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let expired = mcp.request("tools/call", json!({"name": "get_events"}));
    assert_eq!(expired["result"]["isError"], true);
    let ended = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    fixture.wait_ended("4243");
    let next = ended["result"]["structuredContent"]["mcp_next"]
        .as_str()
        .unwrap();
    for part in [
        "session_id 4243",
        "session_action end stopped it",
        "~/sessions/4243",
        "goes on reading that",
        "start_live_session",
    ] {
        assert!(next.contains(part), "{part}: {next}");
    }
    assert!(tool_text(&ended).contains("goes on reading that"));
}

/// What a session stored is still read over the connection that started it: by a
/// backend of its own over the same files, which drives nothing, and which goes
/// when the connection leaves the session or ends.
#[cfg(unix)]
#[test]
fn an_ended_session_is_still_read_by_the_connection_that_started_it() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let call = |mcp: &mut Mcp, name: &str, arguments: Value| {
        mcp.request("tools/call", json!({"name": name, "arguments": arguments}))["result"].clone()
    };
    let end = json!({"body": {"action": "end", "confirm": true}});
    let started = call(
        &mut mcp,
        "start_live_session",
        json!({"url": "https://example.test/page", "light_recording": true}),
    );
    assert_eq!(started["isError"], false, "{started}");
    assert_eq!(
        call(&mut mcp, "session_action", end.clone())["isError"],
        false
    );
    let events = call(&mut mcp, "get_events", json!({}));
    assert_eq!(events["isError"], false, "{events}");
    assert_eq!(
        events["structuredContent"]["events"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "the record of the page the session opened"
    );
    let context = call(&mut mcp, "get_session_context", json!({}))["structuredContent"].clone();
    assert_ne!(
        context["instance_id"],
        started["structuredContent"]["instance_id"]
    );
    assert_eq!(context["capture_mode"], "idle", "{context}");
    // The guest VMs of its recording are asked for the same way. This session has
    // no recording folder, which the answer says.
    let states = call(&mut mcp, "get_vm_states", json!({}));
    assert_eq!(states["isError"], false, "{states}");
    // It drives nothing, and is not started again for being asked.
    for (tool, body) in [
        ("browser_action", json!({"action": "reload"})),
        (
            "session_action",
            json!({"action": "open_url", "url": "https://example.test/"}),
        ),
    ] {
        let refused = call(&mut mcp, tool, json!({"body": body}));
        assert_eq!(refused["isError"], true, "{refused}");
        let text = refused["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(&format!("{tool} acts on a running session"))
                && text.contains("session 4242 is over"),
            "{text}"
        );
    }
    // A backend that is lost is opened again: the files are still there.
    let endpoint = |context: &Value| context["endpoint"].as_str().unwrap().to_owned();
    let first = endpoint(&context);
    let stored = std::fs::read_dir(fixture.agent_sessions())
        .unwrap()
        .map(|entry| entry.unwrap().path().join("stored.endpoint"))
        .find(|path| path.exists())
        .unwrap();
    std::fs::remove_file(&stored).unwrap();
    let again = call(&mut mcp, "get_session_context", json!({}))["structuredContent"].clone();
    assert_ne!(endpoint(&again), first);
    let gone = |url: &str| {
        let address = url.trim_start_matches("http://").to_owned();
        let deadline = Instant::now() + Duration::from_secs(20);
        while std::net::TcpStream::connect(&address).is_ok() {
            assert!(Instant::now() < deadline, "{url} still answers");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    gone(&first);
    // Ending it once more leaves it, and this connection has none to go back to.
    let left = call(&mut mcp, "session_action", end);
    assert_eq!(left["isError"], false, "{left}");
    assert!(
        left["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("no longer reads session 4242")
    );
    gone(&endpoint(&again));
    let nothing = call(&mut mcp, "get_events", json!({}));
    assert_eq!(nothing["isError"], true);
    assert!(
        nothing["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("call start_live_session")
    );
    // One that is open when the connection goes, goes with it.
    let started = call(&mut mcp, "start_live_session", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    fixture.close_browser("4243");
    fixture.wait_ended("4243");
    assert_eq!(call(&mut mcp, "get_events", json!({}))["isError"], true);
    let context = call(&mut mcp, "get_session_context", json!({}));
    let last = endpoint(&context["structuredContent"]);
    drop(mcp);
    gone(&last);
}

/// A capture browser closed by hand ends the session and never the
/// connection: the next call says what happened and where the evidence is,
/// and the same connection starts another session.
#[cfg(unix)]
#[test]
fn a_browser_closed_by_hand_leaves_a_connection_that_can_start_again() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let start = json!({"name": "start_live_session", "arguments": {"timeout_seconds": 30}});
    let events = json!({"name": "get_events"});
    let says_closed = |answer: &Value, id: &str| {
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let text = tool_text(answer);
        for part in [
            &format!("session_id {id}"),
            "its capture browser was closed",
            &format!("kept in ~/sessions/{id}"),
            "start_live_session for a new session",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!text.contains("Reconnect"), "{text}");
    };
    let started = mcp.request("tools/call", start.clone());
    assert_eq!(started["result"]["isError"], false, "{started}");
    fixture.close_browser("4242");
    fixture.wait_ended("4242");
    // Once, and then the connection reads what was recorded.
    says_closed(&mcp.request("tools/call", events.clone()), "4242");
    let read = mcp.request("tools/call", events.clone());
    assert_eq!(read["result"]["isError"], false, "{read}");
    // The tools are still listed, and so is the next step.
    let listed = mcp.request("tools/list", json!({}));
    assert!(tool_names(&listed).contains(&"start_live_session".to_owned()));
    let again = mcp.request("tools/call", start.clone());
    assert_eq!(again["result"]["isError"], false, "{again}");
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(
        context["result"]["structuredContent"]["instance_id"],
        again["result"]["structuredContent"]["instance_id"]
    );
    // A session that breaks off while a call is under way: that call says it.
    let cut = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            fixture.kill_backend("4243");
        });
        mcp.request(
            "tools/call",
            json!({"name": "wait_for_events", "arguments": {
                "category": "vm", "timeout_ms": 10000
            }}),
        )
    });
    assert_eq!(cut["result"]["isError"], true, "{cut}");
    let text = tool_text(&cut);
    assert!(
        text.contains("session_id 4243")
            && text.contains("stopped from outside this connection")
            && text.contains("kept in ~/sessions/4243"),
        "{text}"
    );
    let read = mcp.request("tools/call", events);
    assert_eq!(read["result"]["isError"], false, "{read}");
    assert_eq!(mcp.request("tools/call", start)["result"]["isError"], false);
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    assert_eq!(mcp.request("tools/call", end)["result"]["isError"], false);
    fixture.wait_ended("4244");
    // The words the cause is read from are the real launcher's.
    let cleanup = std::fs::read_to_string(repo_path("scripts/live-session/cleanup.sh")).unwrap();
    assert!(
        cleanup.contains("Live session cleanup started: browser=${brave_pid:-none} "),
        "the launcher names the browser it stops first"
    );
}

/// A start ends the session before it, so one that fails leaves the connection on
/// what that session stored. Calls that come together open it once.
#[cfg(unix)]
#[test]
fn a_start_that_fails_leaves_the_ended_session_to_read() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let started = mcp.begin_tool("start_live_session", json!({}));
    assert_eq!(mcp.answer(started)["result"]["isError"], false);
    std::fs::write(fixture.home().join("browser-is-missing"), "").unwrap();
    let failed = mcp.begin_tool("start_live_session", json!({}));
    let failed = mcp.answer(failed);
    assert_eq!(failed["result"]["isError"], true);
    let text = tool_text(&failed);
    for part in [
        "no browser is here",
        "4242, was ended before that",
        "goes on reading that",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let calls = [(); 4].map(|()| mcp.begin_tool("get_session_context", json!({})));
    let read = calls.map(|call| mcp.answer(call)["result"]["structuredContent"].clone());
    assert_eq!(read[0]["capture_mode"], "idle", "{}", read[0]);
    for other in &read[1..] {
        assert_eq!(other["instance_id"], read[0]["instance_id"]);
    }
}

/// The launcher goes on after its backend to close and check a recording. Calls that
/// come together in that time wait for it together, and not one after the other.
#[cfg(unix)]
#[test]
fn calls_sent_while_a_recording_is_stored_wait_together() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let started = mcp.begin_tool("start_live_session", json!({}));
    assert_eq!(mcp.answer(started)["result"]["isError"], false);
    let slow = fixture.home().join("storing-is-slow");
    std::fs::write(&slow, "").unwrap();
    let end = json!({"body": {"action": "end", "confirm": true}});
    let ended = mcp.begin_tool("session_action", end);
    assert_eq!(mcp.answer(ended)["result"]["isError"], false);
    let sent = Instant::now();
    let calls = [(); 3].map(|()| mcp.begin_tool("get_session_context", json!({})));
    // They come together, and in any order.
    for call in calls.into_iter().rev() {
        let answer = mcp.answer(call);
        let text = tool_text(&answer);
        assert!(
            text.contains("still ending") && text.contains("Send the same call again"),
            "{text}"
        );
    }
    // Each waits for 20 seconds.
    let took = sent.elapsed();
    assert!(took < Duration::from_secs(35), "{took:?}");
    std::fs::remove_file(slow).unwrap();
    let read = mcp.begin_tool("get_session_context", json!({}));
    assert_eq!(
        mcp.answer(read)["result"]["structuredContent"]["capture_mode"],
        "idle"
    );
}

/// A session that ends under a connection which only looks at it still ends
/// that connection, and one that has its own to go back to goes back.
#[cfg(unix)]
#[test]
fn only_a_session_started_here_can_end_without_its_connection() {
    let fixture = AgentFixture::new();
    let mut researcher = fixture.mcp_with(&["--permission", "full"]);
    let start = json!({"name": "start_live_session", "arguments": {}});
    let first = researcher.request("tools/call", start.clone());
    let home = first["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap()
        .to_owned();
    let file = fixture.session("4242").join("research-ui.endpoint");
    let mut agent = fixture.mcp_with(&[
        "--endpoint-file",
        file.to_str().unwrap(),
        "--permission",
        "full",
    ]);
    assert_eq!(
        agent.request("tools/call", start)["result"]["isError"],
        false
    );
    fixture.close_browser("4243");
    fixture.wait_ended("4243");
    let context = json!({"name": "get_session_context"});
    let lost = agent.request("tools/call", context.clone());
    assert_eq!(lost["result"]["isError"], true);
    let text = tool_text(&lost);
    assert!(
        text.contains("its capture browser was closed")
            && text.contains("back on the session it was opened with"),
        "{text}"
    );
    assert_eq!(
        agent.request("tools/call", context.clone())["result"]["structuredContent"]["endpoint"],
        home.trim_end_matches('/')
    );
    // The session it was opened on is not this connection's to replace.
    fixture.close_browser("4242");
    fixture.wait_ended("4242");
    let gone = agent.request("tools/call", context);
    assert_eq!(gone["result"]["isError"], true, "{gone}");
    assert_eq!(agent.exit_code(), Some(3));
}

/// A connection opened on a session that starts and ends its own session goes
/// back to the one it was opened on, and still cannot end that one.
#[cfg(unix)]
#[test]
fn ending_its_own_session_returns_a_connection_to_where_it_started() {
    let fixture = AgentFixture::new();
    let mut researcher = fixture.mcp();
    let first = researcher.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {}}),
    );
    let home = first["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut agent = fixture.mcp_with(&["--base-url", &home, "--permission", "full"]);
    let started = agent.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {}}),
    );
    let own = started["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(own, home);
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    assert_eq!(
        agent.request("tools/call", end.clone())["result"]["isError"],
        false
    );
    let context = agent.request("tools/call", json!({"name": "get_session_context"}));
    assert_eq!(
        context["result"]["structuredContent"]["endpoint"],
        home.trim_end_matches('/')
    );
    let refused = agent.request("tools/call", end.clone());
    assert!(tool_text(&refused).contains("acts only on a session this connection started"));
    // One that has a recording is stayed on, since it is read only after the end.
    // Ending it once more goes back.
    let recorded = agent.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"light_recording": true}}),
    );
    assert_eq!(recorded["result"]["isError"], false, "{recorded}");
    let ended = agent.request("tools/call", end.clone());
    let next = ended["result"]["structuredContent"]["mcp_next"].as_str();
    assert!(next.unwrap().contains("it holds a recording"), "{ended}");
    let at = |agent: &mut Mcp| {
        let context = agent.request("tools/call", json!({"name": "get_session_context"}));
        context["result"]["structuredContent"]["endpoint"].clone()
    };
    assert_ne!(at(&mut agent), home.trim_end_matches('/'));
    let left = agent.request("tools/call", end.clone());
    assert!(
        tool_text(&left).contains("back on the session it was opened with"),
        "{left}"
    );
    assert_eq!(at(&mut agent), home.trim_end_matches('/'));
    assert_eq!(
        researcher.request("tools/call", end)["result"]["isError"],
        false
    );
}

/// Ending twice is no error, and the second answer says the first is still
/// at work rather than that it ended something.
#[cfg(unix)]
#[tokio::test]
async fn a_second_end_says_the_session_is_already_ending() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {}}),
    );
    let endpoint = started["result"]["structuredContent"]["endpoint"]
        .as_str()
        .unwrap();
    let url = format!("{}/api/session/actions", endpoint.trim_end_matches('/'));
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut answers = Vec::new();
    for _ in 0..2 {
        let response = client
            .post(&url)
            .json(&json!({"action": "end", "confirm": true}))
            .send()
            .await
            .unwrap();
        answers.push(response.json::<Value>().await.unwrap());
    }
    assert_eq!(
        answers,
        [
            json!({"ok": true, "action": "end", "ending": true}),
            json!({"ok": true, "action": "end", "ending": true, "already_ending": true}),
        ]
    );
    fixture.wait_ended("4242");
}
