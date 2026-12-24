//! What is found in a run is checked against a machine that is known: the guests of
//! tests/support/vm_states.rs, which say themselves what they came to.
use super::{
    finder::{Chosen, Sure, Verdict, What},
    guests::{self, REGISTERS},
    machine, model,
    view::{Open, Wanted},
};
use serde_json::{Value as Json, json};

mod claims;
mod doubts;
mod limits;
mod shapes;

fn open(file: &guests::File) -> Open {
    Open::new(
        machine::read(file.0.as_slice(), 0).unwrap().unwrap(),
        Chosen::default(),
    )
}

/// The operations of an answer as `op: what it does`.
fn does(rows: &Json) -> Vec<String> {
    let row = |row: &Json| {
        format!(
            "{}: {}",
            row["op"].as_str().unwrap(),
            row["does"].as_str().unwrap_or("-")
        )
    };
    rows.as_array().unwrap().iter().map(row).collect()
}

fn role(answer: &Json, role: &str) -> Json {
    let rows = answer["roles"].as_array().unwrap();
    rows.iter()
        .find(|row| row["role"] == role)
        .cloned()
        .unwrap_or_else(|| panic!("no {role} in {rows:?}"))
}

#[test]
fn a_stack_machine_is_read_as_the_program_it_runs() {
    let (file, steps, end) = guests::stack_machine(40);
    let open = open(&file);
    let answer = open.overview(100);
    assert_eq!(
        (answer["verdict"].clone(), answer["sure"].clone()),
        (json!("vm"), json!("strong"))
    );
    assert_eq!(
        (answer["steps"].clone(), answer["position"].clone()),
        (json!(steps), json!("1"))
    );
    for (what, name) in [
        ("program", "code"),
        ("position", "pc"),
        ("stack", "stack"),
        ("variables", "vars"),
        ("counter", "ticks"),
    ] {
        assert_eq!(role(&answer, what)["name"], name);
    }
    let program = open.program(0, None, 100).unwrap();
    let wanted = "0: top = 7
1: vars[0] = top
0: top = 0
1: vars[1] = top
2: top = vars[1]
0: top = 40
5: maybe top = next < top ? 1 : 0, or next !== top ? 1 : 0
7: go to 34 if !top
2: top = vars[0]
2: top = vars[1]
8: top = next ^ top
0: top = 31
4: top = Math.imul(next, top)
1: vars[0] = top
2: top = vars[1]
0: top = 1
3: maybe top = next + top, or (next + top) & 255
1: vars[1] = top
6: go to 8
2: top = vars[0]
9: -";
    assert_eq!(does(&program["rows"]).join("\n"), wanted);
    // The loop's test ran once more than its body.
    let at = |at: i64| {
        program["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["at"] == at)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (at(13)["runs"].clone(), at(15)["runs"].clone()),
        (json!(41), json!(40))
    );
    assert_eq!(at(13)["next"], json!([15, 34]));
    let last = open.state(steps - 1, None, 8).unwrap();
    let vars = last["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "vars")
        .unwrap();
    assert_eq!(vars["items"][0]["value"], end.to_string());
}

#[test]
fn a_value_that_moves_within_the_stack_is_told_by_its_places() {
    #[rustfmt::skip]
    let code = [
        0, 7, 1, 0,               // vars[0] = 7
        0, 0, 1, 1,               // vars[1] = 0
        2, 1, 0, 60, 5, 7, 33,    // go to 33 if not vars[1] < 60
        2, 0, 10, 4, 2, 1, 8, 1, 0, // vars[0] = vars[0] * vars[0] ^ vars[1]
        2, 1, 0, 1, 3, 1, 1,      // vars[1] = vars[1] + 1
        6, 8, 2, 0, 9,
    ];
    let open = open(&guests::stack_program(&code).0);
    let program = open.program(0, Some(17), 2).unwrap();
    assert_eq!(
        does(&program["rows"]),
        ["10: stack[1] = top", "4: top = Math.imul(next, top)"]
    );
}

#[test]
fn numbers_are_written_as_a_page_writes_them() {
    let numbers = [1e21, -1.5e300, 1e20, 0.000001, 1e-7, 2.9355e-308, 0.5, -0.0];
    assert_eq!(
        numbers.map(model::number_words),
        [
            "1e+21",
            "-1.5e+300",
            "100000000000000000000",
            "0.000001",
            "1e-7",
            "2.9355e-308",
            "0.5",
            "-0"
        ]
    );
}

#[test]
fn a_program_is_paged_by_its_places() {
    let open = open(&guests::stack_machine(40).0);
    let first = open.program(0, None, 8).unwrap();
    assert_eq!(
        (first["total"].clone(), first["next_at"].clone()),
        (json!(21), json!(15))
    );
    let rest = open.program(0, first["next_at"].as_i64(), 100).unwrap();
    assert_eq!(
        (
            rest["rows"].as_array().unwrap().len(),
            rest["next_at"].clone()
        ),
        (13, Json::Null)
    );
    assert_eq!(open.program(0, Some(1000), 100).unwrap()["rows"], json!([]));
}

#[test]
fn a_value_is_followed_back_to_the_numbers_of_the_program() {
    let open = open(&guests::stack_machine(40).0);
    let writes = open.steps(0, 2, &Wanted::Writes("3[0]".into())).unwrap();
    let second = writes["rows"][1]["step"].as_u64().unwrap() as u32;
    let trace = open.trace("3[0]", second + 1, false, 100).unwrap();
    // vars[0] = (7 ^ 0) * 31.
    assert_eq!(
        (trace["of"]["value"].clone(), trace["unfinished"].clone()),
        (json!("217"), json!(0))
    );
    let rows = trace["rows"].as_array().unwrap();
    let ends: Vec<(&str, &str)> = rows
        .iter()
        .filter_map(|row| Some((row["end"].as_str()?, row["value"].as_str().unwrap())))
        .collect();
    assert_eq!(
        ends,
        [("constant", "31"), ("constant", "7"), ("constant", "0")]
    );
    let full = open.trace("3[0]", second + 1, false, 3).unwrap();
    assert!(full["unfinished"].as_u64().unwrap() > 0);
    assert_eq!(full["rows"][2]["end"], "not_followed");

    let uses = open.trace("3[0]", second + 1, true, 100).unwrap();
    assert_eq!(does(&uses["rows"]), ["2: top = vars[0]"]);
    assert_eq!(
        uses["written_over_by"].as_u64().unwrap(),
        u64::from(second) + 15
    );
}

#[test]
fn steps_are_found_by_what_ran_where_and_what_it_wrote() {
    let (file, steps, _) = guests::stack_machine(40);
    let open = open(&file);
    let all = open.steps(5, 3, &Wanted::All).unwrap();
    assert_eq!(
        (all["rows"][0]["step"].clone(), all["next_step"].clone()),
        (json!(5), json!(8))
    );
    let xors = open.steps(0, 100, &Wanted::Op("8".into())).unwrap();
    assert_eq!(
        (
            xors["rows"].as_array().unwrap().len(),
            xors["next_step"].clone()
        ),
        (40, Json::Null)
    );
    let here = open.steps(0, 100, &Wanted::Place(13, None)).unwrap();
    let here = here["rows"].as_array().unwrap();
    let jumped: Vec<bool> = here
        .iter()
        .map(|row| row["jumped"].as_bool().unwrap())
        .collect();
    assert!(jumped.len() == 41 && jumped[40] && !jumped[..40].contains(&true));
    assert_eq!(
        (here[0]["does"].clone(), here[40]["does"].clone()),
        (json!("go to 34 if !top"), json!("go to 34 if !top"))
    );
    let writes = open.steps(0, 100, &Wanted::Writes("3[1]".into())).unwrap();
    // The first one wrote the 0 that was there already.
    assert_eq!(writes["rows"].as_array().unwrap().len(), 40);
    let last = open.steps(steps - 1, 5, &Wanted::All).unwrap();
    assert_eq!(
        (
            last["rows"].as_array().unwrap().len(),
            last["next_step"].clone()
        ),
        (1, Json::Null)
    );
    assert!(open.steps(steps, 5, &Wanted::All).is_err());
    assert!(open.steps(0, 5, &Wanted::Op("77".into())).is_err());
    assert!(open.steps(0, 5, &Wanted::Writes("99[1]".into())).is_err());
}

#[test]
fn the_steps_that_wrote_a_list_are_those_of_all_its_items() {
    let many = |open: &Open, id: &str| {
        let page = open.steps(0, 100_000, &Wanted::Writes(id.into())).unwrap();
        let rows = page["rows"].as_array().unwrap().clone();
        assert!(page["next_step"].is_null());
        rows.iter()
            .map(|row| row["step"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    let machine = open(&guests::stack_machine(40).0);
    // The loop writes vars[0] and vars[1] once a turn, and both once before it. The
    // first write of vars[1] left the 0 that was there.
    let (first, second) = (many(&machine, "3[0]"), many(&machine, "3[1]"));
    let mut both = [first, second].concat();
    both.sort_unstable();
    assert_eq!(many(&machine, "3"), both);
    // A page ends where the next one begins.
    let page = machine.steps(0, 3, &Wanted::Writes("3".into())).unwrap();
    assert_eq!(page["rows"].as_array().unwrap().len(), 3);
    let next = page["next_step"].as_u64().unwrap() as u32;
    let rest = machine.steps(next, 1, &Wanted::Writes("3".into())).unwrap();
    assert_eq!(rest["rows"][0]["step"], both[3]);
    // The registers of a machine in WebAssembly lie in its memory.
    let (file, steps, _) = guests::register_machine(100);
    let machine = open(&file);
    let state = machine.state(steps - 1, None, 64).unwrap();
    let rows = state["rows"].as_array().unwrap();
    let slots = rows.iter().find(|row| row["id"] == "slots0").unwrap();
    let mut each: Vec<u64> = slots["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| many(&machine, item["id"].as_str().unwrap()))
        .collect();
    each.sort_unstable();
    each.dedup();
    assert!(!each.is_empty());
    assert_eq!(many(&machine, "slots0"), each);
}

#[test]
fn a_state_says_what_is_new_since_another() {
    let open = open(&guests::stack_machine(40).0);
    let row = |state: &Json, name: &str| {
        state["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()
            .clone()
    };
    // The step behind `vars[0] = top`.
    let step = open.steps(0, 1, &Wanted::Writes("3[0]".into())).unwrap()["rows"][0]["step"]
        .as_u64()
        .unwrap() as u32
        + 1;
    let state = open.state(step, None, 8).unwrap();
    let vars = row(&state, "vars");
    let first = &vars["items"][0];
    assert_eq!(
        (
            first["changed"].clone(),
            first["was"].clone(),
            first["value"].clone()
        ),
        (json!(true), json!("0"), json!("7"))
    );
    assert_eq!(vars["items"][1]["changed"], false);
    assert_eq!(first["set_by"], step - 1);
    assert_eq!(state["before"]["does"], "vars[0] = top");
    // The same place one round later, against this one.
    let later = open.state(step + 40, Some(step), 8).unwrap();
    assert_eq!(
        (
            later["compared_with"].clone(),
            row(&later, "vars")["items"][0]["was"].clone()
        ),
        (json!(step), json!("7"))
    );
    assert!(open.state(0, None, 8).unwrap()["before"].is_null());
}

#[test]
fn a_register_machine_in_webassembly_is_read_as_the_program_it_runs() {
    let (file, steps, end) = guests::register_machine(100);
    let open = open(&file);
    let answer = open.overview(100);
    assert_eq!(
        (answer["verdict"].clone(), answer["sure"].clone()),
        (json!("vm"), json!("strong"))
    );
    let registers = role(&answer, "registers");
    assert_eq!(
        (registers["from"].clone(), registers["slot_bytes"].clone()),
        (json!(REGISTERS), json!(4))
    );
    assert_eq!(role(&answer, "program")["from"], guests::PROGRAM);
    let program = does(&open.program(0, None, 100).unwrap()["rows"]);
    assert_eq!(
        program[4..12],
        [
            "2: registers[1] = registers[1] ^ registers[2]",
            "3: registers[1] = registers[1] * registers[4]",
            "0: registers[6] = 13",
            "1: registers[7] = registers[1] + registers[6]",
            "2: registers[6] = registers[7] ^ registers[2]",
            "3: registers[7] = registers[6] * registers[4]",
            "1: registers[1] = registers[7] + registers[2]",
            "4: go to 1080 if registers[6] < registers[1]",
        ]
    );
    // A register is a cell of the memory, by its address.
    let one = format!("1@{}", REGISTERS + 4);
    let value = open.look(&one, steps - 1, 0, 8).unwrap();
    assert_eq!(value["value"], (end as u32).to_string());
    let trace = open.trace(&one, steps - 1, false, 200).unwrap();
    assert_eq!(
        trace["rows"][0]["does"],
        "registers[1] = registers[1] ^ registers[0]"
    );
}

#[test]
fn a_loop_over_a_text_is_not_a_machine() {
    let open = open(&guests::reader_loop(30));
    let answer = open.overview(100);
    assert_eq!(
        (answer["verdict"].clone(), answer["position"].clone()),
        (json!("none"), Json::Null)
    );
    assert!(
        answer["note"]
            .as_str()
            .unwrap()
            .contains("a loop goes over data")
    );
    // Its states can be read all the same.
    assert_eq!(
        open.state(40, None, 8).unwrap()["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_researcher_can_say_what_the_position_is() {
    let file = guests::reader_loop(30);
    let machine = machine::read(file.0.as_slice(), 0).unwrap().unwrap();
    let position = model::parse_id(&machine, "1").unwrap();
    let program = model::parse_id(&machine, "0").unwrap().0;
    let open = Open::new(
        machine,
        Chosen {
            position: Some(position),
            program: Some(program),
            offset: None,
        },
    );
    assert!(matches!(open.model.verdict().0, Verdict::Vm(Sure::Unsure)));
    assert!(
        open.rows
            .iter()
            .any(|row| row.what == What::Position && row.name == "i")
    );
}

#[test]
fn pictures_have_a_column_for_each_part_of_the_run() {
    let (file, steps, _) = guests::stack_machine(40);
    let open = open(&file);
    let answer = open
        .pictures(&["1", "2", "3", "0", "3[1]"], 0, steps - 1, 20)
        .unwrap();
    let kinds: Vec<&str> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["line", "height", "slots", "cover", "line"]);
    assert_eq!(answer["rows"][0]["high"].as_array().unwrap().len(), 20);
    assert!(open.pictures(&["1"], 5, 4, 20).is_err() && open.pictures(&["77"], 0, 4, 20).is_err());
}

/// How long the parts take on a long run. Not run on its own: `STEPS` says how long.
#[test]
#[ignore]
fn a_long_run() {
    let rounds =
        std::env::var("STEPS").map_or(1_000_000, |steps| steps.parse::<i64>().unwrap()) / 15;
    let (file, steps, _) = guests::stack_machine(rounds);
    let time = |what: &str, work: &mut dyn FnMut()| {
        let began = std::time::Instant::now();
        work();
        println!("{what}: {:?}", began.elapsed());
    };
    println!("{steps} steps in {} bytes", file.0.len());
    let mut machine = None;
    time("read", &mut || {
        machine = machine::read(file.0.as_slice(), 0).unwrap()
    });
    let mut open = None;
    time("find", &mut || {
        open = Some(Open::new(machine.take().unwrap(), Chosen::default()))
    });
    let open = open.unwrap();
    time("overview", &mut || drop(open.overview(100)));
    time("overview again", &mut || drop(open.overview(100)));
    time("state", &mut || {
        drop(open.state(steps / 2, None, 64).unwrap())
    });
    time("steps", &mut || {
        drop(open.steps(steps / 2, 100, &Wanted::All).unwrap())
    });
    time("rare operation", &mut || {
        drop(open.steps(0, 100, &Wanted::Op("9".into())).unwrap())
    });
    time("trace", &mut || {
        drop(open.trace("3[0]", steps - 1, false, 1000).unwrap())
    });
    time("pictures", &mut || {
        drop(
            open.pictures(&["0", "1", "2", "3", "4"], 0, steps - 1, 1000)
                .unwrap(),
        )
    });
}
