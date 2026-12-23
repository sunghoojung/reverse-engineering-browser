//! What is said of a run against what happened in it, step by step. What cannot be
//! known has to say so.
use super::{open, role};
use crate::vm_state::{
    finder::Chosen,
    known::{
        ADD, CALL, Code, END, GIVE, Guest, Holder, LEAP, LESS, LOAD, MULTIPLY, Random, Recorder,
        Step, Val, XOR, in_turns, json_reader, json_text, no_other, plain, random_program,
        wasm_guest,
    },
    machine,
    view::{Open, Wanted},
};
use serde_json::{Value as Json, json};

/// A guest with sixteen registers in a list that calls the interpreter again.
fn guest<'a>(other: impl FnMut(i64, u64, &Val, &Val) -> Val + 'a) -> Guest<'a> {
    Guest {
        registers: 16,
        holder: Holder::List,
        names_operation: true,
        frames: false,
        other: Box::new(other),
    }
}

fn row(open: &Open, step: usize) -> Json {
    let mut answer = open.steps(step as u32, 1, &Wanted::All).unwrap();
    answer["rows"][0].take()
}

fn is_sure(open: &Open) -> bool {
    let answer = open.overview(0);
    answer["verdict"] == "vm" && answer["sure"] != "unsure"
}

/// Steps whose operation, place or program is not what it was.
fn wrong_places(open: &Open, steps: &[Step], programs: &[&[Code]]) -> usize {
    let wrong = |(nth, step): &(usize, &Step)| {
        let row = row(open, *nth);
        let op = programs[step.program][step.at][0].to_string();
        row["op"] != json!(op) || row["at"] != json!(4 * step.at)
    };
    steps.iter().enumerate().step_by(7).filter(wrong).count()
}

/// A loop over `body`, with registers 13 to 15 for its count, and what is behind it.
fn looped(rounds: i64, body: &[Code], behind: &[Code]) -> Vec<Code> {
    let mut code: Vec<Code> = (0..13).map(|at| [LOAD, at, at * 37 % 91 + 3, 0]).collect();
    code.extend([[LOAD, 13, 0, 0], [LOAD, 14, rounds, 0], [LOAD, 15, 1, 0]]);
    code.extend_from_slice(body);
    code.extend([[ADD, 13, 13, 15], [LESS, 13, 14, 16]]);
    code.extend_from_slice(behind);
    code.push([END, 0, 0, 0]);
    code
}

#[test]
fn the_operation_is_the_right_number_when_there_are_more_of_them_than_registers() {
    for (body, rounds, operations, registers) in [(80, 30, 30, 16), (300, 14, 60, 32)] {
        for seed in 1..=3 {
            let mut random = Random::new(seed);
            let mut code = random_program(&mut random, (body, rounds), operations, registers);
            code.push([END, 0, 0, 0]);
            let run = Guest {
                registers: registers as usize,
                names_operation: false,
                ..guest(plain)
            };
            let (file, steps) = run.run(&[&code]);
            let open = open(&file);
            let wrong = wrong_places(&open, &steps, &[&code]);
            assert!(
                wrong == 0 || !is_sure(&open),
                "{wrong} of {} at {body} {operations} {registers} {seed}: {:#}",
                steps.len() / 7,
                open.overview(3)
            );
            assert_eq!(wrong, 0, "{:#}", open.overview(3));
        }
    }
}

#[test]
fn a_researcher_can_say_where_the_operation_is() {
    let code = looped(40, &[[ADD, 1, 2, 13], [XOR, 2, 1, 5]], &[]);
    let (file, steps) = guest(no_other).run(&[&code]);
    let chosen = |offset| Chosen {
        offset: Some(offset),
        ..Chosen::default()
    };
    let read = |chosen| {
        let machine = machine::read(file.0.as_slice(), 0).unwrap().unwrap();
        Open::new(machine, chosen)
    };
    assert_eq!(row(&read(chosen(0)), 20)["at"], json!(4 * steps[20].at));
    assert_eq!(row(&read(chosen(2)), 20)["at"], json!(4 * steps[20].at + 2));
    let offsets = |chosen| {
        let answer = read(chosen).overview(1);
        [
            answer["operation_offset"].clone(),
            answer["other_offset"].clone(),
        ]
    };
    assert_eq!(offsets(Chosen::default()), [json!(0), Json::Null]);
    assert_eq!(offsets(chosen(2)), [json!(2), Json::Null]);
}

