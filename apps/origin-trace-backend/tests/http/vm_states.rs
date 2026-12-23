//! The routes about the states of guest VMs, over HTTP and by contract: the replay
//! that has them is written here, and no recorded code runs.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};

#[path = "../support/vm_states.rs"]
mod guests;

/// A replay that followed two dispatchers and came to the first of them.
fn write_replay(server: &Server, states: &guests::File) {
    let file = |name: &str, value: Value| {
        server.file(
            &format!("recording-replays/1/{name}"),
            value.to_string().as_bytes(),
        )
    };
    server.file("recording-replays/1/states.bin", &states.0);
    file(
        "run.json",
        json!({"schema": "reb-recording-replay-run-v1", "derived": true, "verdict": "matched", "stream": 1, "word": 7}),
    );
    let follow = json!({"site": {"source_sha256": "ab", "anchor_offset": 5}, "follow": true});
    file(
        "input-values.json",
        json!({"schema": "reb-replay-values-v1", "javascript": [follow, follow]}),
    );
    file(
        "replay.json",
        json!({"values": {"sites": [
            {"found": true, "offset": 7, "states": 610, "followed": 610, "left_out": 0, "problem": ""},
            {"found": false, "offset": 0, "states": 0, "followed": 0, "left_out": 0, "problem": "the script never ran"},
        ]}}),
    );
}

struct Asker<'a>(&'a Server);

impl Asker<'_> {
    /// The answer to one route, which has to be as the contract says.
    async fn get(&self, route: &str, query: &str, status: u16) -> Value {
        let route = format!("/api/recording/states{route}");
        let response = self.0.get(&format!("{route}{query}")).await;
        serde_json::from_slice(&assert_contract_response(response, "get", &route, status).await)
            .unwrap()
    }

    async fn act(&self, body: Value, status: u16) -> Value {
        let route = "/api/recording/states/actions";
        let response = self
            .0
            .client
            .post(format!("{}{route}", self.0.url))
            .json(&body)
            .send()
            .await
            .unwrap();
        serde_json::from_slice(&assert_contract_response(response, "post", route, status).await)
            .unwrap()
    }
}

