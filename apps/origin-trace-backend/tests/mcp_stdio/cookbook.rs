//! The cookbook, run as an agent would run it: each call as it is written, at
//! the lowest level its recipe names, over a small stored session. A value in
//! angle brackets comes from the answers before it, or from that session.
#[path = "../support/vm_states.rs"]
mod guests;
#[path = "../support/vm_known.rs"]
mod known;
mod recipes;
use crate::content_boundary::recording;
use crate::content_boundary::store::{self, MODULE, REBUILT_MODULE, SCRIPT};
use crate::support::{Mcp, Server, at_level, tool_names};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;

/// Calls that act on a browser, and the one that starts the replay program, which
/// is built with it. `mcp/tests/cookbook.rs` checks what they send.
const NEEDS_A_BROWSER: [&str; 9] = [
    "browser_action",
    "get_browser_screenshot",
    "get_browser_snapshot",
    "get_browser_tabs",
    "native_console_action",
    "native_debugger_action",
    "session_action",
    "start_live_session",
    "vm_state_action",
];

/// The list a tool answers with. An empty one reads as "nothing is there", so
/// a recipe that filters everything out fails.
const ROWS: [(&str, &str); 25] = [
    ("get_artifacts", "/artifacts"),
    ("get_events", "/events"),
    ("get_origin_trace", "/steps"),
    ("get_recording_dispatchers", "/dispatchers"),
    ("get_recording_function_source", "/functions"),
    ("get_recording_values", "/rows"),
    ("get_request_signal_profile", "/signals"),
    ("get_requests", "/requests"),
    ("get_vm_machine", "/roles"),
    ("get_vm_pictures", "/rows"),
    ("get_vm_program", "/rows"),
    ("get_vm_state", "/rows"),
    ("get_vm_states", "/replays"),
    ("get_vm_steps", "/rows"),
    ("get_wasm_annotations", "/rows"),
    ("get_wasm_function_graph", "/blocks"),
    ("get_wasm_functions", "/functions"),
    ("get_wasm_module_diff", "/rows"),
    ("get_wasm_pseudocode", "/lines"),
    ("get_wasm_runs", "/runs"),
    ("get_wasm_value_flow", "/nodes"),
    ("get_websocket_messages", "/messages"),
    ("inspect_wasm", "/rows"),
    ("search_artifact_text", "/matches"),
    ("trace_vm_value", "/rows"),
];

/// A recording of a JavaScript interpreter: `switched()` of
/// `src/recording_stream/tests/dispatch_small.rs`, which a test there holds
/// against this file.
const JS_SWITCH: &[u8] = include_bytes!("cookbook/js-switch.words");

const DIGEST: &str = "50";

/// What recipe 27 runs: it writes the SHA-256 of `abc` where the call reads.
fn digest_module() -> Vec<u8> {
    let digest = Sha256::digest("abc")
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    wat::parse_str(format!(
        r#"(module
  (import "env" "now" (func $now (result f64)))
  (memory (export "memory") 1)
  (data (i32.const 3000) "{digest}")
  (func (export "digest") (param $data i32) (param $length i32)
    (drop (call $now))
    (memory.copy (i32.const 2048) (i32.const 3000) (i32.const 32))))"#
    ))
    .unwrap()
}

