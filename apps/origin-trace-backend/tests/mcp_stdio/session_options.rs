//! Session start options: named, never inherited, gated by their flags
//! and by the permission level.
use crate::support::agent::AgentFixture;
use crate::support::{Mcp, Server, tool_names, tool_text};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

/// shields_lists names one folder under the researcher's own, which is what the
/// launcher is given instead of anything the environment holds. A link there is
/// not followed out of it.
#[cfg(unix)]
#[test]
fn shields_lists_name_a_prepared_folder() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let root = fixture.home().join(".config/origin-trace/shields-lists");
    std::fs::create_dir_all(root.join("mine")).unwrap();
    std::os::unix::fs::symlink(fixture.root.path(), root.join("linked")).unwrap();
    let mut call = |arguments: Value| {
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    let refused = call(json!({"shields_lists": "linked"}));
    assert!(tool_text(&refused).contains("linked is not a folder"));
    let refused = call(json!({"shields_lists": "mine", "localhost_only": true}));
    assert!(tool_text(&refused).contains("localhost_only takes no filter lists"));
    let started = call(json!({"shields_lists": "mine", "timeout_seconds": 30}));
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    assert_eq!(
        started["result"]["structuredContent"]["options"]["shields_lists"],
        "mine"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("lists")).unwrap(),
        format!("{}\n", root.join("mine").display())
    );
}