#[test]
fn an_operation_that_can_be_two_numbers_is_said_to_be_unsure() {
    // Hardly any instruction can be understood, so only how the values move is left.
    let mut random = Random::new(9);
    let mut below = |most| random.below(most) as i64;
    let body: Vec<Code> = (0..60)
        .map(|_| [20 + below(30), below(4), below(16), below(16)])
        .collect();
    let code = looped(20, &body, &[]);
    let mut noise = Random::new(3);
    let (file, _) = guest(|_, _, _, _| Val::Whole(noise.below(1 << 40) as i64)).run(&[&code]);
    let machine = machine::read(file.0.as_slice(), 0).unwrap().unwrap();
    let answer = Open::new(machine, Chosen::default()).overview(1);
    let (taken, other) = (&answer["operation_offset"], &answer["other_offset"]);
    assert_eq!(answer["sure"], "unsure", "{answer:#}");
    assert!(taken.is_i64() && other.is_i64() && taken != other);
    assert!([taken, other].contains(&&json!(0)), "one of them is right");
    let note = answer["note"].as_str().unwrap();
    assert!(
        note.contains("The operation can be ") && note.contains(" or "),
        "{note}"
    );
    // Whoever says which it is does not make the rest of it known.
    let machine = machine::read(file.0.as_slice(), 0).unwrap().unwrap();
    let chosen = Chosen {
        offset: other.as_i64(),
        ..Chosen::default()
    };
    let answer = Open::new(machine, chosen).overview(1);
    assert_eq!(answer["sure"], "unsure");
    let roles = answer["roles"].as_array().unwrap();
    assert!(
        roles.iter().all(|role| role["sure"] == "unsure"),
        "{roles:#?}"
    );
}

#[test]
fn programs_that_take_turns_are_told_apart() {
    let programs: Vec<Vec<Code>> = (0..3)
        .map(|seed| {
            let mut code = random_program(&mut Random::new(40 + seed), (10, 8), 3, 16);
            code.push([END, 0, 0, 0]);
            code
        })
        .collect();
    let [a, b, c] = [0, 1, 2].map(|nth| programs[nth].as_slice());
    let turns = [a, b, a, b, c, a, b, c];
    let (file, steps) = guest(no_other).run(&turns);
    let open = open(&file);
    let answer = open.overview(100);
    assert_eq!(
        [&answer["verdict"], &answer["sure"]],
        ["vm", "strong"],
        "{answer:#}"
    );
    let codes = answer["codes"].as_array().unwrap();
    assert_eq!(codes.len(), 3);
    let lengths: Vec<&Json> = codes.iter().map(|one| &one["length"]).collect();
    assert_eq!(
        lengths,
        [a, b, c].map(|one| json!(4 * one.len())).each_ref()
    );
    assert_eq!(wrong_places(&open, &steps, &turns), 0);
    // Each has a listing of its own, and a step says which one it ran.
    let first = |code: usize| codes[code]["first_step"].as_u64().unwrap() as usize;
    for (nth, code) in [a, b, c].into_iter().enumerate() {
        let rows = open.program(nth as u32, None, 1000).unwrap()["rows"].take();
        for line in rows.as_array().unwrap() {
            let at = line["at"].as_u64().unwrap() as usize / 4;
            assert_eq!(line["op"], code[at][0].to_string());
        }
        assert_eq!(row(&open, first(nth))["code"], json!(nth));
    }
    assert!(
        open.program(3, None, 10)
            .unwrap_err()
            .contains("3 programs")
    );
    // An end leads into the program that runs next.
    let end = |turn: usize| steps.iter().rposition(|step| step.program == turn).unwrap();
    assert_eq!(row(&open, end(3))["does"], "goes to 0 of program 2");
}

