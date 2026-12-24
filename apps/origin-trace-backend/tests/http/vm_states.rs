//! The routes about the states of guest VMs, over HTTP and by contract: the replay
//! that has them is written here, and no recorded code runs.
use crate::support::{Server, assert_contract_response};
use serde_json::{Value, json};

#[path = "../support/vm_states.rs"]
mod guests;
#[path = "../support/vm_known.rs"]
mod known;
#[path = "../support/vm_shapes.rs"]
mod shapes;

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
    guests::write_replay(server.root.path(), &states);
    let listed = ask.get("", "?wait_ms=50", 200).await;
    let sites = listed["replays"][0]["sites"].as_array().unwrap();
    assert_eq!((sites.len(), sites[0]["steps"].clone()), (2, json!(610)));
    assert_eq!(
        [&sites[0]["most_steps"], &sites[1]["most_steps"]],
        [&Value::Null, &json!(4096)]
    );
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
    guests::write_replay(server.root.path(), &guests::register_machine(100).0);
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
    // The registers are a list, and only one value can be followed.
    let list = "?replay=1&step=90&cell=slots0";
    let refused = ask.get("/trace", list, 400).await;
    let why = refused["error"].as_str().unwrap();
    assert!(why.contains("many values"), "{why}");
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
    guests::write_replay(server.root.path(), &guests::reader_loop(30));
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
    guests::write_replay(
        server.root.path(),
        &guests::File(states.0[..states.0.len() / 2].to_vec()),
    );
    assert_eq!(ask.get("/machine", "?replay=1", 200).await["whole"], false);
    guests::write_replay(server.root.path(), &guests::File(b"no states".to_vec()));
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
async fn several_programs_with_calls_are_read_by_contract() {
    use known::{ADD, CALL, Code, END, GIVE, Guest, Holder, LESS, LOAD, Val, XOR};
    let server = Server::start().await;
    let ask = Asker(&server);
    let program = |rounds: i64, first: i64| -> Vec<Code> {
        let mut code: Vec<Code> = (0..8).map(|at| [LOAD, at, at * first + 3, 0]).collect();
        code.extend([
            [ADD, 1, 2, 3],
            [CALL, 5, 1, 15],
            [XOR, 2, 5, 1],
            [30, 6, 2, 3],
            [ADD, 0, 0, 4],
            [LESS, 0, 7, 8],
            [END, 0, 0, 0],
            [LOAD, 3, 5, 0],
            [XOR, 2, 0, 3],
            [GIVE, 2, 0, 0],
        ]);
        (code[0][2], code[4][2], code[7][2]) = (0, 1, rounds);
        code
    };
    let (first, second) = (program(40, 11), program(30, 7));
    let guest = Guest {
        registers: 8,
        holder: Holder::List,
        names_operation: true,
        frames: false,
        // What this one does cannot be found out.
        other: Box::new(|_, run, _, _| Val::Whole((run * run * 7919 % 100_003) as i64)),
    };
    let (states, steps) = guest.run(&[&first, &second, &first]);
    guests::write_replay(server.root.path(), &states);
    let machine = ask.get("/machine", "?replay=1", 200).await;
    assert_eq!(machine["verdict"], "vm", "{machine:#}");
    assert_eq!(
        [
            &machine["operation_offset"],
            &machine["other_offset"],
            &machine["passed_over"]
        ],
        [&json!(0), &Value::Null, &Value::Null]
    );
    let codes = machine["codes"].as_array().unwrap();
    assert_eq!(codes.len(), 2);
    let step = codes[1]["first_step"].as_u64().unwrap();
    assert_eq!(steps[step as usize].at, 0);
    let listing = ask.get("/program", "?replay=1&code=1", 200).await;
    assert_eq!(
        [&listing["code"], &listing["codes"]],
        [&json!(1), &json!(2)]
    );
    // It was 0 before, each time.
    let both = "maybe regs[1] = 10, or 10 + regs[1]";
    assert_eq!(listing["rows"][1]["does"], both);
    let at = |query: &str| format!("?replay=1&at=4&limit=9{query}");
    let both = ask.get("/steps", &at(""), 200).await;
    let own = ask.get("/steps", &at("&code=1"), 200).await;
    assert_eq!(
        [&both["rows"], &own["rows"]].map(|rows| rows.as_array().unwrap().len()),
        [3, 1]
    );
    assert_eq!(own["rows"][0]["code"], 1);
    assert!(own["rows"][0]["checks"].as_u64().unwrap() > 1);
    // Inside a call, what the caller held is another value.
    let inside = steps.iter().position(|step| step.depth == 1).unwrap();
    let state = ask
        .get("/at", &format!("?replay=1&step={}", inside + 1), 200)
        .await;
    assert_eq!(state["call"]["from"], json!(inside));
    let trace =
        |cell: &str, step: usize, more: &str| format!("?replay=1&cell={cell}&step={step}{more}");
    let given = ask
        .get("/trace", &trace("2%5B0%5D", inside + 1, ""), 200)
        .await;
    assert_eq!(given["rows"][0]["end"], "call", "{given:#}");
    let unread = steps.iter().position(|step| step.at == 11).unwrap();
    let uses = trace("2%5B2%5D", unread, "&direction=forward");
    let uses = ask.get("/trace", &uses, 200).await;
    assert_eq!(uses["first_unread"], json!(unread), "{uses:#}");
    // Someone who knows better says where the operation stands.
    let chosen = "?replay=1&operation_offset=2";
    let chosen = ask.get("/machine", chosen, 200).await;
    assert_eq!(chosen["operation_offset"], 2);
    for (route, query) in [
        ("/machine", "?replay=1&operation_offset=65"),
        ("/machine", "?replay=1&operation_offset=near"),
        ("/program", "?replay=1&code=2"),
        ("/steps", "?replay=1&code=1"),
    ] {
        ask.get(route, query, 400).await;
    }
    guests::write_replay(server.root.path(), &guests::register_machine(100).0);
    ask.get("/machine", "?replay=1&operation_offset=1", 422)
        .await;
}

