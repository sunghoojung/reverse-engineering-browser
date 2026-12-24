//! What is said of machines of many shapes, held against what each of their steps truly
//! did. That a step is understood may never be said with other words: where a shape
//! cannot be told, that is said.
use super::{open, role};
use crate::vm_state::{
    guests::File,
    shapes::{self, Pile, Shape, Truth},
    shapes_wasm::{self, Registers},
    view::{Open, Wanted},
};
use serde_json::{Value as Json, json};

const SEEDS: std::ops::RangeInclusive<u64> = 1..=3;

/// How many of a hundred steps of a register machine are understood. One of the three
/// programs has no sum and no product of more than 16 bits, so that nothing says whether
/// the machine keeps more of them, and each has one loop, which goes on while its count
/// is less than a number and is as well not that number.
const MOST: usize = 83;

/// What was said of the steps of some runs.
#[derive(Default, Debug)]
pub(super) struct Count {
    steps: usize,
    understood: usize,
    /// Understood, and not what the step did.
    wrong: Vec<String>,
    /// At another place or with another operation than it was.
    misplaced: usize,
}

impl Count {
    /// Every step of a run but the last, which only ends it.
    pub(super) fn add(&mut self, open: &Open, truth: &[Truth]) {
        let last = truth.len() - 1;
        for from in (0..last).step_by(500) {
            let some = (last - from).min(500);
            let answer = open.steps(from as u32, some, &Wanted::All).unwrap();
            let rows = answer["rows"].as_array().unwrap();
            assert_eq!(rows.len(), some);
            for (row, truth) in rows.iter().zip(&truth[from..]) {
                self.steps += 1;
                let op = truth.op.to_string();
                let is_there = row["at"] == truth.at && row["op"] == op;
                self.misplaced += usize::from(!is_there);
                if row["understood"] == true {
                    self.understood += 1;
                    let does = row["does"].as_str().unwrap().to_owned();
                    if !truth.words.contains(&does) {
                        let step = &row["step"];
                        let one = format!("{step}: {does}, is {:?}", truth.words);
                        self.wrong.push(one);
                    }
                }
            }
        }
    }

    /// That nothing is wrong, and that so many of a hundred steps are understood.
    #[track_caller]
    pub(super) fn holds(&self, least: usize) {
        assert_eq!(self.misplaced, 0, "of {} steps", self.steps);
        assert!(self.wrong.is_empty(), "{:#?}", self.wrong);
        let (understood, steps) = (self.understood, self.steps);
        assert!(
            understood * 100 >= steps * least,
            "{understood} of {steps} steps are understood"
        );
    }
}

/// How sure it is that this is a machine.
#[track_caller]
fn sure(open: &Open) -> Json {
    let answer = open.overview(0);
    assert_eq!(answer["verdict"], "vm", "{answer:#}");
    answer["sure"].clone()
}

fn note(open: &Open) -> String {
    let answer = open.overview(0);
    answer["note"].as_str().unwrap_or_default().to_owned()
}

fn row(open: &Open, step: usize) -> Json {
    open.steps(step as u32, 1, &Wanted::All).unwrap()["rows"][0].clone()
}

/// Some machines that differ by their program, of which so many steps are understood.
#[track_caller]
fn all_right(least: usize, how_sure: &str, guest: impl Fn(u64) -> (File, Vec<Truth>)) {
    let mut count = Count::default();
    for seed in SEEDS {
        let (file, truth) = guest(seed);
        let open = open(&file);
        assert_eq!(sure(&open), how_sure, "{seed}: {}", note(&open));
        count.add(&open, &truth);
    }
    count.holds(least);
}

fn one(shape: Shape) -> (Open, Vec<Truth>) {
    let (file, truth) = shapes::register_machine(shape, 1);
    (open(&file), truth)
}

#[test]
fn registers_in_a_list_or_with_names_of_their_own_are_read() {
    for shape in [Shape::Plain, Shape::Named] {
        all_right(MOST, "strong", |seed| shapes::register_machine(shape, seed));
    }
    let (open, truth) = one(Shape::Named);
    let register = role(&open.overview(0), "register");
    assert_eq!(register["name"], "regs.eax");
    assert_eq!(register["sure"], "strong");
    // The words have the name alone.
    let sum = truth.iter().position(|step| step.op == 2).unwrap();
    let does = row(&open, sum)["does"].clone();
    assert!(!does.as_str().unwrap().contains("regs"), "{does}");
}

#[test]
fn a_variable_for_where_it_was_is_not_the_position() {
    let shape = Shape::LastPosition;
    all_right(MOST, "strong", |seed| shapes::register_machine(shape, seed));
    let answer = one(shape).0.overview(0);
    assert_eq!(role(&answer, "position")["name"], "pc");
}

#[test]
fn a_program_without_a_jump_is_unsure_and_not_denied() {
    let shape = Shape::Line;
    all_right(100, "unsure", |seed| shapes::register_machine(shape, seed));
    let note = note(&one(shape).0);
    let both = [
        "That is how a loop goes over data.",
        "a program without a jump",
    ];
    assert!(both.iter().all(|part| note.contains(part)), "{note}");
}

