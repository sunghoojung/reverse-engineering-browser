//! Below `--allow-content` no tool returns captured content in any form, and
//! what is not content comes through. One secret stands in every kind of
//! content of a stored session, and every listed tool is called over it.
mod calls;
mod detector;
pub(crate) mod recording;
pub(crate) mod sockets;
pub(crate) mod store;
use crate::support::{Mcp, Server, tool_text};
use calls::{Planted, analyst_draft, collection_draft, float32};
use detector::{Detector, SECRET};
use serde_json::{Value, json};
use sockets::SOCKET;
use std::collections::BTreeMap;
use store::{BYTECODE, DATA_SCRIPT, MODULE, REQUEST, SCRIPT};

/// Every way to connect without `--allow-content`.
const BELOW_FULL: [&[&str]; 6] = [
    &[],
    &["--allow-effects"],
    &["--omit-content"],
    &["--permission", "read-only"],
    &["--permission", "ask"],
    &["--permission", "auto"],
];

/// Tools that return the secret when content is allowed, so their silence
/// below that means it was withheld and not that it was never there.
const HOLD_CONTENT: [&str; 21] = [
    "compare_float32",
    "get_analyst_workspace",
    "get_api_collection",
    "get_artifacts",
    "get_cookie_provenance",
    "get_events",
    "get_recording_function_source",
    "get_recording_values",
    "get_request_cookies",
    "get_request_headers",
    "get_source_format",
    "get_vm_analysis",
    "get_vm_opcode_workspace",
    "get_wasm_function_graph",
    "get_wasm_pseudocode",
    "get_wasm_value_flow",
    "get_websocket",
    "get_websocket_message",
    "get_websocket_messages",
    "inspect_wasm",
    "wait_for_events",
];

/// The same for the tools that parse a script. They answer in the test
/// `make check` runs with the built worker.
const PARSE_SCRIPTS: [&str; 5] = [
    "get_deobfuscation",
    "get_source_facts",
    "js_invocation_site_action",
    "list_source_fact_rows",
    "resolve_js_invocation_site",
];

/// Tools that cannot succeed over a stored session. They are called all the
/// same, and what they answer instead is checked.
const NO_ANSWER_HERE: [(&str, &str); 10] = [
    ("capture_action", "needs a running capture"),
    (
        "decoder_action",
        "needs the native decoder, and decodes only what the caller sends",
    ),
    (
        "get_artifact_content",
        "is binary, which every level refuses",
    ),
    (
        "get_vm_debugger_trace",
        "runs only the project's own fixtures",
    ),
    (
        "get_websocket_message_content",
        "is binary, which every level refuses",
    ),
    (
        "live_wasm_action",
        "needs a live peer; mcp/tests/omission.rs checks its answer",
    ),
    (
        "native_debugger_action",
        "needs a live peer; native_debugger.rs checks its answer",
    ),
    (
        "replace_api_collection",
        "answers with the draft the caller sent",
    ),
    (
        "run_owned_opcode_experiment",
        "runs only the project's own fixtures",
    ),
    ("vm_debugger_action", "runs only the project's own fixtures"),
];

type Answers = BTreeMap<String, Vec<(Value, Value)>>;

fn connect(server: &Server, flags: &[&str]) -> Mcp {
    let mut args = ["mcp", "--base-url", &server.url, "--timeout", "15"]
        .map(str::to_owned)
        .to_vec();
    args.extend(flags.iter().map(|flag| flag.to_string()));
    Mcp::start_with(args)
}

fn call(mcp: &mut Mcp, tool: &str, arguments: &Value) -> Value {
    mcp.request("tools/call", json!({"name": tool, "arguments": arguments}))
}

fn answered(answer: &Value) -> bool {
    answer["result"]["isError"] == false
}

/// Plants the session, and drafts that hold the secret too.
fn plant(server: &Server) -> Planted {
    store::plant(server);
    let planted = Planted::read(server);
    let mut full = connect(server, &["--permission", "full"]);
    for (tool, body) in [
        ("replace_api_collection", collection_draft(SECRET)),
        ("analyst_action", analyst_draft(SECRET)),
    ] {
        let saved = call(&mut full, tool, &json!({"body": body}));
        assert!(answered(&saved), "{tool}: {saved}");
    }
    // Background readers index the requests and the recording.
    for tool in ["get_requests", "list_recording_streams"] {
        let answer = call(&mut full, tool, &json!({"wait_ms": 60_000}));
        let index = &answer["result"]["structuredContent"]["index"];
        assert_eq!(index["complete"], true, "{tool}: {answer}");
    }
    planted
}