#[tokio::test]
async fn searches_hold_up_nothing_and_end_when_nobody_waits_for_them() {
    let server = Server::start().await;
    let slow = shapes::many_lists((400, 1000), 10, 5000);
    guests::write_replay(server.root.path(), &slow);
    guests::write_replay_as(server.root.path(), 2, &guests::stack_machine(40).0);
    // Twice as many machines as there are reader slots, each a search of its own: the
    // cells behind the 400 lists are the numbers that move.
    let waiting: Vec<_> = (0..8)
        .map(|nth| {
            let route = format!(
                "/api/recording/states/machine?replay=1&position={}",
                400 + nth
            );
            let asked = server.client.get(format!("{}{route}", server.url)).send();
            tokio::spawn(asked)
        })
        .collect();
    let soon = std::time::Duration::from_secs(20);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let ask = Asker(&server);
    let listed = tokio::time::timeout(soon, ask.get("", "", 200)).await;
    let listed = listed.expect("the list waits for the searches");
    assert_eq!(listed["replays"].as_array().unwrap().len(), 2);
    assert!(waiting.iter().all(|one| !one.is_finished()));
    waiting.iter().for_each(|one| one.abort());
    let machine = tokio::time::timeout(soon, ask.get("/machine", "?replay=2", 200)).await;
    let machine = machine.expect("the searches go on although nobody waits for them");
    assert_eq!(machine["verdict"], "vm");
}

#[tokio::test]
async fn nothing_runs_before_it_is_confirmed_and_can() {
    // One of this checkout (make replay-program) is not for this test.
    let server =
        Server::start_with_args(&["--replay-program", "/nowhere/reb-replay"].map(String::from))
            .await;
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
            .contains("there is no /nowhere/reb-replay"),
        "{refused}"
    );
    let stopped = ask.act(json!({"action": "stop"}), 200).await;
    assert_eq!(
        (stopped["stopping"].clone(), stopped["job"].clone()),
        (json!(false), Value::Null)
    );
}