#[test]
fn an_instruction_in_one_number_is_taken_apart() {
    for (high, signed) in [(false, false), (false, true), (true, false), (true, true)] {
        let shape = Shape::Packed { high, signed };
        all_right(MOST, "strong", |seed| shapes::register_machine(shape, seed));
    }
}

#[test]
fn a_program_decrypted_where_it_stands_is_one_program() {
    for shape in [Shape::Opened, Shape::PutBack] {
        all_right(MOST, "strong", |seed| shapes::register_machine(shape, seed));
        let program = role(&one(shape).0.overview(0), "program");
        let why = program["why"].as_str().unwrap();
        assert!(why.contains("it is encrypted until then"), "{why}");
    }
}

/// The operation stands nowhere, so what is shown as it is wrong, and that is said.
#[test]
fn a_program_decrypted_on_the_way_is_not_understood() {
    for seed in SEEDS {
        let (file, truth) = shapes::register_machine(Shape::Rolling, seed);
        let open = open(&file);
        assert_eq!(sure(&open), "unsure");
        let note = note(&open);
        assert!(note.contains("The program may be decrypted"), "{note}");
        let mut count = Count::default();
        count.add(&open, &truth);
        assert_eq!(count.understood, 0);
    }
}

#[test]
fn an_instruction_that_changes_a_second_variable_is_not_understood() {
    let shape = Shape::TwoVariables;
    all_right(76, "strong", |seed| shapes::register_machine(shape, seed));
    let (open, truth) = one(shape);
    let both = truth.iter().position(|step| step.op == 7).unwrap();
    let row = row(&open, both);
    assert_eq!(row["understood"], false);
    let wrote = row["wrote"].as_array().unwrap();
    assert!(wrote.iter().any(|one| one["name"] == "second"), "{row:#}");
}

#[test]
fn a_condition_is_told_from_the_number_that_was_compared() {
    let shape = Shape::Flag;
    all_right(77, "strong", |seed| shapes::register_machine(shape, seed));
    let (file, truth) = shapes::register_machine(shape, 2);
    let open = open(&file);
    let mut jumps = 0;
    for (nth, step) in truth.iter().enumerate().filter(|(_, step)| step.op == 9) {
        let row = row(&open, nth);
        let jumped = truth[nth + 1].at != step.at + 4;
        assert_eq!(row["jumped"], jumped, "{row:#}");
        assert_eq!(row["understood"], jumped, "{row:#}");
        let does = row["does"].as_str().unwrap();
        assert!(does.ends_with(" if flag < 0"), "{does}");
        jumps += usize::from(jumped);
    }
    assert!(jumps >= 10, "{jumps}");
}

/// Nothing says from which end a value was taken.
#[test]
fn a_queue_is_no_stack() {
    let shape = Shape::Queue;
    all_right(51, "strong", |seed| shapes::register_machine(shape, seed));
    for seed in SEEDS {
        let (file, truth) = shapes::register_machine(shape, seed);
        let open = open(&file);
        let answer = open.overview(0);
        let queue = role(&answer, "unknown");
        assert_eq!(
            (&queue["name"], &queue["sure"]),
            (&json!("queue"), &json!("unsure"))
        );
        assert!(queue["why"].as_str().unwrap().contains("It is a queue"));
        for (nth, _) in truth.iter().enumerate().filter(|(_, step)| step.op == 11) {
            assert_eq!(row(&open, nth)["understood"], false);
        }
    }
}

#[test]
fn a_value_taken_off_the_stack_and_not_used_is_said() {
    let shape = Shape::PopTwo;
    all_right(70, "strong", |seed| shapes::register_machine(shape, seed));
    let (open, truth) = one(shape);
    let pop = truth.iter().position(|step| step.op == 13).unwrap();
    let row = row(&open, pop);
    assert_eq!(row["does"], "regs[4] = top, takes 1 more off the stack");
    assert_eq!(row["understood"], false);
}

/// The memory is not the program under a second name, and one of the two is read.
#[test]
fn a_memory_that_starts_as_the_program_is_a_memory() {
    let mut count = Count::default();
    for seed in SEEDS {
        let (file, truth) = shapes::register_machine(Shape::Copied, seed);
        let open = open(&file);
        let answer = open.overview(0);
        assert_eq!(role(&answer, "program")["name"], "code");
        assert_eq!(role(&answer, "memory")["name"], "memory");
        count.add(&open, &truth);
    }
    count.holds(77);
}

/// What was looked at is a part of the run, and what is said of the whole run is looked
/// up in all of it.
#[test]
fn a_program_that_changes_later_is_not_said_to_stay() {
    let (open, truth) = one(Shape::LateWrite);
    assert!(truth.len() > 4300, "{}", truth.len());
    let answer = open.overview(0);
    let program = role(&answer, "program");
    let why = program["why"].as_str().unwrap();
    assert!(!why.contains("never changed"), "{why}");
    assert_eq!(answer["constants"], json!([]));
}