/// Calls each listed tool that is `wanted` every way calls.rs knows.
fn walk(mcp: &mut Mcp, planted: &Planted, wanted: impl Fn(&str) -> bool) -> Answers {
    let listed = mcp.request("tools/list", json!({}));
    let mut tools = listed["result"]["tools"].as_array().unwrap().clone();
    // A tool that writes runs first, so the reads see what it saved.
    tools.sort_by_key(|tool| tool["inputSchema"]["properties"]["body"].is_null());
    let selection = json!({"body": planted.selection()});
    let package = call(mcp, "export_evidence_package", &selection);
    let package = &package["result"]["structuredContent"];
    let mut answers = Answers::new();
    for tool in &tools {
        let name = tool["name"].as_str().unwrap();
        if !wanted(name) {
            continue;
        }
        let mut said = Vec::new();
        let mut ask = |arguments: Value| {
            let answer = call(mcp, name, &arguments);
            let answered = answered(&answer);
            said.push((arguments, answer));
            answered
        };
        if tool["inputSchema"]["properties"]["body"].is_null() {
            let (base, optional) = planted.arguments(tool);
            for arguments in base {
                // An artifact of the wrong kind is refused whatever is added.
                if !ask(arguments.clone()) && !arguments.as_object().unwrap().is_empty() {
                    continue;
                }
                for (parameter, value) in &optional {
                    let mut arguments = arguments.clone();
                    arguments[parameter] = value.clone();
                    ask(arguments);
                }
            }
            for arguments in planted.combinations(name) {
                ask(arguments);
            }
        } else {
            let bodies = planted
                .bodies(name, package)
                .unwrap_or_else(|| panic!("{name} takes a body: add one to calls.rs"));
            for body in bodies {
                ask(json!({"body": body}));
            }
        }
        answers.insert(name.to_owned(), said);
    }
    answers
}

/// The answers that hold the secret, one line each.
fn leaks(answers: &Answers) -> Vec<String> {
    let detector = Detector::new();
    let mut leaks = Vec::new();
    for (tool, said) in answers {
        for (arguments, answer) in said {
            if let Some(found) = detector.find(answer) {
                leaks.push(format!("{tool} {arguments} returned {found}"));
            }
        }
    }
    leaks
}

fn silent<'a>(answers: &'a Answers, excused: &[&str]) -> Vec<(&'a str, &'a Value)> {
    answers
        .iter()
        .filter(|(tool, _)| !excused.contains(&tool.as_str()))
        .filter(|(_, said)| !said.iter().any(|(_, answer)| answered(answer)))
        .map(|(tool, said)| (tool.as_str(), &said[0].1))
        .collect()
}

/// The rule over the whole tool list: a new operation is called without a
/// change here, and fails if it answers with content or never answers.
#[test]
fn no_tool_below_full_returns_planted_content_in_any_form() {
    let server = Server::start();
    let planted = plant(&server);
    let mut mcp = connect(&server, &["--permission", "ask"]);
    let answers = walk(&mut mcp, &planted, |_| true);
    let leaks = leaks(&answers);
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    let excused = NO_ANSWER_HERE
        .map(|(name, _)| name)
        .into_iter()
        .chain(PARSE_SCRIPTS)
        .collect::<Vec<_>>();
    let silent = silent(&answers, &excused);
    assert!(silent.is_empty(), "never answered: {silent:#?}");
}

/// Holds the secret with content allowed, and not on a connection that says
/// nothing about content. The walk above covers a named level.
fn content_only_when_allowed(server: &Server, planted: &Planted, tools: &[&str]) {
    let wanted = |name: &str| tools.contains(&name);
    let mut full = connect(server, &["--allow-effects", "--allow-content"]);
    let found = leaks(&walk(&mut full, planted, wanted));
    for tool in tools {
        let shown = found
            .iter()
            .any(|leak| leak.starts_with(&format!("{tool} ")));
        assert!(shown, "{tool} does not show the planted content at all");
    }
    for flags in [&[][..], &["--allow-effects"]] {
        let mut mcp = connect(server, flags);
        let leaks = leaks(&walk(&mut mcp, planted, wanted));
        assert!(leaks.is_empty(), "{flags:?}: {}", leaks.join("\n"));
    }
}

#[test]
fn stored_content_is_returned_only_when_content_is_allowed() {
    let server = Server::start();
    let planted = plant(&server);
    content_only_when_allowed(&server, &planted, &HOLD_CONTENT);
}

#[test]
#[ignore = "requires REB_SOURCE_FACTS_TEST_WORKER pointing to the built Rust worker"]
fn parsed_scripts_are_returned_only_when_content_is_allowed() {
    let worker =
        std::env::var_os("REB_SOURCE_FACTS_TEST_WORKER").expect("Set the built Rust worker path");
    let server = Server::start_with_worker(worker.as_ref());
    let planted = plant(&server);
    content_only_when_allowed(&server, &planted, &PARSE_SCRIPTS);
}