/// Request content, document-start permission, invocation sites and value
/// digests reach an agent session exactly as its start names them, false
/// included, and each is shown in the result, the launch log and the session
/// context. The caller's environment sets all of them and still changes
/// nothing.
#[cfg(unix)]
#[test]
fn agent_session_options_are_named_never_inherited() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let site = |offset: u32| {
        format!(
            r#"{{"anchor_offset":{offset},"artifact_id":"12","artifact_sha256":"{a}","byte_offset":{offset},"shape":"function-entry","source_length":456,"source_sha256":"{b}"}}"#,
            a = "a".repeat(64),
            b = "b".repeat(64)
        )
    };
    let site_file = |offsets: &[u32]| {
        format!(
            r#"{{"sites":[{}],"version":1}}"#,
            offsets
                .iter()
                .map(|o| site(*o))
                .collect::<Vec<_>>()
                .join(",")
        )
    };
    let agent_file = fixture.root.path().join("agent-sites.json");
    std::fs::write(&agent_file, site_file(&[120])).unwrap();
    let call = |mcp: &mut Mcp, arguments: Value| {
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    // Refusals send nothing and start nothing.
    for (arguments, needle) in [
        (
            json!({"js_invocation_digests": true}),
            "requires js_invocation_sites or js_invocation_saved_sites",
        ),
        (
            json!({"js_invocation_saved_sites": true, "js_invocation_sites": agent_file}),
            "not both",
        ),
        (json!({"js_invocation_sites": "sites.json"}), "absolute"),
        (
            json!({"request_content": true, "confirm_sensitive_capture": true, "category_mask": 1024}),
            "Network and Artifact",
        ),
        // The removed content budgets and media choice are unknown options.
        (
            json!({"request_content": true, "confirm_sensitive_capture": true,
                "request_content_budget_mib": 64}),
            "Unknown argument: request_content_budget_mib",
        ),
        (
            json!({"request_content": true, "confirm_sensitive_capture": true,
                "response_media": true}),
            "Unknown argument: response_media",
        ),
        (json!({"duration_seconds": 59}), "duration_seconds"),
        // A name under the researcher's folder, never a path of the agent's.
        (
            json!({"shields_lists": "/tmp/lists"}),
            "shields_lists must be",
        ),
        (json!({"shields_lists": ".."}), "shields_lists must be"),
        (json!({"shields_lists": "a/b"}), "shields_lists must be"),
        (
            json!({"shields_lists": "absent"}),
            "shields-lists/absent is not a folder",
        ),
        (
            json!({"request_stacks": true, "category_mask": 256}),
            "request_stacks needs Network and Artifact",
        ),
    ] {
        let refused = call(&mut mcp, arguments.clone());
        assert_eq!(refused["result"]["isError"], true, "{arguments}");
        assert!(
            tool_text(&refused).contains(needle),
            "{arguments}: {}",
            tool_text(&refused)
        );
    }
    let garbage = fixture.root.path().join("garbage.json");
    std::fs::write(&garbage, "{}").unwrap();
    let refused = call(&mut mcp, json!({"js_invocation_sites": garbage}));
    assert!(tool_text(&refused).contains("not a native-js-invocation-sites-v1 file"));
    let kept = std::fs::read_dir(&fixture.sessions).unwrap();
    let kept = kept.map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    assert_eq!(kept, [fixture.agent_sessions()], "no session was started");

    let launch_logs = || {
        let mut logs = std::fs::read_dir(fixture.agent_sessions())
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path().join("launch.log");
                path.is_file().then_some(path)
            })
            .collect::<Vec<_>>();
        logs.sort_by_key(|path| std::fs::metadata(path).unwrap().modified().unwrap());
        logs
    };

    // Document-start permission, request content and a site file the agent
    // wrote, armed from a private copy. Named false turns a default off.
    let started = call(
        &mut mcp,
        json!({"document_start": true, "request_content": true,
            "request_stacks": true, "promise_stacks": true,
            "js_invocation_sites": agent_file, "js_invocation_digests": false,
            "canvas_images": false, "wasm_dispatch": false, "duration_seconds": 7200,
            "fresh_profile": true, "browser_internal": true, "native_debugger": true,
            "timeout_seconds": 30}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    let result = &started["result"]["structuredContent"];
    assert_eq!(result["session_id"], "4242");
    assert_eq!(result["js_invocation_sites_armed"], 1);
    for (option, value) in [
        ("document_start", json!(true)),
        ("request_content", json!(true)),
        ("request_stacks", json!(true)),
        ("promise_stacks", json!(true)),
        ("js_invocation_saved_sites", json!(false)),
        ("js_invocation_digests", json!(false)),
        ("canvas_images", json!(false)),
        ("duration_seconds", json!(7200)),
        ("fresh_profile", json!(true)),
        ("browser_internal", json!(true)),
        ("extension_traffic", json!(false)),
        ("native_debugger", json!(true)),
    ] {
        assert_eq!(result["options"][option], value, "{option}");
    }
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("session")).unwrap(),
        format!(
            "{} 1 7200 1 0 1 0 1\n",
            fixture.agent_sessions().join("research-profiles").display()
        )
    );
    let options = std::fs::read_to_string(fixture.session("4242").join("options")).unwrap();
    let fields = options.split_whitespace().collect::<Vec<_>>();
    assert_eq!(fields[..5], ["0", "4095", "0", "1", "1"]);
    assert_eq!(fields[6], "0");
    let copy = std::path::Path::new(fields[5]);
    assert_ne!(copy, agent_file.as_path());
    assert!(
        copy.starts_with(fixture.agent_sessions()),
        "{}",
        copy.display()
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("sites")).unwrap(),
        site_file(&[120])
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("stacks")).unwrap(),
        "1 0 1\n",
        "named stacks are strict"
    );
    let log = std::fs::read_to_string(launch_logs().last().unwrap()).unwrap();
    let first = log.lines().next().unwrap();
    let named: Value =
        serde_json::from_str(first.strip_prefix("Agent session options: ").unwrap()).unwrap();
    assert_eq!(named["document_start"], true);
    assert_eq!(named["request_content"], true);
    assert_eq!(named["js_invocation_site_count"], 1);
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"],
        json!({"source":"launcher","request_content":true,
            "canvas_images":false,"request_stacks":true,"document_start":"permitted",
            "js_invocation":{"state":"armed","live":false,"count":1,"digests":false},
            "wasm_sampling":null,"native_debugger":false,"complete_recording":false,"light_recording":false,
            "shields_lists":{"state":"unknown","default_list_version":null,
                "default_list_sha256":null,"components":0,
                "custom_filters":null,"subscribed_lists":null}})
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("lists")).unwrap(),
        "unset\n",
        "filter lists in the caller's environment reach no agent session"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("live")).unwrap(),
        "unset\n",
        "a named file is armed as it is"
    );

    // The agent sessions' own saved set, written as js_invocation_site_action
    // writes it, arms with digests. The app's set is never read.
    std::fs::write(
        fixture.agent_sessions().join("js-invocation-sites-v1.json"),
        site_file(&[120, 200]),
    )
    .unwrap();
    std::fs::write(
        fixture.root.path().join("app-sites.json"),
        site_file(&[300]),
    )
    .unwrap();
    let saved = call(
        &mut mcp,
        json!({"js_invocation_saved_sites": true, "js_invocation_digests": true,
            "request_content": false, "document_start": false, "request_stacks": false,
            "wasm_dispatch": false, "timeout_seconds": 30}),
    );
    assert_eq!(saved["result"]["isError"], false, "{}", tool_text(&saved));
    assert_eq!(saved["result"]["structuredContent"]["session_id"], "4243");
    assert_eq!(
        saved["result"]["structuredContent"]["js_invocation_sites_armed"],
        2
    );
    fixture.wait_ended("4242");
    let options = std::fs::read_to_string(fixture.session("4243").join("options")).unwrap();
    let fields = options.split_whitespace().collect::<Vec<_>>();
    assert_eq!(fields[..5], ["0", "4095", "0", "0", "0"]);
    assert_eq!(fields[6], "1");
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("sites")).unwrap(),
        site_file(&[120, 200])
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":2,"digests":true})
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("live")).unwrap(),
        "1\n"
    );
    // The session follows the agent's set: a removed site disarms its slot
    // in the session's copy, and the browser rereads it at the generation.
    let removed = mcp.request(
        "tools/call",
        json!({"name": "js_invocation_site_action", "arguments": {"body":
            {"action": "remove", "source_sha256": "b".repeat(64), "anchor_offset": 200}}}),
    );
    assert_eq!(
        removed["result"]["isError"],
        false,
        "{}",
        tool_text(&removed)
    );
    let slot = |offset: u32, armed: bool| {
        let entry = site(offset);
        let at = entry.find(r#""artifact_id""#).unwrap();
        format!(r#"{}"armed":{armed},{}"#, &entry[..at], &entry[at..])
    };
    assert_eq!(
        std::fs::read_to_string(fields[5]).unwrap(),
        format!(
            r#"{{"sites":[{},{}],"version":2}}"#,
            slot(120, true),
            slot(200, false)
        )
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("generation")).unwrap(),
        "1\n"
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":1,"digests":true})
    );
    assert_eq!(
        context["capture_options"]["document_start"],
        "not_permitted"
    );
    assert_eq!(context["capture_options"]["request_content"], false);
    assert_eq!(context["capture_options"]["request_stacks"], false);
    let cleared = mcp.request(
        "tools/call",
        json!({"name": "js_invocation_site_action", "arguments": {"body":
            {"action": "clear", "confirm": true}}}),
    );
    assert_eq!(
        cleared["result"]["isError"],
        false,
        "{}",
        tool_text(&cleared)
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("generation")).unwrap(),
        "2\n"
    );

    // An empty saved set starts a following session that arms nothing, so
    // the agent can save its first function while the page runs. Its digests
    // take the default for armed sites in a session with request content.
    let empty = call(
        &mut mcp,
        json!({"js_invocation_saved_sites": true, "timeout_seconds": 30}),
    );
    assert_eq!(empty["result"]["isError"], false, "{}", tool_text(&empty));
    assert_eq!(empty["result"]["structuredContent"]["session_id"], "4244");
    assert_eq!(
        empty["result"]["structuredContent"]["js_invocation_sites_armed"],
        0
    );
    fixture.wait_ended("4243");
    assert_eq!(
        std::fs::read_to_string(fixture.session("4244").join("sites")).unwrap(),
        r#"{"sites":[],"version":2}"#
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(
        context["capture_options"]["js_invocation"],
        json!({"state":"armed","live":true,"count":0,"digests":true})
    );

    let ended = mcp.request(
        "tools/call",
        json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}}),
    );
    assert_eq!(ended["result"]["isError"], false, "{}", tool_text(&ended));
    fixture.wait_ended("4244");
}