/// The session of content_boundary, with the records and files the recipes
/// ask for and that one does not hold.
fn plant(server: &Server) {
    store::plant(server);
    let root = server._root.path();
    let append = |file: &str, records: &[Value]| {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(root.join(file))
            .unwrap();
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
    };
    let records = |file: &str| {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        text.lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let stored = records("events.jsonl");
    let like = stored.iter().rfind(|event| event["category"] == "vm");
    let like = like.unwrap();
    let mut sequence = stored.last().unwrap()["sequence_number"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let invocation = sequence + 1;
    let events = [
        ("vm", "wasm_guest_invocation", "0", MODULE),
        ("vm", "wasm_guest_dispatch", "invocation", MODULE),
        ("vm", "gap", "0", "0"),
        ("artifact", "artifact_captured", "0", MODULE),
    ]
    .map(|(category, kind, parent, artifact)| {
        sequence += 1;
        let mut event = like.clone();
        event["sequence_number"] = json!(sequence.to_string());
        event["monotonic_time_ns"] = json!((1_000_000 * sequence).to_string());
        event["category"] = json!(category);
        event["type"] = json!(kind);
        event["artifact_id"] = json!(artifact);
        event["parent_event_id"] = match parent {
            "invocation" => json!(invocation.to_string()),
            parent => json!(parent),
        };
        event
    });
    append("events.jsonl", &events);
    let manifest = records("artifacts/manifest.jsonl");
    let mut artifacts = Vec::new();
    let script = "const sha256 = data => crypto.subtle.digest(\"SHA-256\", data);\n\
        socket.onmessage = event => apply(JSON.parse(event.data));\n";
    for (id, like, bytes) in [
        (DIGEST, MODULE, digest_module()),
        ("51", SCRIPT, script.as_bytes().to_vec()),
    ] {
        let hash = hex::encode(Sha256::digest(&bytes));
        std::fs::write(root.join(format!("artifacts/blobs/{hash}.bin")), &bytes).unwrap();
        let mut artifact = manifest
            .iter()
            .find(|artifact| artifact["artifact_id"] == like)
            .unwrap()
            .clone();
        artifact["artifact_id"] = json!(id);
        artifact["url"] = json!(format!("https://owned.test/{id}"));
        artifact["byte_size"] = json!(bytes.len());
        artifact["content_path"] = json!(format!("blobs/{hash}.bin"));
        artifact["sha256"] = json!(hash);
        artifacts.push(artifact);
    }
    append("artifacts/manifest.jsonl", &artifacts);
    // The recording there has no JavaScript that chooses between handlers.
    let folder = root.join("recording");
    let place = folder.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&place).unwrap()).unwrap();
    let switch = recording::write_stream(&folder, 3, JS_SWITCH);
    manifest["streams"].as_array_mut().unwrap().push(switch);
    std::fs::write(place, manifest.to_string()).unwrap();
    // A replay that kept the states of a guest VM, which ran two programs.
    let mut random = known::Random::new(1);
    let [first, second] = [40, 30].map(|rounds| {
        let mut code = known::random_program(&mut random, (8, rounds), 5, 8);
        code.push([known::END, 0, 0, 0]);
        code
    });
    let guest = known::Guest {
        registers: 8,
        holder: known::Holder::List,
        names_operation: true,
        frames: false,
        other: Box::new(known::plain),
    };
    guests::write_replay(root, &guest.run(&[&first, &second, &first]).0);
}

struct Reader {
    level: &'static str,
    tools: Vec<String>,
    mcp: Mcp,
}

impl Reader {
    fn new(server: &Server, level: &'static str) -> Self {
        let mut mcp = at_level(server, level);
        let tools = tool_names(&mcp.request("tools/list", json!({})));
        Self { level, tools, mcp }
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> Value {
        let call = json!({"name": tool, "arguments": arguments});
        let answer = self.mcp.request("tools/call", call);
        let answer = &answer["result"];
        assert_eq!(answer["isError"], false, "{tool} {arguments}: {answer}");
        let document = &answer["structuredContent"];
        // An answer over the inline limit holds its start under `document`.
        match document["document"] {
            Value::Null => document.clone(),
            ref start => start.clone(),
        }
    }
}

/// One recipe on its way: the facts it starts with and the answers so far.
struct Steps {
    facts: BTreeMap<&'static str, Value>,
    answers: Vec<(String, Value)>,
}

impl Steps {
    fn new(full: &mut Reader, recipe: u32) -> Self {
        let module = if recipe == 27 { DIGEST } else { MODULE };
        let about = match recipe {
            11 | 21 => SCRIPT,
            _ => module,
        };
        let rows = full.call("get_artifacts", &json!({"artifact_id": about}));
        let artifact = &rows["artifacts"][0];
        let functions = full.call("get_wasm_functions", &json!({"artifact_id": module}));
        let functions = functions["functions"].as_array().unwrap();
        let function = &functions.last().unwrap()[0];
        let other = &functions[0][0];
        let mut facts = BTreeMap::from([
            ("host", json!("owned.test")),
            ("artifact_id of the new build", json!(REBUILT_MODULE)),
            ("function", function.clone()),
            // What the browser action before it answered.
            ("events_after", json!("0")),
            // Records are a millisecond apart, so this window holds one.
            ("monotonic_time_ns", json!("3000000")),
            ("monotonic_time_ns + 1000000", json!("4000000")),
            ("another function", other.clone()),
        ]);
        for name in ["artifact_id", "sha256", "frame_id", "session_id"] {
            facts.insert(name, artifact[name].clone());
        }
        // An instruction that takes an operand: a call, or what ends a value.
        let about = if recipe == 26 { other } else { function };
        let graph = json!({"artifact_id": module, "sections": "code"});
        let code = full.call("inspect_wasm", &graph);
        let instruction = code["rows"].as_array().unwrap().iter().find(|row| {
            let text = row["text"].as_str().unwrap();
            row["function_index"] == *about && (recipe == 26 || text.contains("local.set"))
        });
        if let Some(row) = instruction {
            facts.insert("instruction offset", row["byte_offset"].clone());
        }
        Self {
            facts,
            answers: Vec::new(),
        }
    }