/// compare_float32 returns the words it reads, so it reads an artifact only
/// when content is allowed. What the caller sends stays comparable.
#[test]
fn compare_float32_reads_no_artifact_below_full() {
    let server = Server::start();
    let planted = plant(&server);
    let caller = json!({"kind": "bits", "words": ["3f800000", "40000000"]});
    let stored = |id: &str| {
        let artifact = planted.artifact(id);
        json!({"kind": "artifact", "session_id": "1", "artifact_id": id,
            "sha256": artifact["sha256"], "byte_length": artifact["byte_size"]})
    };
    for flags in BELOW_FULL {
        let mut mcp = connect(&server, flags);
        for id in [SCRIPT, DATA_SCRIPT, MODULE, BYTECODE] {
            let frames = planted.artifact(id)["byte_size"].as_u64().unwrap() / 4;
            for body in [
                float32(&stored(id), frames, None),
                float32(&caller, 2, Some((&stored(id), frames))),
            ] {
                let answer = call(&mut mcp, "compare_float32", &json!({"body": body}));
                assert_eq!(
                    answer["result"]["isError"], true,
                    "{flags:?} {id}: {answer}"
                );
                let reason = tool_text(&answer);
                assert!(reason.contains("needs --allow-content"), "{answer}");
                assert!(reason.ends_with("No request was sent"), "{answer}");
            }
        }
        let body = float32(&caller, 2, Some((&caller, 2)));
        let answer = call(&mut mcp, "compare_float32", &json!({"body": body}));
        assert!(answered(&answer), "{flags:?}: {answer}");
        let row = &answer["result"]["structuredContent"]["detail"]["rows"][1]["input"];
        assert_eq!(row["bits"], "40000000", "{flags:?}: {answer}");
        assert_eq!(row["value"], 2.0, "{flags:?}: {answer}");
    }
    let mut full = connect(&server, &["--allow-content"]);
    let frames = SECRET.len() as u64 / 4;
    let body = json!({"body": float32(&stored(BYTECODE), frames, None)});
    let answer = call(&mut full, "compare_float32", &body);
    let row = &answer["result"]["structuredContent"]["detail"]["rows"][0]["input"];
    let word = u32::from_le_bytes(SECRET.as_bytes()[..4].try_into().unwrap());
    assert_eq!(row["bits"], format!("{word:08x}"), "{answer}");
}

/// A search answers whether a message holds a text, which is content even with
/// the message withheld, so it is asked only when content is allowed. What a
/// connection did, how large its messages are and when they passed is read at
/// every level.
#[test]
fn a_search_inside_messages_is_refused_below_full() {
    let server = Server::start();
    plant(&server);
    let place = json!({"session_id": "1", "request_id": SOCKET});
    let mut search = place.clone();
    search["q"] = json!(SECRET);
    let tool = "get_websocket_messages";
    let detector = Detector::new();
    for flags in BELOW_FULL {
        let mut mcp = connect(&server, flags);
        let answer = call(&mut mcp, tool, &search);
        assert_eq!(answer["result"]["isError"], true, "{flags:?}: {answer}");
        let reason = tool_text(&answer);
        assert!(reason.contains("needs --allow-content"), "{answer}");
        assert!(reason.ends_with("No request was sent"), "{answer}");
        let answer = call(&mut mcp, tool, &place);
        assert!(answered(&answer), "{flags:?}: {answer}");
        assert!(detector.find(&answer).is_none(), "{flags:?}: {answer}");
        let page = &answer["result"]["structuredContent"];
        assert_eq!(page["total"], 2, "{flags:?}: {answer}");
        assert_eq!(page["messages"][1]["direction"], "received");
        assert_eq!(page["messages"][1]["length"], SECRET.len());
        assert_eq!(page["socket"]["closer"], "server");
    }
    let mut full = connect(&server, &["--permission", "full"]);
    let answer = call(&mut full, tool, &search);
    let page = &answer["result"]["structuredContent"];
    assert_eq!(page["matching"], 2, "{answer}");
}

/// Codes, messages and fixed labels are the project's own words. Every level
/// returns them as Full does.
#[test]
fn labels_codes_and_messages_come_through_at_every_level() {
    let server = Server::start();
    plant(&server);
    let request = json!({"session_id": "1", "request_id": REQUEST});
    let mut full = connect(&server, &["--permission", "full"]);
    let reads = [
        ("get_session_summary", json!({}), vec!["/checks"]),
        ("get_session_context", json!({}), vec!["/capture_options"]),
        ("get_session_completeness", json!({}), vec!["/causes"]),
        (
            "get_request_headers",
            request,
            vec![
                "/hops/0/request/0/source",
                "/hops/0/request/0/headers/0/name",
                "/hops/0/response/0/source",
            ],
        ),
        (
            "list_recording_streams",
            json!({}),
            vec!["/recording/verdict_rests_on"],
        ),
        (
            "get_recording_functions",
            json!({"stream": "2"}),
            vec!["/functions/0/source_range"],
        ),
        (
            "get_recording_dispatchers",
            json!({"stream": "1"}),
            vec![
                "/dispatchers/0/handler_keys",
                "/dispatchers/0/handlers/0/selected_by",
                "/dispatchers/0/sequence_call",
            ],
        ),
    ];
    for (tool, arguments, kept) in &reads {
        let whole = call(&mut full, tool, arguments);
        for flags in BELOW_FULL {
            let answer = call(&mut connect(&server, flags), tool, arguments);
            for place in kept {
                let place = format!("/result/structuredContent{place}");
                let expected = whole.pointer(&place);
                assert!(
                    expected.is_some_and(|value| *value != json!([])),
                    "{tool} {place}: {whole}"
                );
                assert_eq!(answer.pointer(&place), expected, "{flags:?} {tool} {place}");
            }
        }
    }
}