#[tokio::test]
async fn a_machine_is_read_from_its_replay_by_contract() {
    let server = Server::start().await;
    let ask = Asker(&server);
    let empty = ask.get("", "", 200).await;
    assert_eq!(
        (empty["replays"].clone(), empty["job"].clone()),
        (json!([]), Value::Null)
    );
    assert_eq!(empty["tools"]["ready"], false, "{empty:#}");

    let (states, steps, _) = guests::stack_machine(40);
    write_replay(&server, &states);
    let listed = ask.get("", "?wait_ms=50", 200).await;
    let sites = listed["replays"][0]["sites"].as_array().unwrap();
    assert_eq!((sites.len(), sites[0]["steps"].clone()), (2, json!(610)));
    assert_eq!(
        (sites[0]["problem"].clone(), sites[1]["problem"].clone()),
        (Value::Null, json!("the script never ran"))
    );

    let machine = ask.get("/machine", "?replay=1", 200).await;
    assert_eq!(
        (machine["verdict"].clone(), machine["sure"].clone()),
        (json!("vm"), json!("strong"))
    );
    assert_eq!(machine["replay"]["verdict"], "matched");
    let short = ask.get("/machine", "?replay=1&site=0&limit=2", 200).await;
    assert_eq!(short["operations"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(short["operations"]["total"], 10);
    let program = ask.get("/program", "?replay=1&limit=8", 200).await;
    let next = program["next_at"].as_i64().unwrap();
    let rest = ask
        .get("/program", &format!("?replay=1&from={next}"), 200)
        .await;
    assert_eq!(rest["rows"][0]["at"], next);
    let page = ask
        .get("/steps", "?replay=1&limit=2&operation=8", 200)
        .await;
    let next = page["next_step"].as_u64().unwrap();
    let more = ask
        .get(
            "/steps",
            &format!("?replay=1&limit=2&operation=8&step={next}"),
            200,
        )
        .await;
    assert!(more["rows"][0]["step"].as_u64().unwrap() >= next);
    ask.get("/steps", "?replay=1&at=13&limit=3", 200).await;
    ask.get("/steps", "?replay=1&writes=3%5B0%5D", 200).await;
    let state = ask
        .get("/at", "?replay=1&step=60&compare_with=20&items=4", 200)
        .await;
    assert_eq!(
        (state["step"].clone(), state["compared_with"].clone()),
        (json!(60), json!(20))
    );
    ask.get("/at", "?replay=1&step=0", 200).await;
    let value = ask.get("/value", "?replay=1&step=60&cell=3", 200).await;
    assert_eq!(
        (value["kind"].clone(), value["total"].clone()),
        (json!("list"), json!(2))
    );
    ask.get("/value", "?replay=1&step=60&cell=1", 200).await;
    ask.get(
        "/trace",
        &format!("?replay=1&step={}&cell=3%5B0%5D&limit=20", steps - 1),
        200,
    )
    .await;
    ask.get(
        "/trace",
        "?replay=1&step=20&cell=3%5B0%5D&direction=forward",
        200,
    )
    .await;
    ask.get(
        "/pictures",
        "?replay=1&cells=0,1,2,3,3%5B1%5D&columns=30",
        200,
    )
    .await;
    // The researcher can say what the position is.
    let chosen = ask
        .get("/machine", "?replay=1&position=1&program=0", 200)
        .await;
    assert_eq!(
        (chosen["sure"].clone(), chosen["position"].clone()),
        (json!("unsure"), json!("1"))
    );
    let wrong = ask.get("/machine", "?replay=1&position=4", 200).await;
    assert_eq!(
        (wrong["verdict"].clone(), wrong["position"].clone()),
        (json!("none"), Value::Null)
    );
    assert!(
        wrong["note"].as_str().unwrap().contains("what you chose"),
        "{wrong:#}"
    );

    for (route, query, status) in [
        ("/machine", "?replay=1&site=1", 422),
        ("/machine", "?replay=2", 404),
        ("/machine", "", 400),
        ("/machine", "?replay=1&other=1", 400),
        ("/machine", "?replay=1&position=77", 422),
        ("/steps", "?replay=1&step=610", 400),
        ("/steps", "?replay=1&operation=1&at=3", 400),
        ("/steps", "?replay=1&operation=nothing", 400),
        ("/at", "?replay=1", 400),
        ("/value", "?replay=1&step=1&cell=here", 400),
        ("/trace", "?replay=1&step=1&cell=1&direction=up", 400),
        ("/pictures", "?replay=1&cells=1&from=9&to=3", 400),
    ] {
        ask.get(route, query, status).await;
    }
}

#[tokio::test]
async fn a_machine_in_webassembly_and_a_loop_that_is_none_are_read_by_contract() {
    let server = Server::start().await;
    let ask = Asker(&server);
    write_replay(&server, &guests::register_machine(100).0);
    let machine = ask.get("/machine", "?replay=1", 200).await;
    assert_eq!(
        (machine["language"].clone(), machine["verdict"].clone()),
        (json!("webassembly"), json!("vm"))
    );
    for (route, query) in [
        ("/program", ""),
        ("/steps", "&limit=1000"),
        ("/at", "&step=90"),
        ("/value", "&step=90&cell=slots0"),
        ("/value", "&step=90&cell=1%401024"),
        ("/value", "&step=90&cell=1&offset=4096&limit=40"),
        ("/trace", "&step=90&cell=1%404100"),
        ("/pictures", "&cells=slots0,0,1%401024"),
    ] {
        ask.get(route, &format!("?replay=1{query}"), 200).await;
    }
    let chosen = ask.get("/machine", "?replay=1&position=0", 200).await;
    assert_eq!(
        (chosen["verdict"].clone(), chosen["position"].clone()),
        (json!("vm"), json!("0"))
    );
    let wrong = ask
        .get("/machine", "?replay=1&position=1%404100", 200)
        .await;
    assert_eq!(wrong["verdict"], "none", "{wrong:#}");
    ask.get("/machine", "?replay=1&position=0&program=1", 422)
        .await;
    // Another file in the same place is read anew.
    write_replay(&server, &guests::reader_loop(30));
    let machine = ask.get("/machine", "?replay=1", 200).await;
    assert_eq!(
        (machine["verdict"].clone(), machine["position"].clone()),
        (json!("none"), Value::Null)
    );
    for (route, query) in [
        ("/program", ""),
        ("/steps", ""),
        ("/at", "&step=9"),
        ("/trace", "&step=9&cell=1"),
    ] {
        ask.get(route, &format!("?replay=1{query}"), 200).await;
    }
    // Half a file is one whose replay was stopped, and other bytes are damage.
    let (states, ..) = guests::stack_machine(40);
    write_replay(
        &server,
        &guests::File(states.0[..states.0.len() / 2].to_vec()),
    );
    assert_eq!(ask.get("/machine", "?replay=1", 200).await["whole"], false);
    write_replay(&server, &guests::File(b"no states".to_vec()));
    let refused = ask.get("/machine", "?replay=1", 422).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("does not start as"),
        "{refused}"
    );
}

#[tokio::test]
async fn nothing_runs_before_it_is_confirmed_and_can() {
    let server = Server::start().await;
    let ask = Asker(&server);
    let refused = ask.act(json!({"action": "start"}), 400).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("confirm_offline_execution")
    );
    ask.act(
        json!({"action": "start", "confirm_offline_execution": true, "speed": 1}),
        400,
    )
    .await;
    ask.act(
        json!({"action": "start", "confirm_offline_execution": true, "most_steps": 0}),
        400,
    )
    .await;
    ask.act(json!({"action": "start", "confirm_offline_execution": true, "dispatcher": {"kind": "wasm"}}), 400).await;
    ask.act(json!({"action": "pause"}), 400).await;
    // The program is not part of a checkout, and says so.
    let refused = ask
        .act(
            json!({"action": "start", "confirm_offline_execution": true}),
            409,
        )
        .await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("REB_REPLAY_PROGRAM"),
        "{refused}"
    );
    let stopped = ask.act(json!({"action": "stop"}), 200).await;
    assert_eq!(
        (stopped["stopping"].clone(), stopped["job"].clone()),
        (json!(false), Value::Null)
    );
}