    /// What a placeholder stands for: a fact, or the field of an answer that
    /// it names, the last answer of the same tool first. A list that fit on
    /// one page names no next one, so the call reads that page again.
    fn value(&self, tool: &str, name: &str) -> Value {
        if let Some(value) = self.facts.get(name) {
            return value.clone();
        }
        let path = format!("/{}", name.replace(['.', '['], "/").replace(']', ""));
        let newest = self.answers.iter().rev();
        let same = newest.clone().filter(|(answered, _)| answered == tool);
        let value = same
            .chain(newest)
            .find_map(|(_, answer)| answer.pointer(&path))
            .unwrap_or_else(|| panic!("no answer before {tool} has {name}"));
        match value {
            Value::Null => json!(0),
            value => value.clone(),
        }
    }

    fn learn(&mut self, tool: &str, answer: Value) {
        if tool == "get_events" {
            let event = &answer["events"][0];
            for name in ["session_id", "request_id", "process_id", "sequence_number"] {
                self.facts.entry(name).or_insert(event[name].clone());
            }
        }
        self.answers.push((tool.to_owned(), answer));
    }
}

/// The first place a stream ranks whose code is of `kind`, or any place.
fn dispatcher(full: &mut Reader, kind: &Value) -> Vec<(&'static str, Value)> {
    let place = ["1", "2", "3"].into_iter().find_map(|stream| {
        let ranked = json!({"stream": stream, "wait_ms": 60_000});
        let ranking = full.call("get_recording_dispatchers", &ranked);
        let places = ranking["dispatchers"].as_array().unwrap();
        let place = places
            .iter()
            .find(|place| kind.is_null() || place["function"]["kind"] == *kind)?;
        Some((stream, place.clone()))
    });
    let (stream, place) = place.unwrap_or_else(|| panic!("no stream ranks a place in {kind}"));
    vec![
        ("stream", json!(stream)),
        ("offset", place["offset"].clone()),
        ("function.id", place["function"]["id"].clone()),
        ("function.function", place["function"]["function"].clone()),
    ]
}

#[test]
fn every_recipe_a_stored_session_answers_runs_as_written() {
    let server = Server::start();
    plant(&server);
    let mut readers = ["read-only", "ask", "full"].map(|level| Reader::new(&server, level));
    let levels = recipes::levels();
    let tools = readers[2].tools.clone();
    let mut steps = Steps::new(&mut readers[2], 1);
    let mut recipe = 1;
    for call in recipes::calls(|name| tools.iter().any(|tool| tool == name)) {
        let tool = call.tool.as_str();
        if NEEDS_A_BROWSER.contains(&tool) {
            continue;
        }
        if call.recipe != recipe {
            recipe = call.recipe;
            steps = Steps::new(&mut readers[2], recipe);
        }
        if tool.starts_with("get_recording_") {
            steps
                .facts
                .extend(dispatcher(&mut readers[2], &call.arguments["kind"]));
        }
        let named = &levels[&recipe];
        let reader = readers
            .iter_mut()
            .find(|reader| named.contains(&reader.level) && reader.tools.contains(&call.tool))
            .unwrap();
        let mut arguments = recipes::filled(&call.arguments, &mut |name| steps.value(tool, name));
        // Nothing new is coming, so the wait may end at once.
        if tool == "wait_for_events" {
            arguments["timeout_ms"] = json!(1);
        }
        let answer = reader.call(tool, &arguments);
        if tool == "run_wasm_function" {
            assert_eq!(answer["expectation"]["all_match"], true, "{answer}");
        }
        let rows = match tool {
            "get_recording_dispatchers" if !arguments["offset"].is_null() => {
                Some("/sequence/choices")
            }
            _ => ROWS
                .iter()
                .find_map(|(name, rows)| (*name == tool).then_some(*rows)),
        };
        if let Some(rows) = rows {
            let rows = answer.pointer(rows).and_then(Value::as_array);
            assert!(
                rows.is_some_and(|rows| !rows.is_empty()),
                "line {}: {tool} {arguments} finds nothing: {answer}",
                call.line
            );
        }
        steps.learn(tool, answer);
    }
}
