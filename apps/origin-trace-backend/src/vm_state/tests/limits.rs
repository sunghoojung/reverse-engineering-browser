//! A file of states is made from what a page did, so none of its sizes and numbers
//! may be trusted, and no search may go on for long or after nobody waits for it.
use super::open;
use crate::vm_state::{
    finder::Chosen,
    guests::{self, File, LOCAL, MEMORY},
    known::{Holder, Recorder, Val},
    machine,
    shapes::many_lists,
    view::{Open, Wanted},
};
use serde_json::json;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// A small program in a loop beside a list that `more` writes to at each step.
fn beside(steps: u64, mut more: impl FnMut(&mut Recorder, u64, u64)) -> File {
    let mut record = Recorder::new();
    let [code, pc, other] = ["code", "pc", "other"].map(|name| record.name(None, name));
    let program: Vec<Val> = (0..64).map(|at| Val::Whole(at * 7 % 13)).collect();
    for t in 0..steps {
        record.step(0);
        record.items(code, Holder::List, &program);
        record.set(pc, Val::Whole((t % 64) as i64));
        more(&mut record, other, t);
    }
    record.end()
}

#[test]
fn a_list_takes_the_room_of_what_is_in_it() {
    let file = beside(400, |record, list, t| match t {
        0 | 50 => {
            let all: Vec<Val> = (0..300).map(|at| Val::Whole(at + t as i64)).collect();
            record.items(list, Holder::List, &all);
        }
        60 => record.far_item(list, 1 << 33, &Val::Whole(9)),
        _ => {}
    });
    let open = open(&file);
    let item = open.look(&format!("2[{}]", 1u64 << 33), 60, 0, 9).unwrap();
    assert_eq!(item["value"], "9");
}

#[test]
fn an_offset_past_every_end_gives_nothing() {
    let wasm = open(&guests::register_machine(9).0);
    let list = open(&guests::stack_machine(9).0);
    for (open, cell) in [
        (&wasm, "1"),
        (&wasm, "1@1024"),
        // A word that is in no region.
        (&wasm, "1@65000"),
        (&wasm, "slots0"),
        (&list, "0"),
    ] {
        for from in [u64::MAX, u64::MAX - 1024, 1 << 40] {
            let answer = open.look(cell, 9, from, 4).unwrap();
            let empty = [&answer["bytes"], &answer["items"], &answer["text"]];
            let empty = empty
                .iter()
                .any(|one| **one == json!("") || **one == json!([]));
            assert!(
                empty && answer["next"].is_null(),
                "{cell} from {from}: {answer}"
            );
        }
    }
}

#[test]
fn a_search_ends_when_nobody_waits_for_it() {
    let machine = machine::read(many_lists((400, 1000), 10, 5000).0.as_slice(), 0);
    let machine = machine.unwrap().unwrap();
    let ended = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let search = scope.spawn(|| Open::search(machine, Chosen::default(), &ended).is_none());
        std::thread::sleep(Duration::from_millis(50));
        let since = Instant::now();
        ended.store(true, Ordering::Relaxed);
        assert!(search.join().unwrap(), "it was done before");
        assert!(since.elapsed() < Duration::from_secs(5), "it goes on");
    });
}

#[test]
fn what_was_not_tried_is_told() {
    let note = |lists| {
        let open = open(&many_lists((lists, 40), 12, 400));
        open.overview(0)["note"].to_string()
    };
    let (few, many) = (note(20), note(200));
    assert!(!few.contains("left out"), "{few}");
    assert!(many.contains("more lists and 0 more numbers"), "{many}");
}

#[test]
fn what_was_not_tried_in_webassembly_is_told() {
    let note = |locals| {
        let open = open(&by_number(1 << 16, 4096, locals));
        open.overview(9)["note"].to_string()
    };
    let (few, many) = (note(9), note(2000));
    assert!(!few.contains("not every number"), "{few}");
    assert!(many.contains("not every number"), "{many}");
}

/// A machine in WebAssembly whose position is the number of an instruction, in a
/// memory of `size` bytes that is full of other things, beside `locals` more locals.
fn by_number(size: u64, start: u64, locals: u64) -> File {
    let mut file = File::new();
    file.site(0, true)
        .place(None, 0, LOCAL, 0)
        .place(None, 0, MEMORY, 0);
    for nth in 1..=locals {
        file.place(None, 0, LOCAL, nth);
    }
    let program: Vec<[u8; 4]> = (0..60u8)
        .map(|at| [at % 13 * 7 % 11, at % 8, at % 5, at % 3])
        .collect();
    let noise = |at: u64| (at.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8;
    let steps = 1200u64;
    for t in 0..steps {
        let at = t % 60;
        file.step(0, Some(program[at as usize][0].into()))
            .set(0, at as i64);
        if t == 0 {
            let mut all: Vec<u8> = (0..size - 64).map(noise).collect();
            all[start as usize..start as usize + 240].copy_from_slice(program.as_flattened());
            file.memory(1, size, 0, &all);
        } else {
            let to = 4096 + 4 * u64::from(program[(t as usize - 1) % 60][1]);
            file.memory(1, size, to, &(t as u32).to_le_bytes());
        }
    }
    file.end(steps);
    file
}

#[test]
fn a_position_that_is_a_number_is_found_in_a_memory_of_megabytes() {
    let start = (3 << 20) + 4096;
    let open = open(&by_number(4 << 20, start, 0));
    let answer = open.overview(9);
    // What it puts there is the number of the step, which no instruction has.
    let note = "What most of its instructions do was not worked out.";
    assert_eq!(
        (&answer["verdict"], &answer["note"]),
        (&json!("vm"), &json!(note))
    );
    for step in [0, 61, 1100] {
        let row = open.steps(step, 1, &Wanted::All).unwrap()["rows"][0].take();
        assert_eq!(row["at"], start + u64::from(step) % 60 * 4, "{row}");
    }
}