#[test]
fn runs_that_take_turns_in_one_place_are_read_as_if_alone() {
    let program = |seed| {
        let mut code = random_program(&mut Random::new(seed), (10, 12), 3, 16);
        code.push([END, 0, 0, 0]);
        code
    };
    let (one, other) = (program(40), program(41));
    let says = |[op, a, b, c]: Code| match op {
        LOAD => Some(format!("regs[{a}] = {b}")),
        ADD => Some(format!("regs[{a}] = regs[{b}] + regs[{c}]")),
        XOR => Some(format!("regs[{a}] = regs[{b}] ^ regs[{c}]")),
        MULTIPLY => Some(format!("regs[{a}] = Math.imul(regs[{b}], regs[{c}])")),
        _ => None,
    };
    for (second, every) in [
        (&other, 7),
        (&other, 20),
        (&one, 20),
        (&one, 60),
        (&other, 1),
    ] {
        let programs = [one.as_slice(), second.as_slice()];
        let runs = programs.map(|code| guest(no_other).run(&[code]).1);
        let (file, steps) = in_turns(&programs, &runs, false, || every);
        let open = open(&file);
        let answer = open.overview(0);
        let (mut known, mut turns) = (0, 0);
        for (nth, step) in steps.iter().enumerate() {
            let row = row(&open, nth);
            let Some(says) = says(programs[step.program][step.at]) else {
                continue;
            };
            let turn = steps
                .get(nth + 1)
                .is_some_and(|next| next.program != step.program);
            turns += usize::from(turn);
            if row["understood"] == true {
                known += 1;
                assert_eq!(row["does"], says, "{row:#}");
            }
        }
        if every == 1 {
            // The place and what an instruction left are never of one run.
            assert!(!is_sure(&open) && known == 0, "{answer:#}");
            continue;
        }
        assert!(is_sure(&open), "{answer:#}");
        assert_eq!(wrong_places(&open, &steps, &programs), 0);
        let own = steps
            .iter()
            .filter(|step| says(programs[step.program][step.at]).is_some());
        assert!(
            known * 20 >= (own.count() - turns) * 17,
            "{known} at {every}, {turns}"
        );
    }
}

#[test]
fn an_instruction_that_is_taken_whole_before_the_choice_is_read() {
    let mut one = random_program(&mut Random::new(40), (10, 12), 3, 16);
    one.push([END, 0, 0, 0]);
    // The other program is the same but for one number.
    let mut other = one.clone();
    other[0][2] += 1;
    let programs = [one.as_slice(), other.as_slice()];
    let runs = programs.map(|code| guest(no_other).run(&[code]).1);
    let (file, steps) = in_turns(&programs, &runs, true, || 12);
    let open = open(&file);
    let answer = open.overview(0);
    assert_eq!(
        [
            &answer["verdict"],
            &answer["sure"],
            &answer["operation_offset"]
        ],
        [&json!("vm"), &json!("strong"), &json!(-4)],
        "{answer:#}"
    );
    let codes = answer["codes"].as_array().unwrap();
    let ran = codes.iter().map(|code| code["steps"].as_u64().unwrap());
    let both = runs.each_ref().map(|run| run.len() as u64);
    assert_eq!(ran.collect::<Vec<_>>(), both, "{answer:#}");
    let left = role(&answer, "counter");
    assert_eq!(
        [&left["name"], &left["sure"]],
        ["left", "likely"],
        "{left:#}"
    );
    let (mut known, mut turns) = (0, 0);
    for (nth, step) in steps.iter().enumerate() {
        let row = row(&open, nth);
        let op = programs[step.program][step.at][0].to_string();
        assert_eq!(
            [&row["op"], &row["code"]],
            [&json!(op), &json!(step.program)]
        );
        known += usize::from(row["understood"] == true);
        let next = steps.get(nth + 1);
        turns += usize::from(next.is_some_and(|next| next.program != step.program));
        for wrote in row["wrote"].as_array().unwrap() {
            // A program that comes is no result of the instruction before.
            assert!(
                !wrote["name"].as_str().unwrap().starts_with("code"),
                "{row:#}"
            );
        }
    }
    assert!(
        known * 10 >= (steps.len() - turns) * 9,
        "{known} {turns} {}",
        steps.len()
    );
}

/// What each operation of the next test says, for registers `a`, `b` and `c`.
fn converted([op, a, b, c]: Code) -> Option<String> {
    let right = match op {
        LOAD => format!("{b}"),
        ADD => format!("regs[{b}] + regs[{c}]"),
        XOR => format!("regs[{b}] ^ regs[{c}]"),
        MULTIPLY => format!("Math.imul(regs[{b}], regs[{c}])"),
        21 => format!("regs[{b}] | 0"),
        22 => format!("regs[{b}] >>> 0"),
        23 => format!("!!regs[{b}]"),
        24 => format!("regs[{b}] & 255"),
        26 => format!("Math.floor(regs[{b}])"),
        27 => format!("-regs[{b}]"),
        _ => return None,
    };
    Some(format!("regs[{a}] = {right}"))
}

fn convert(op: i64, _: u64, left: &Val, right: &Val) -> Val {
    match op {
        20 => Val::number((left.float() * 1.7 + right.float()) % 100_000.0),
        21 => Val::Whole(left.int().into()),
        22 => Val::Whole((left.int() as u32).into()),
        23 => Val::Bool(left.float() != 0.0 && !left.float().is_nan()),
        24 => Val::Whole((left.int() & 255).into()),
        26 => Val::number(left.float().floor()),
        _ => Val::number(-left.float()),
    }
}