/// What an instruction does is told from the values it had. No run shows that this one
/// multiplies, and none that it copies, so both are told and neither is said to be it.
#[test]
fn a_product_with_what_is_always_one_can_be_a_copy() {
    let shape = Shape::ByOne;
    all_right(MOST, "strong", |seed| shapes::register_machine(shape, seed));
    let (open, truth) = one(shape);
    let product = truth.iter().position(|step| step.op == 5).unwrap();
    let row = row(&open, product);
    let both = "maybe regs[2] = regs[6], or Math.imul(regs[9], regs[6])";
    assert_eq!(
        (&row["does"], &row["understood"]),
        (&json!(both), &json!(false))
    );
}

#[test]
fn a_stack_is_read_whichever_way_it_grows() {
    for pile in [Pile::Pushed, Pile::Up, Pile::Down] {
        for size in [(6, 2), (6, 4)] {
            let guest = |seed| shapes::stack_machine(pile, size, false, seed);
            all_right(94, "strong", guest);
        }
    }
}

#[test]
fn a_stack_whose_values_are_swapped_is_read() {
    for pile in [Pile::Pushed, Pile::Up, Pile::Down] {
        for size in [(6, 2), (6, 4)] {
            let guest = |seed| shapes::stack_machine(pile, size, true, seed);
            all_right(85, "strong", guest);
        }
    }
    for pile in [Pile::Up, Pile::Down] {
        let (file, _) = shapes::stack_machine(pile, (6, 2), true, 1);
        let answer = open(&file).overview(0);
        assert_eq!(role(&answer, "stack")["name"], "stack");
        assert_eq!(role(&answer, "stack_pointer")["name"], "sp");
        assert_eq!(role(&answer, "variables")["name"], "vars");
    }
}

#[test]
fn numbers_of_both_sizes_in_webassembly_are_shown_as_they_are() {
    for kind in [
        Registers::Narrow,
        Registers::Wide { large: false },
        Registers::Wide { large: true },
    ] {
        all_right(78, "strong", |seed| {
            let (file, truth, _) = shapes_wasm::register_machine(kind, seed);
            (file, truth)
        });
        let (file, _, registers) = shapes_wasm::register_machine(kind, 1);
        let open = open(&file);
        for (step, registers) in registers.iter().enumerate().step_by(7) {
            let state = open.state(step as u32, None, 8).unwrap();
            let mut rows = state["rows"].as_array().unwrap().iter();
            let shown = rows.find(|row| row["role"] == "registers").unwrap();
            let shown = shown["items"].as_array().unwrap().iter();
            let shown: Vec<&str> = shown.map(|one| one["value"].as_str().unwrap()).collect();
            assert_eq!(shown, registers.map(|value| value.to_string()), "{step}");
        }
    }
}

#[test]
fn registers_in_locals_of_webassembly_are_listed_and_named() {
    for seed in SEEDS {
        let (file, truth, _) = shapes_wasm::register_machine(Registers::Locals, seed);
        let open = open(&file);
        assert_eq!(sure(&open), "unsure");
        let mut count = Count::default();
        count.add(&open, &truth);
        assert_eq!((count.understood, count.misplaced), (0, 0));
        let answer = open.overview(0);
        let roles = answer["roles"].as_array().unwrap();
        let locals = roles.iter().filter(|role| role["role"] == "unknown");
        let mut names: Vec<&str> = locals.map(|role| role["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            (1..=8)
                .map(|nth| format!("local {nth}"))
                .collect::<Vec<_>>()
        );
        let sum = truth.iter().position(|step| step.op == 2).unwrap();
        let row = row(&open, sum);
        let wrote = row["wrote"][0]["name"].as_str().unwrap();
        assert!(wrote.starts_with("local "), "{row:#}");
    }
}

#[test]
fn a_stack_in_webassembly_is_read_whichever_way_it_grows() {
    use shapes_wasm::Pile::*;
    for (pile, size) in [(Up, (8, 0)), (Down, (8, 0)), (Kept, (0, 16))] {
        let guest = |seed| shapes_wasm::stack_machine(pile, size, seed);
        all_right(95, "strong", guest);
    }
}

/// What the handlers leave behind of a program that cannot be read is theirs, though
/// the number of it shows nowhere else, and one run of a store shows nothing at all.
#[test]
fn a_stack_of_a_program_that_cannot_be_read_is_understood() {
    let mut count = Count::default();
    for seed in SEEDS {
        let (file, truth) = shapes_wasm::stack_machine(shapes_wasm::Pile::Sealed, (8, 0), seed);
        let open = open(&file);
        assert_eq!(sure(&open), "likely");
        assert_eq!(open.overview(0)["sealed"], true);
        for op in [3, 10, 11] {
            let mut steps = (0..truth.len()).filter(|step| truth[*step].op == op);
            assert!(
                steps.any(|step| row(&open, step)["understood"] == true),
                "{op}"
            );
        }
        count.add(&open, &truth);
    }
    count.holds(70);
}

#[test]
fn a_jump_is_not_denied_where_no_program_was_found() {
    let open = open(&shapes::many_lists((2, 40), 1, 400));
    assert_eq!(open.overview(0)["verdict"], "none");
    assert_eq!(row(&open, 3)["jumped"], Json::Null);
}