/// Complete recording is named, never inherited: it turns on request content,
/// strict request stacks and no Wasm sampling, shows in the
/// result and the session context, and a start that contradicts it is refused
/// before anything launches. The caller's environment has it on and changes
/// nothing for a start that does not name it.
#[cfg(unix)]
#[test]
fn agent_complete_recording_is_named_never_inherited() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let call = |mcp: &mut Mcp, arguments: Value| {
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    for (arguments, needle) in [
        (
            json!({"complete_recording": true, "request_content": false}),
            "cannot start with request_content false",
        ),
        (
            json!({"complete_recording": true, "request_stacks": false}),
            "cannot start with request_stacks false",
        ),
        (
            json!({"complete_recording": true, "wasm_dispatch": true, "wasm_every_record": false}),
            "cannot start with wasm_every_record false",
        ),
        (
            json!({"complete_recording": true, "wasm_function_deny": [4]}),
            "keeps every Wasm record",
        ),
        (
            json!({"complete_recording": true, "category_mask": 1280}),
            "category_mask must be 4095",
        ),
    ] {
        let refused = call(&mut mcp, arguments.clone());
        assert_eq!(refused["result"]["isError"], true, "{arguments}");
        assert!(
            tool_text(&refused).contains(needle),
            "{arguments}: {}",
            tool_text(&refused)
        );
    }
    assert!(
        !fixture.sessions.exists()
            || std::fs::read_dir(&fixture.sessions)
                .unwrap()
                .next()
                .is_none(),
        "a refused start launches nothing"
    );
    // Not named: off, whatever the caller's environment says.
    let plain = call(&mut mcp, json!({"timeout_seconds": 30}));
    assert_eq!(plain["result"]["isError"], false, "{}", tool_text(&plain));
    let result = &plain["result"]["structuredContent"];
    assert_eq!(result["options"]["complete_recording"], false);
    assert_eq!(result["options"]["wasm_every_record"], false);
    assert_eq!(
        std::fs::read_to_string(fixture.session("4242").join("complete")).unwrap(),
        "0 0 1\n"
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(context["capture_options"]["complete_recording"], false);
    // Named: everything it implies is on and the label says so.
    let started = call(
        &mut mcp,
        json!({"complete_recording": true, "timeout_seconds": 30}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    fixture.wait_ended("4242");
    let result = &started["result"]["structuredContent"];
    for option in ["complete_recording", "request_content", "request_stacks"] {
        assert_eq!(result["options"][option], true, "{option}");
    }
    // Its stream holds every branch, so no sampler is armed unasked.
    for option in ["wasm_dispatch", "wasm_call_indirect", "wasm_every_record"] {
        assert_eq!(result["options"][option], false, "{option}");
    }
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("complete")).unwrap(),
        "1 0 0\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.session("4243").join("stacks")).unwrap(),
        "1 0 0\n",
        "a complete recording's request stacks are strict"
    );
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(context["capture_options"]["complete_recording"], true);
    assert_eq!(context["capture_options"]["request_content"], true);
    assert_eq!(context["capture_options"]["wasm_sampling"], Value::Null);
}

/// Light recording is named the same way, takes no Wasm samples, and is
/// labeled for what it is.
#[cfg(unix)]
#[test]
fn agent_light_recording_is_named_never_inherited() {
    let fixture = AgentFixture::new();
    let mut mcp = fixture.mcp();
    let start = |mcp: &mut Mcp, arguments: Value| {
        mcp.request(
            "tools/call",
            json!({"name": "start_live_session", "arguments": arguments}),
        )
    };
    let refused = start(
        &mut mcp,
        json!({"light_recording": true, "complete_recording": true}),
    );
    assert_eq!(refused["result"]["isError"], true);
    assert!(tool_text(&refused).contains("two different recordings"));
    // Not named: off, whatever the caller's environment says.
    let plain = start(&mut mcp, json!({"timeout_seconds": 30}));
    assert_eq!(plain["result"]["isError"], false, "{}", tool_text(&plain));
    let passed = |id: &str| std::fs::read_to_string(fixture.session(id).join("light")).unwrap();
    assert_eq!(passed("4242"), "0 1\n");
    let started = start(
        &mut mcp,
        json!({"light_recording": true, "timeout_seconds": 30}),
    );
    assert_eq!(
        started["result"]["isError"],
        false,
        "{}",
        tool_text(&started)
    );
    fixture.wait_ended("4242");
    let options = &started["result"]["structuredContent"]["options"];
    assert_eq!(options["light_recording"], true);
    assert_eq!(options["request_content"], true);
    assert_eq!(options["complete_recording"], false);
    assert_eq!(passed("4243"), "1 0\n");
    let context = mcp.request("tools/call", json!({"name": "get_session_context"}));
    let context: Value = serde_json::from_str(tool_text(&context)).unwrap();
    assert_eq!(context["capture_options"]["light_recording"], true);
    assert_eq!(context["capture_options"]["complete_recording"], false);
}

/// The CLI keeps the start tool's gate: request content needs the
/// sensitive-capture confirmation, and the removed budget is no option.
#[cfg(unix)]
#[test]
fn session_start_cli_gates_request_content() {
    for (arguments, needle) in [
        (&["--request-content"][..], "--confirm-sensitive-capture"),
        (
            &[
                "--request-content",
                "--confirm-sensitive-capture",
                "--request-content-budget-mib",
                "64",
            ][..],
            "--request-content-budget-mib",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["session", "start"])
            .args(arguments)
            .env("REB_LIVE_SESSION_SCRIPT", "/nonexistent/launcher.sh")
            .env_remove("REB_LIVE_SESSION_ROOT")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{arguments:?}: {stderr}");
    }
}

/// The CLI's switches are the start tool's: unset takes the app's default,
/// a bare flag or =true names it, =false turns a default off. A named
/// sensitive switch needs the CLI's one confirmation.
#[cfg(unix)]
#[test]
fn session_start_cli_switches_name_or_leave_their_defaults() {
    for (arguments, needle) in [
        (&["--canvas-images"][..], "--confirm-sensitive-capture"),
        (
            &["--request-content=true"][..],
            "--confirm-sensitive-capture",
        ),
        (
            &["--js-invocation-digests"][..],
            "--confirm-sensitive-capture",
        ),
        // The budgets and the media switch are gone, so no switch still
        // requires request content.
        (
            &[
                "--request-content=false",
                "--response-body-budget-mib",
                "64",
            ][..],
            "unexpected argument '--response-body-budget-mib'",
        ),
        (
            &["--request-content=false", "--response-media"][..],
            "unexpected argument '--response-media'",
        ),
        (
            &["--request-stacks", "--category-mask", "256"][..],
            "request_stacks needs Network and Artifact",
        ),
        (
            &["--wasm-dispatch=false", "--guest-adapter", "/tmp/a.json"][..],
            "requires wasm_dispatch",
        ),
        (&["--duration-seconds", "59"][..], "until it is ended"),
        (&["--quiet=maybe"][..], "invalid value"),
        // Complete recording keeps content, so the CLI asks for the consent,
        // and it refuses what would make it a lesser recording.
        (&["--complete-recording"][..], "--confirm-sensitive-capture"),
        (
            &[
                "--complete-recording",
                "--confirm-sensitive-capture",
                "--request-content=false",
            ][..],
            "cannot start with request_content false",
        ),
        (
            &[
                "--complete-recording",
                "--confirm-sensitive-capture",
                "--wasm-samples-per-function",
                "4",
            ][..],
            "keeps every Wasm record",
        ),
        (
            &[
                "--complete-recording",
                "--confirm-sensitive-capture",
                "--category-mask",
                "1792",
            ][..],
            "category_mask must be 4095",
        ),
        (&["--light-recording"][..], "--confirm-sensitive-capture"),
        (
            &[
                "--light-recording",
                "--complete-recording",
                "--confirm-sensitive-capture",
            ][..],
            "cannot be used with",
        ),
        (
            &[
                "--light-recording",
                "--confirm-sensitive-capture",
                "--wasm-dispatch",
            ][..],
            "takes no Wasm samples",
        ),
        // Left unset, the defaults pass these checks; the missing launcher is
        // the first refusal.
        (
            &["--confirm-sensitive-capture", "--fresh-profile"][..],
            "before capture was ready",
        ),
        (
            &["--request-content=false", "--quiet=false"][..],
            "before capture was ready",
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
            .args(["session", "start"])
            .args(arguments)
            .env("HOME", home.path())
            .env("REB_LIVE_SESSION_SCRIPT", "/nonexistent/launcher.sh")
            .env("REB_LIVE_SESSION_ROOT", home.path().join("sessions"))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(needle), "{arguments:?}: {stderr}");
    }
}

#[test]
fn session_tools_need_their_flag_and_a_session_started_here() {
    let output = Command::new(env!("CARGO_BIN_EXE_reb-api"))
        .args(["mcp", "--allow-session-start"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-effects"));
    let server = Server::start();
    let mut mcp = Mcp::start(&server.url, true);
    let names = tool_names(&mcp.request("tools/list", json!({})));
    assert!(!names.iter().any(|name| name == "session_action"));
    assert!(!names.iter().any(|name| name == "start_live_session"));
    let hidden = mcp.request("tools/call", json!({"name": "start_live_session"}));
    assert_eq!(hidden["error"]["code"], -32602);
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    let gated = mcp.request("tools/call", end.clone());
    assert_eq!(gated["error"]["code"], -32602);
    // With session start allowed, a connection bound to a session it did not
    // start still cannot drive or end that session.
    let mut starter = Mcp::start_with(vec![
        "mcp".into(),
        "--base-url".into(),
        server.url.clone(),
        "--allow-effects".into(),
        "--allow-session-start".into(),
    ]);
    let refused = starter.request("tools/call", end);
    assert_eq!(refused["result"]["isError"], true);
    assert!(tool_text(&refused).contains("acts only on a session this connection started"));
    // The browser tools follow the same gate, and the screenshot is a
    // content read on top of it.
    let names = tool_names(&starter.request("tools/list", json!({})));
    for name in ["get_browser_tabs", "get_browser_snapshot", "browser_action"] {
        assert!(names.iter().any(|listed| listed == name), "{name}");
    }
    assert!(
        !names
            .iter()
            .any(|listed| listed == "get_browser_screenshot")
    );
    for call in [
        json!({"name": "browser_action", "arguments": {"body": {"action": "back"}}}),
        json!({"name": "get_browser_tabs"}),
    ] {
        let refused = starter.request("tools/call", call);
        assert_eq!(refused["result"]["isError"], true);
        let text = tool_text(&refused);
        assert!(
            text.contains("acts only on a session this connection started"),
            "{text}"
        );
    }
    for call in [
        json!({"name": "browser_action", "arguments": {"body": {"action": "back"}}}),
        json!({"name": "get_browser_snapshot"}),
    ] {
        assert_eq!(mcp.request("tools/call", call)["error"]["code"], -32602);
    }
}

/// `--permission full` is the one consent: its sessions take the app's content
/// defaults and accept sensitive options without a second flag or a per-start
/// confirmation. The retired `--allow-sensitive-capture` is accepted and
/// ignored, so an older configuration still starts.
#[cfg(unix)]
#[test]
fn full_permission_starts_sessions_with_the_app_content_defaults() {
    let fixture = AgentFixture::new();
    let end = json!({"name": "session_action", "arguments": {"body": {"action": "end", "confirm": true}}});
    let mut mcp = fixture.mcp_with(&["--permission", "full"]);
    let started = mcp.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"request_content": true, "canvas_images": true}}),
    );
    assert_eq!(started["result"]["isError"], false, "{started}");
    let options = &started["result"]["structuredContent"]["options"];
    assert_eq!(options["request_content"], true);
    assert_eq!(options["canvas_images"], true);
    assert_eq!(options["confirm_sensitive_capture"], true);
    assert_eq!(
        mcp.request("tools/call", end.clone())["result"]["isError"],
        false
    );
    let instructions = {
        let mut command = Command::new(env!("CARGO_BIN_EXE_reb-api"));
        command
            .args(["mcp", "--permission", "full", "--allow-sensitive-capture"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let _ = child.kill();
        let _ = child.wait();
        serde_json::from_str::<Value>(&line).unwrap()["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(instructions.contains("Permission for this connection: full."));
    assert!(instructions.contains("request content included"));
    assert!(!instructions.contains("refused for this connection"));
    assert!(instructions.contains("get_artifact_text"));
    // A metadata-only session is still one option away.
    let mut older = fixture.mcp_with(&["--permission", "full", "--allow-sensitive-capture"]);
    let metadata = older.request(
        "tools/call",
        json!({"name": "start_live_session", "arguments": {"request_content": false}}),
    );
    assert_eq!(metadata["result"]["isError"], false, "{metadata}");
    let options = &metadata["result"]["structuredContent"]["options"];
    assert_eq!(options["request_content"], false);
    assert_eq!(options["js_invocation_digests"], false);
    assert_eq!(older.request("tools/call", end)["result"]["isError"], false);
}
