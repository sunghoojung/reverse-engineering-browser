//! What is said of an instruction that does more than its words, or that a second rule
//! fits as well. Such a step is not understood, and what the words leave out is named.
use super::{open, role, shapes::Count};
use crate::vm_state::{
    doubts::{self, Odd},
    guests::File,
    shapes::Truth,
    view::{Open, Wanted},
};
use serde_json::Value as Json;
use std::ops::RangeInclusive;

const SEEDS: RangeInclusive<u64> = 1..=4;

/// Opens the runs of a guest. No step of them is understood with other words than what
/// it did, and at least so many of a hundred are understood.
#[track_caller]
fn held(
    guest: impl Fn(u64) -> (File, Vec<Truth>),
    seeds: RangeInclusive<u64>,
    least: usize,
) -> Vec<Open> {
    let mut count = Count::default();
    let runs = seeds.map(|seed| {
        let (file, truth) = guest(seed);
        let open = open(&file);
        count.add(&open, &truth);
        open
    });
    let runs = runs.collect();
    count.holds(least);
    runs
}

/// All that is said of the steps of one operation, but of the last step of the run.
fn rows(open: &Open, op: i64) -> Vec<Json> {
    let last = open.overview(0)["steps"].as_u64().unwrap() as u32 - 1;
    let op = op.to_string();
    let parts = (0..last).step_by(500).flat_map(|from| {
        let some = (last - from).min(500) as usize;
        let mut answer = open.steps(from, some, &Wanted::All).unwrap();
        answer["rows"].as_array_mut().unwrap().split_off(0)
    });
    let rows: Vec<Json> = parts.filter(|row| row["op"] == op).collect();
    assert!(!rows.is_empty(), "no step runs {op}");
    rows
}

fn wrote(row: &Json, name: &str) -> bool {
    let wrote = row["wrote"].as_array().unwrap();
    wrote.iter().any(|one| one["name"] == name)
}

fn says(row: &Json) -> &str {
    row["does"].as_str().unwrap_or("-")
}

#[test]
fn a_pointer_that_moves_with_a_write_is_named_beside_it() {
    for open in held(doubts::tape, SEEDS, 60) {
        for row in rows(&open, doubts::PUT) {
            assert!(wrote(&row, "p") && row["understood"] == false, "{row:#}");
        }
        for row in rows(&open, doubts::MOVE) {
            assert_eq!(row["understood"], true, "{row:#}");
        }
    }
}

#[test]
fn a_list_is_a_queue_when_it_grows_at_one_end_and_shrinks_at_the_other() {
    for (off_the_end, wanted) in [
        (true, "It is a queue: values are added at its front, "),
        (false, "It is a stack with its top at the front: "),
    ] {
        for open in held(|seed| doubts::front(off_the_end, seed), SEEDS, 15) {
            let line = role(&open.overview(0), "unknown");
            assert_eq!(
                (&line["name"], &line["sure"]),
                (&"line".into(), &"unsure".into())
            );
            let why = line["why"].as_str().unwrap();
            assert!(why.starts_with(wanted), "{why}");
            for row in rows(&open, doubts::TAKE) {
                assert_eq!(row["understood"], false, "{row:#}");
            }
        }
    }
}

#[test]
fn a_push_of_what_was_there_already_is_one() {
    for open in held(doubts::same_again, SEEDS, 85) {
        let stack = role(&open.overview(0), "stack");
        assert_eq!(
            (&stack["name"], &stack["sure"]),
            (&"stack".into(), &"strong".into())
        );
    }
}

#[test]
fn a_copy_that_fits_is_told_beside_a_longer_rule() {
    let guests = [
        (doubts::idle_number as fn(u64) -> _, doubts::COPY),
        (doubts::idle_number_wasm, doubts::TAKE_OVER.into()),
    ];
    for (guest, op) in guests {
        let mut both = 0;
        for open in held(guest, 5..=8, 15) {
            let rows = rows(&open, op);
            both += rows.iter().filter(|row| says(row).contains(" % ")).count();
        }
        // Where a remainder is what most speaks for, the copy is told as well.
        assert!(both > 0);
    }
}

#[test]
fn a_jump_that_was_always_taken_is_told_so() {
    for (names, most, least) in [(true, 30, 50), (true, 300, 35), (false, 30, 50)] {
        let op = if names { doubts::LESS } else { doubts::JUMP };
        let guest = |seed| doubts::always_jumps(names, most, seed);
        for open in held(guest, SEEDS, least) {
            for row in rows(&open, op) {
                assert_eq!(row["understood"], false);
                assert!(says(&row).ends_with(", as each time it ran"), "{row:#}");
            }
        }
    }
}

#[test]
fn a_number_an_instruction_also_has_for_something_else_is_named() {
    for open in held(doubts::mode, SEEDS, 50) {
        // The second of them sets it to 1, which is a register's number as well.
        let set = rows(&open, doubts::MODE + 1);
        let named = set.iter().filter(|row| wrote(row, "mode")).count();
        assert!(named > 0);
        assert!(
            set.iter()
                .all(|row| !wrote(row, "mode") || row["understood"] == false)
        );
    }
}

