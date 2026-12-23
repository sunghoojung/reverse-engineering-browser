//! Guests of the shapes that machines come in: how they keep their stack, their
//! variables, their operations and their program. Each says itself what every step
//! did, to compare what is said of it with what is true.
#![allow(dead_code)]
use super::{
    guests::File,
    known::{Holder, Recorder, Val},
};

/// No machine: lists that never change and numbers that go over them in ways nothing
/// explains, so that any number may be the position and any list its program.
pub fn many_lists((lists, items): (u64, u64), movers: u64, steps: u64) -> File {
    let mut record = Recorder::new();
    let named = |record: &mut Recorder, letter: &str, count: u64| -> Vec<u64> {
        let name = |at| record.name(None, &format!("{letter}{at}"));
        (0..count).map(name).collect()
    };
    let list_places = named(&mut record, "list", lists);
    let mover_places = named(&mut record, "at", movers);
    for t in 0..steps {
        record.step(0);
        for (nth, place) in (0..).zip(&list_places) {
            if t == 0 {
                let item = |at: u64| Val::Whole(((at * 7919 + nth * 31) % 97) as i64);
                record.items(
                    *place,
                    Holder::List,
                    &(0..items).map(item).collect::<Vec<_>>(),
                );
            }
        }
        for (nth, place) in (0..).zip(&mover_places) {
            let at = (t * (2 * nth + 3) + t / 7 * (nth + 1)) % items;
            record.set(*place, Val::Whole(at as i64));
        }
    }
    record.end()
}
