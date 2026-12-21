//! Several agents annotating one stored module at once, each through its own
//! `reb-api mcp` process, as an orchestrator runs them.
use crate::support::{Mcp, Server, at_level, tool_text};
use serde_json::{Value, json};
use std::time::Instant;

const WRITERS: u32 = 8;
const FUNCTIONS: u32 = 5_000;

fn act(mcp: &mut Mcp, body: Value) -> (bool, Value) {
    let answer = mcp.request(
        "tools/call",
        json!({"name": "analyst_action", "arguments": {"body": body}}),
    );
    let text = tool_text(&answer);
    (
        answer["result"]["isError"] != true,
        serde_json::from_str(text).unwrap_or_else(|_| json!({"error": text})),
    )
}

/// Every writer names its own functions, one call per name, so no two writes
/// touch the same entry and none may be refused or lost.
#[test]
fn eight_agents_name_five_thousand_functions_without_losing_a_write() {
    let server = Server::start();
    let sha = "a".repeat(64);
    let started = Instant::now();
    let refused: Vec<(u32, String)> = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let (server, sha) = (&server, &sha);
                scope.spawn(move || {
                    let mut mcp = at_level(server, "auto");
                    let mut refused = Vec::new();
                    for function in (writer..FUNCTIONS).step_by(WRITERS as usize) {
                        let (ok, answer) = act(
                            &mut mcp,
                            json!({"action": "set_wasm_function_name", "sha256": sha,
                                "function": function, "name": format!("agent{writer}_f{function}"),
                                "expected_name": null}),
                        );
                        if !ok {
                            refused.push((function, answer["error"].to_string()));
                        }
                    }
                    refused
                })
            })
            .collect();
        writers
            .into_iter()
            .flat_map(|writer| writer.join().unwrap())
            .collect()
    });
    let mut reasons = std::collections::BTreeMap::<&str, usize>::new();
    for (_, reason) in &refused {
        *reasons.entry(reason).or_default() += 1;
    }
    println!("{:?} for {FUNCTIONS} writes", started.elapsed());
    assert!(
        refused.is_empty(),
        "{} of {FUNCTIONS} writes were refused: {reasons:#?}",
        refused.len()
    );
}