#[test]
fn a_value_that_was_converted_is_not_shown_as_a_copy() {
    #[rustfmt::skip]
    let body = [
        [20, 1, 1, 2], [21, 3, 1, 0], [ADD, 2, 3, 4], [XOR, 4, 2, 5], [23, 6, 1, 0],
        [24, 7, 4, 0], [26, 8, 1, 0], [27, 9, 3, 0], [22, 10, 9, 0], [MULTIPLY, 5, 4, 2],
        [20, 11, 1, 5], [21, 0, 11, 0],
    ];
    let code = looped(60, &body, &[]);
    let (file, steps) = guest(convert).run(&[&code]);
    let open = open(&file);
    let (mut known, mut converting) = (0, 0);
    for (nth, step) in steps.iter().enumerate() {
        let row = row(&open, nth);
        if row["understood"] != true || code[step.at][0] == LESS {
            continue;
        }
        assert_eq!(
            row["does"].as_str().map(str::to_owned),
            converted(code[step.at])
        );
        known += 1;
        converting += u32::from(code[step.at][0] > 20);
    }
    assert!(known > 500 && converting > 250, "{known} {converting}");
    let checks = (300..)
        .find(|nth| steps[*nth].at == 17)
        .map(|nth| row(&open, nth));
    let checks = &checks.unwrap()["checks"];
    assert!(
        checks.as_u64().unwrap() >= 50,
        "a rule says on how many runs it holds"
    );
}

/// Operations from 40 on give what no rule can know, and each stands behind the loop
/// so often. Gives how many of their steps are said to be understood, and the rest of
/// what a test looks at.
fn told_by_chance(runs: usize, below: u64, seed: u64) -> (usize, usize) {
    let mut random = Random::new(seed);
    let mut any = |most: u64| random.below(most) as i64;
    let mut work = || [ADD + any(3), any(12), any(16), any(16)];
    let body: Vec<Code> = (0..12).map(|_| work()).collect();
    let mut behind: Vec<Code> = Vec::new();
    for op in 40..60 {
        for _ in 0..runs {
            let at = any(behind.len() as u64 + 1) as usize;
            behind.insert(at, [op, any(13), any(16), any(16)]);
        }
    }
    let code = looped(30, &body, &behind);
    let mut outside = Random::new(seed + 1000);
    let other = |_: i64, _: u64, _: &Val, _: &Val| Val::Whole(outside.below(below) as i64);
    let (file, steps) = guest(other).run(&[&code]);
    let open = open(&file);
    let (mut told, mut all) = (0, 0);
    for (nth, step) in steps.iter().enumerate() {
        if !(40..60).contains(&code[step.at][0]) {
            continue;
        }
        all += 1;
        let row = row(&open, nth);
        told += usize::from(row["understood"] == true);
        // Where the value came from is not known either.
        let cell = format!("2[{}]", code[step.at][1]);
        let trace = open.trace(&cell, nth as u32 + 1, false, 2).unwrap();
        let from = &trace["rows"][0];
        if from["step"] == json!(nth) && row["understood"] != true {
            assert_eq!(from["sure"], false, "{from:#}");
        }
    }
    (told, all)
}

#[test]
fn a_rule_that_fits_a_few_runs_by_chance_is_no_fact() {
    let (mut told, mut all) = (0, 0);
    for (runs, below) in [
        (1, 16),
        (1, 100_000),
        (2, 2),
        (2, 100),
        (3, 16),
        (4, 2),
        (6, 8),
    ] {
        for seed in 1..=3 {
            let one = told_by_chance(runs, below, seed);
            (told, all) = (told + one.0, all + one.1);
        }
    }
    // One of a thousand is what the rules themselves allow.
    assert!(all > 1000 && told * 200 <= all, "{told} of {all}");
}