#[test]
fn a_local_without_a_use_that_is_known_is_named() {
    for open in held(doubts::local_flags, SEEDS, 40) {
        assert_eq!(role(&open.overview(0), "unknown")["name"], "local 1");
        let named = [2, 3, 4].into_iter().flat_map(|op| rows(&open, op));
        let named: Vec<Json> = named.filter(|row| wrote(row, "local 1")).collect();
        assert!(named.len() > 100);
        // What such a step did beside its words can have to do with any value.
        let step = named[0]["step"].as_u64().unwrap() as u32 + 1;
        let of = &named[0]["wrote"][0]["cell"];
        let uses = open.trace(of.as_str().unwrap(), step, true, 200).unwrap();
        let until = uses["written_over_by"].as_u64().unwrap() as u32;
        let behind = open
            .steps(step, (until + 1 - step) as usize, &Wanted::All)
            .unwrap();
        let reads = |row: &Json| {
            row["reads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|read| &read["cell"] == of)
        };
        let behind = behind["rows"].as_array().unwrap().iter();
        let unread = behind.filter(|row| row["understood"] == false && !reads(row));
        assert_eq!(uses["steps_unread"], unread.count(), "{of} from {step}");
    }
}

/// None of the steps of these operations is understood.
#[track_caller]
fn is_open(open: &Open, ops: &[i64]) {
    for row in ops.iter().flat_map(|op| rows(open, *op)) {
        assert_eq!(row["understood"], false, "{row:#}");
    }
}

#[test]
fn a_sealed_program_says_when_two_rules_fit() {
    for odd in [Odd::Low, Odd::Same] {
        for open in held(|seed| doubts::sealed(odd, seed), SEEDS, 45) {
            for row in rows(&open, doubts::NUMBER_XOR.into()) {
                assert_eq!(row["understood"], false, "{odd:?}: {row:#}");
                assert!(says(&row).starts_with("maybe "), "{odd:?}: {row:#}");
            }
        }
    }
}

#[test]
fn a_second_stack_is_no_copy_of_where_its_values_go() {
    for open in held(|seed| doubts::sealed(Odd::Aside, seed), SEEDS, 50) {
        is_open(&open, &[doubts::ASIDE.into(), doubts::BACK.into()]);
        let back = rows(&open, doubts::BACK.into());
        assert!(back.iter().all(|row| wrote(row, "local 2")));
    }
}

#[test]
fn an_instruction_does_not_read_what_it_leaves_on_the_stack() {
    for open in held(doubts::above_the_same, SEEDS, 70) {
        is_open(&open, &[doubts::BUMP]);
    }
    // Here the number it has is found at some places, and that is what it did.
    held(|seed| doubts::sealed(Odd::Above, seed), 2..=5, 60);
}

#[test]
fn what_stood_at_two_places_can_be_from_either() {
    for open in held(doubts::last_result, 18..=20, 50) {
        is_open(&open, &[doubts::COPY_LAST, doubts::JUMP_BELOW]);
    }
    for open in held(doubts::last_result_wasm, SEEDS, 40) {
        is_open(&open, &[doubts::TAKE_LAST.into()]);
    }
}

#[test]
fn a_byte_of_what_never_was_more_is_told_as_well() {
    for open in held(doubts::byte_sums, SEEDS, 0) {
        for (op, bits) in [(doubts::BYTE_SUM, ") & 255"), (doubts::BYTE_COPY, " & 255")] {
            for row in rows(&open, op) {
                let is_told = says(&row).contains(", or ") && says(&row).ends_with(bits);
                assert!(is_told && row["understood"] == false, "{row:#}");
            }
        }
    }
    for open in held(doubts::byte_sums_wasm, SEEDS, 0) {
        is_open(&open, &[doubts::BYTE_PLUS.into()]);
        for row in rows(&open, doubts::BYTE_OVER.into()) {
            assert!(says(&row).ends_with(" & 255"), "{row:#}");
        }
    }
}

#[test]
fn what_one_place_alone_shows_is_no_rule() {
    for open in held(doubts::without_sign, SEEDS, 50) {
        is_open(&open, &[doubts::NO_SIGN.into()]);
    }
}

#[test]
fn nothing_is_understood_while_the_operation_can_be_two_numbers() {
    let (file, _) = doubts::front(false, 10);
    let open = open(&file);
    let answer = open.overview(0);
    assert_eq!(answer["sure"], "unsure");
    let note = answer["note"].as_str().unwrap();
    assert!(note.starts_with("The operation can be "), "{note}");
    let words = rows(&open, 3);
    assert!(words.iter().all(|row| says(row).starts_with("regs[")));
    for op in 1..=5 {
        assert!(rows(&open, op).iter().all(|row| row["understood"] == false));
    }
    // Nor is where a value came from.
    let step = words[0]["step"].as_u64().unwrap() as u32;
    let of = words[0]["wrote"][0]["cell"].as_str().unwrap();
    let trace = open.trace(of, step + 1, false, 50).unwrap();
    let made = trace["rows"].as_array().unwrap().iter();
    let made: Vec<&Json> = made.filter(|one| !one["step"].is_null()).collect();
    assert_eq!(made[0]["step"], step);
    assert!(made.iter().all(|one| one["sure"] == false), "{trace:#}");
}