#[test]
fn a_condition_is_told_and_checked_at_the_step_that_is_shown() {
    // The first jump is taken when its register is above zero. That is nearly always
    // whether it is not zero, but for three times.
    let body = [
        [40, 1, 13, 0],
        [LESS, 0, 1, 19],
        [ADD, 2, 2, 15],
        [XOR, 3, 2, 4],
        [LESS, 5, 3, 22],
        [ADD, 5, 5, 1],
        [LESS, 3, 5, 25],
        [ADD, 6, 5, 3],
        [XOR, 7, 6, 13],
        [LESS, 7, 6, 27],
        [ADD, 7, 7, 1],
    ];
    let mut code = looped(900, &body, &[]);
    code[0] = [LOAD, 0, 0, 0];
    let other = |_: i64, run: u64, _: &Val, _: &Val| {
        let rare = [333, 700, 801].contains(&run);
        Val::Whole(if rare {
            -1
        } else {
            ((run * 2_654_435_761) >> 7) as i64 & 1
        })
    };
    let (file, steps) = guest(other).run(&[&code]);
    let open = open(&file);
    let mut conditions = std::collections::BTreeSet::new();
    for (nth, step) in steps.iter().enumerate() {
        if code[step.at][0] != LESS || nth + 1 == steps.len() {
            continue;
        }
        let row = row(&open, nth);
        let jumped = steps[nth + 1].at != step.at + 1;
        assert_eq!(row["jumped"], json!(jumped), "{row:#}");
        conditions.insert((step.at, row["does"].as_str().unwrap().to_owned()));
        if row["understood"] == true {
            let held = |cell: &Json| cell["value"].as_str().unwrap().parse::<f64>().unwrap();
            let read: Vec<f64> = row["reads"].as_array().unwrap().iter().map(held).collect();
            let both = [
                step.registers[code[step.at][1] as usize].float(),
                step.registers[code[step.at][2] as usize].float(),
            ];
            assert_eq!(read, both, "it says what it compared: {row:#}");
        }
    }
    let jumps = code.iter().enumerate().filter(|(_, code)| code[0] == LESS);
    let told =
        jumps.map(|(at, [_, a, b, to])| (at, format!("go to {} if regs[{a}] < regs[{b}]", to * 4)));
    assert_eq!(conditions, told.collect());
    // A line of the program says it as well, also where the first run went on.
    let program = open.program(0, None, 100).unwrap();
    let jumps = program["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["op"] == "6");
    assert!(
        jumps
            .map(|row| row["does"].as_str().unwrap())
            .all(|does| does.contains(" if "))
    );
}

#[test]
fn a_jump_for_a_reason_that_is_not_seen_says_so() {
    let body = [
        [40, 1, 2, 0],
        [LEAP, 0, 1, 19],
        [ADD, 2, 2, 15],
        [XOR, 3, 2, 1],
        [40, 4, 3, 0],
    ];
    let mut random = Random::new(9);
    let other = move |op: i64, _: u64, _: &Val, _: &Val| {
        Val::Whole(random.below(if op == LEAP { 2 } else { 1000 }) as i64)
    };
    let code = looped(300, &body, &[]);
    let (file, steps) = guest(other).run(&[&code]);
    let open = open(&file);
    for (nth, _) in steps.iter().enumerate().filter(|(_, step)| step.at == 17) {
        let row = row(&open, nth);
        let jumped = steps[nth + 1].at == 19;
        let said = jumped.then_some("goes to 76, it is not known why");
        assert_eq!(row["does"], json!(said), "{row:#}");
        assert_eq!(row["jumped"], jumped);
        assert_eq!(row["understood"], false);
    }
    let program = open.program(0, Some(68), 1).unwrap();
    let does = program["rows"][0]["does"].as_str().unwrap();
    assert!(does.starts_with("goes to 7") && does.ends_with(", it is not known why"));
    assert!(does.contains("72") && does.contains("76"), "{does}");
}

#[test]
fn a_condition_is_not_told_at_the_one_step_where_it_is_wrong() {
    // Whether the register is 0 says it, but for one run of 9,000, which is not among
    // those that a rule is worked out from.
    const RARE: u64 = 4001;
    let body = [
        [40, 1, 2, 0],
        [LEAP, 0, 1, 19],
        [ADD, 2, 2, 15],
        [XOR, 3, 2, 1],
    ];
    let other = |op: i64, run: u64, held: &Val, _: &Val| match (op, run) {
        (LEAP, RARE) => Val::Whole(0),
        (LEAP, _) => held.clone(),
        (_, RARE) => Val::Whole(1),
        _ => Val::Whole(((run * 2_654_435_761) >> 7) as i64 & 1),
    };
    let code = looped(9000, &body, &[]);
    let (file, steps) = guest(other).run(&[&code]);
    let open = open(&file);
    let jumps = steps.iter().enumerate().filter(|(_, step)| step.at == 17);
    for (run, (nth, _)) in jumps.enumerate() {
        let row = row(&open, nth);
        let does = row["does"].as_str().unwrap_or("nothing");
        if run as u64 + 1 == RARE {
            assert_eq!((does, &row["understood"]), ("nothing", &json!(false)));
        } else if run % 100 == 0 {
            assert!(does.ends_with(" if regs[1]"), "{row:#}");
        }
    }
}

#[test]
fn two_conditions_that_fit_as_well_are_both_told() {
    // Register 0 is always 0, so nothing says which of the two it compares.
    let mut code: Vec<Code> = (0..16).map(|at| [LOAD, at, at * 37 % 91, 0]).collect();
    let mut random = Random::new(5);
    for at in (17..150).step_by(3) {
        code.push([40, 1 + random.below(15) as i64, 0, 0]);
        code.push([LESS, 0, 1 + random.below(15) as i64, at + 2]);
        code.push([
            ADD,
            1 + random.below(15) as i64,
            1 + random.below(15) as i64,
            3,
        ]);
    }
    code.push([END, 0, 0, 0]);
    let other = |_: i64, run: u64, _: &Val, _: &Val| {
        Val::Whole(((run * 2_654_435_761) >> 7) as i64 % 1000 - 700)
    };
    let (file, steps) = guest(other).run(&[&code]);
    let open = open(&file);
    let mut jumps = 0;
    for (nth, step) in steps.iter().enumerate() {
        if code[step.at][0] == LESS {
            let row = row(&open, nth);
            let does = row["does"].as_str().unwrap();
            assert!(
                does.contains(" maybe if ") && does.contains(" or "),
                "{row:#}"
            );
            assert_eq!(row["understood"], false);
            jumps += 1;
        }
    }
    assert!(jumps > 30);
}

#[test]
fn registers_in_an_object_are_shown_as_those_in_a_list() {
    let code = looped(
        20,
        &[[ADD, 1, 2, 13], [XOR, 2, 1, 5], [MULTIPLY, 7, 2, 1]],
        &[],
    );
    let read = |holder| {
        let run = Guest {
            holder,
            ..guest(no_other)
        };
        let (file, steps) = run.run(&[&code]);
        (open(&file), steps)
    };
    let ((list, _), (object, steps)) = (read(Holder::List), read(Holder::Object));
    let at = 80;
    let rows = |open: &Open| open.state(at, None, 64).unwrap()["rows"].take();
    assert_eq!(rows(&list), rows(&object));
    let look = object.look("2", at, 0, 5).unwrap();
    assert_eq!(
        [&look["kind"], &look["total"], &look["next"]],
        [&json!("object"), &json!(16), &json!(5)]
    );
    let shown: Vec<f64> = look["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["value"].as_str().unwrap().parse().unwrap())
        .collect();
    let real: Vec<f64> = steps[at as usize].registers[..5]
        .iter()
        .map(Val::float)
        .collect();
    assert_eq!(shown, real);
    assert!(
        look["value"]
            .as_str()
            .unwrap()
            .starts_with("object {0: 3, 1: "),
        "{look:#}"
    );
    let picture = |open: &Open| open.pictures(&["2"], 0, 90, 90).unwrap()["rows"].take();
    assert_eq!(picture(&list), picture(&object));
    assert_eq!(role(&object.overview(1), "registers")["length"], 16);
}

/// The step that wrote each register of the call that a step is in: `None` for what was
/// there at the start. A value that is written again as it was does not count.
fn writers(steps: &[Step], code: &[Code]) -> Vec<Vec<Option<u32>>> {
    let mut open = vec![vec![None; 16]];
    let mut all = Vec::new();
    for (nth, step) in steps.iter().enumerate() {
        all.push(open.last().unwrap().clone());
        let Some(next) = steps.get(nth + 1) else {
            break;
        };
        let by = Some(nth as u32);
        if next.depth > step.depth {
            open.push(vec![by; 16]);
        } else if next.depth < step.depth {
            open.pop();
            let to = code[steps[..nth]
                .iter()
                .rfind(|one| one.depth < step.depth)
                .unwrap()
                .at][1];
            open.last_mut().unwrap()[to as usize] = by;
        } else {
            for (at, now) in next.registers.iter().enumerate() {
                if *now != step.registers[at] {
                    open.last_mut().unwrap()[at] = by;
                }
            }
        }
    }
    all
}

/// Calls in a loop, and calls in a call.
fn calling() -> Vec<Code> {
    let body = [
        [ADD, 1, 2, 13],
        [XOR, 3, 1, 5],
        [ADD, 4, 3, 6],
        [CALL, 9, 4, 28],
        [ADD, 2, 9, 3],
        [XOR, 8, 8, 2],
    ];
    let mut code = looped(12, &body, &[]);
    assert!(code.len() <= 28);
    code.resize(28, [END, 0, 0, 0]);
    code.extend([
        [LOAD, 5, 7, 0],
        [ADD, 1, 0, 5],
        [CALL, 3, 1, 36],
        [XOR, 3, 3, 1],
        [ADD, 2, 3, 0],
        [GIVE, 2, 0, 0],
        [END, 0, 0, 0],
        [END, 0, 0, 0],
        [LOAD, 6, 9, 0],
        [MULTIPLY, 3, 0, 6],
        [ADD, 1, 3, 6],
        [GIVE, 1, 0, 0],
    ]);
    code
}

#[test]
fn a_value_is_followed_inside_its_own_call() {
    let code = calling();
    // The interpreter calls itself, or puts the registers away for others.
    for frames in [false, true] {
        let run = Guest {
            frames,
            ..guest(no_other)
        };
        let (file, steps) = run.run(&[&code]);
        let open = open(&file);
        let writers = writers(&steps, &code);
        for (at, step) in steps.iter().enumerate().step_by(5) {
            let state = open.state(at as u32, None, 64).unwrap();
            let rows = state["rows"].as_array().unwrap();
            let registers = rows.iter().find(|row| row["name"] == "regs").unwrap();
            for (nth, item) in registers["items"].as_array().unwrap().iter().enumerate() {
                assert_eq!(
                    item["set_by"],
                    json!(writers[at][nth]),
                    "regs[{nth}] at {at}, frames {frames}"
                );
            }
            assert_eq!(state["call"].is_null(), step.depth == 0, "{at}");
        }
        // What the caller holds is read again after the call, and not in it.
        let of = |at: usize| code[at][..2] == [XOR, 3] && at < 28;
        let wrote = (60..).find(|nth| of(steps[*nth].at)).unwrap();
        let uses = open.trace("2[3]", wrote as u32 + 1, true, 10).unwrap();
        let read: Vec<usize> = uses["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| steps[row["step"].as_u64().unwrap() as usize].at)
            .collect();
        assert_eq!(read, [18, 20], "{uses:#}");
        assert!(
            uses["steps_unread"].as_u64().unwrap() >= 1,
            "the call may read it"
        );
        let after = uses["rows"][1]["step"].as_u64().unwrap() as u32;
        let back = open.trace("2[3]", after, false, 10).unwrap();
        assert_eq!(back["rows"][0]["step"], json!(wrote));
        // What a call gave is all that its return wrote, but for the frame it took off.
        let give = row(&open, after as usize - 1);
        assert_eq!(give["does"], "return to 80");
        let wrote = give["wrote"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| &one["name"]);
        let taken = ["regs[9]", "frames[0]"];
        assert!(wrote.eq(&taken[..=usize::from(frames)]), "{give:#}");
        assert_eq!(give["wrote_more"], 0);
        let given = open.trace("2[9]", after, false, 10).unwrap();
        assert_eq!(given["rows"][0]["end"], "call");
        let call = steps
            .iter()
            .position(|step| code[step.at][0] == CALL)
            .unwrap();
        assert_eq!(row(&open, call)["does"], "call 112");
    }
}

#[test]
fn a_variable_for_the_operation_is_not_what_an_instruction_writes() {
    let (file, _) = guest(no_other).run(&[&calling()]);
    let open = open(&file);
    let answer = open.overview(100);
    assert_eq!(role(&answer, "instruction")["name"], "op");
    for op in answer["operations"]["rows"].as_array().unwrap() {
        assert!(!op["does"].as_str().unwrap_or("").contains("op "), "{op:#}");
    }
    let rows = open.steps(0, 100, &Wanted::All).unwrap()["rows"].take();
    for row in rows.as_array().unwrap() {
        let mut wrote = row["wrote"].as_array().unwrap().iter();
        assert!(wrote.all(|one| one["name"] != "op" && one["name"] != "pc"));
        assert!(row["interpreter_changes"].as_u64() > Some(0), "{row:#}");
    }
}

#[test]
fn a_search_for_uses_counts_the_steps_it_cannot_read() {
    let body = [
        [ADD, 1, 2, 13],
        [20, 3, 1, 5],
        [20, 4, 1, 6],
        [XOR, 2, 2, 4],
    ];
    let code = looped(60, &body, &[]);
    let (file, steps) = guest(convert).run(&[&code]);
    let open = open(&file);
    let wrote = (100..).find(|nth| steps[*nth].at == 16).unwrap() as u32;
    let uses = open.trace("2[1]", wrote + 1, true, 10).unwrap();
    assert_eq!(uses["rows"], json!([]));
    assert_eq!(uses["first_unread"], json!(wrote + 1));
    assert!(uses["steps_unread"].as_u64().unwrap() >= 2, "{uses:#}");
}

#[test]
fn a_reader_of_one_text_is_no_machine_however_often_it_reads() {
    let text = json_text();
    for times in [1, 5] {
        let open = open(&json_reader(Recorder::new(), &text, times));
        assert!(!is_sure(&open), "{times}: {:#}", open.overview(5));
    }
}

#[test]
fn a_wasm_machine_says_no_more_than_what_was_checked() {
    let (mut known, mut told, mut all) = (0, 0, 0);
    for (runs, below, seed) in [(1, 2, 1), (1, 100, 2), (2, 16, 3), (3, 2, 4), (5, 16, 5)] {
        let mut random = Random::new(seed);
        let mut any = |most: u64| random.below(most) as u8;
        let mut code: Vec<[u8; 4]> = (0..13).map(|at| [0, at, any(100), 0]).collect();
        code.extend([[0, 13, 0, 0], [0, 14, 30, 0], [0, 15, 1, 0]]);
        code.extend(
            (0..15)
                .map(|_| [1 + any(3), any(12), any(16), any(16)])
                .collect::<Vec<_>>(),
        );
        code.extend([[1, 13, 13, 15], [4, 13, 14, 16]]);
        let first = code.len();
        for op in 40..56 {
            for _ in 0..runs {
                let at = first + any((code.len() - first) as u64 + 1) as usize;
                code.insert(at, [op, any(13), any(16), any(16)]);
            }
        }
        code.push([99, 0, 0, 0]);
        let mut outside = Random::new(seed + 1000);
        let (file, steps) = wasm_guest(&code, &mut |_, _, _| outside.below(below) as i32);
        let open = open(&file);
        for (nth, at) in steps.iter().enumerate().take(steps.len() - 1) {
            let ([op, a, b, c], row) = (code[*at], row(&open, nth));
            assert_eq!(row["at"], json!(1024 + 4 * at));
            all += u32::from(op >= 40);
            if row["understood"] != true {
                continue;
            }
            told += u32::from(op >= 40);
            let does = row["does"].as_str().unwrap();
            if let Some(sign) = ["+", "^", "*"].get(usize::from(op.wrapping_sub(1))) {
                known += 1;
                let says = |b, c| format!("registers[{a}] = registers[{b}] {sign} registers[{c}]");
                assert!(
                    [says(b, c), says(c, b)].iter().any(|says| says == does),
                    "{does} {code:?}"
                );
            }
            if op == 4 {
                assert_eq!(row["jumped"], json!(steps[nth + 1] != at + 1), "{row:#}");
            }
        }
    }
    assert!(
        known > 1500 && told * 100 <= all,
        "{known} known, {told} of {all}"
    );
}

#[test]
fn a_step_leaves_no_change_unsaid() {
    let mut record = Recorder::new();
    let [code, pc, heap, one, length] =
        ["code", "pc", "heap", "one", "list"].map(|name| record.name(None, name));
    let program: Vec<Val> = (0..40).map(|at| Val::Whole(at % 7)).collect();
    for step in 0..40 {
        record.step(0);
        record.items(code, Holder::List, &program);
        record.set(pc, Val::Whole(step));
        record.items(heap, Holder::List, &[Val::Object, Val::Whole(1)]);
        // From step 20 on a variable has the object of the heap, and a list is shorter.
        record.set(
            one,
            if step < 20 {
                Val::Undefined
            } else {
                Val::Same(5)
            },
        );
        record.place(Some(heap), 1, 0);
        let items = [Val::Whole(4), Val::Whole(4)];
        record.items(length, Holder::List, &items[usize::from(step >= 20)..]);
    }
    let file = record.end();
    let open = open(&file);
    let wrote = open.steps(19, 1, &Wanted::All).unwrap()["rows"][0].take();
    let row =
        |cell: &str, name: &str, value: &str| json!({"cell": cell, "name": name, "value": value});
    let all = [
        row("1", "pc", "20"),
        row("3", "one", "same as heap[0]"),
        row("4[1]", "list[1]", "gone"),
    ];
    assert_eq!(wrote["wrote"], json!(all), "{wrote:#}");
    // What stands elsewhere is shown, with where that is.
    let look = open.look("3", 20, 0, 10).unwrap();
    assert_eq!(
        [&look["kind"], &look["stands_at"]],
        [
            &json!("object"),
            &json!({"cell": "2[0]", "name": "heap[0]"})
        ]
    );
}
