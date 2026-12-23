use super::{
    super::{
        file::Unread,
        guests::{File, LOCAL, MEMORY, NAME},
        value::{Tag, Value},
    },
    *,
};
use std::collections::BTreeMap;

fn read_all(file: &File) -> Machine {
    read(file.0.as_slice(), 0).unwrap().unwrap()
}

struct Random(u64);
impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % below
    }
}

/// What the run held, kept whole at every step.
#[derive(Clone, Default)]
struct Plain {
    set: BTreeMap<u32, i64>,
    list: Vec<Option<i64>>,
    memory: Vec<u8>,
}

/// A machine whose list is pushed to, cut, filled and replaced, and whose memory
/// is written, grown and made small again.
fn random_run(seed: u64, steps: usize) -> (File, Vec<Plain>) {
    let mut random = Random(seed * 2 + 1);
    let mut file = File::new();
    file.site(1, false).site(0, false).text("a").text("list");
    file.place(None, 0, NAME, 0).place(None, 1, NAME, 0);
    file.place(None, 0, NAME, 1).place(None, 0, MEMORY, 0);
    let (mut now, mut all) = (Plain::default(), Vec::new());
    for _ in 0..steps {
        if random.next(4) == 0 {
            // Another dispatcher, whose changes are not this one's.
            file.step(1, None).set(1, random.next(100) as i64);
        }
        file.step(0, None);
        if random.next(2) == 0 {
            let value = random.next(9) as i64 - 4;
            file.set(0, value);
            now.set.insert(0, value);
        }
        for _ in 0..random.next(3) {
            let length = match random.next(6) {
                0 => random.next(20),
                1 => random.next(2000),
                2 => (now.list.len() as u64).saturating_sub(1),
                _ => now.list.len() as u64 + random.next(3),
            };
            now.list.resize(length as usize, None);
            file.0.push(7);
            file.unsigned(2).unsigned(length);
            let mut runs = Vec::new();
            let mut at = 0;
            while at < length && runs.len() < 3 {
                let from = at + random.next(length - at);
                let most = [3, 40, 1500][random.next(3) as usize];
                let count = 1 + random.next(most.min(length - from));
                runs.push((from - at, from, count));
                at = from + count;
            }
            file.unsigned(runs.len() as u64);
            for (gap, from, count) in runs {
                let form = random.next(3) as u8;
                file.unsigned(gap).unsigned(count).0.push(form);
                let big = [200, 30_000, 1 << 40][random.next(3) as usize];
                let mut value = random.next(big) as i64;
                if form == 2 {
                    file.whole(value);
                }
                for item in from..from + count {
                    if form != 2 {
                        value = random.next(big) as i64 - (big / 4) as i64;
                    }
                    match form {
                        0 => drop(file.whole(value)),
                        1 => drop(file.signed(value)),
                        _ => {}
                    }
                    now.list[item as usize] = Some(value);
                }
            }
        }
        if random.next(3) == 0 {
            let size = match random.next(8) {
                0 => 1000 * random.next(12),
                _ if now.memory.is_empty() => 9000,
                _ => now.memory.len() as u64,
            };
            now.memory.resize(size as usize, 0);
            file.0.push(8);
            file.unsigned(3).unsigned(size);
            if size == 0 {
                file.unsigned(0);
            } else {
                let from = random.next(size);
                let most = [6, 9000][random.next(2) as usize];
                let count = 1 + random.next(most.min(size - from));
                file.unsigned(1).unsigned(from).unsigned(count);
                for at in from..from + count {
                    let byte = random.next(256) as u8;
                    file.0.push(byte);
                    now.memory[at as usize] = byte;
                }
            }
        }
        all.push(now.clone());
    }
    (file, all)
}

fn check(machine: &Machine, all: &[Plain], random: &mut Random) {
    assert_eq!(machine.steps() as usize, all.len());
    for (step, plain) in all.iter().enumerate() {
        let step = step as u32;
        let own = plain
            .set
            .get(&0)
            .map_or(Value::ABSENT, |v| Value::whole(*v));
        assert_eq!(machine.at((0, Part::Itself), step), own);
        assert_eq!(machine.length(2, step), plain.list.len() as u64);
        assert_eq!(machine.length(3, step), plain.memory.len() as u64);
        let item = |at: u64| match plain.list.get(at as usize) {
            Some(Some(value)) => Value::whole(*value),
            _ => Value::ABSENT,
        };
        for nth in 0..40 {
            let at = if nth < 4 { nth } else { random.next(2100) };
            assert_eq!(
                machine.at((2, Part::Item(at)), step),
                item(at),
                "item {at} at {step}"
            );
            let from = random.next(12_000);
            for width in [1, 2, 4, 8] {
                let mut want = plain
                    .memory
                    .get(from as usize..(from + width) as usize)
                    .map(|bytes| {
                        bytes
                            .iter()
                            .rev()
                            .fold(0, |sum: u64, byte| sum << 8 | u64::from(*byte))
                    });
                // A read that starts inside takes the whole words around it.
                let got = machine.bytes(3, from, width as u32, step);
                if want.is_none()
                    && (from + width) as usize <= plain.memory.len().next_multiple_of(4)
                {
                    want = got;
                }
                assert_eq!(got, want, "{width} bytes at {from} at step {step}");
            }
        }
    }
}

#[test]
fn every_step_of_a_random_run_reads_as_the_plain_one() {
    for seed in 1..40 {
        let (file, all) = random_run(seed, 60);
        check(&read_all(&file), &all, &mut Random(seed));
    }
}

#[test]
fn the_writes_of_an_item_are_those_that_changed_it() {
    for seed in 1..30 {
        let (file, all) = random_run(seed * 77, 80);
        let machine = read_all(&file);
        for at in [0, 1, 5, 17, 300, 1200] {
            let cell = (2, Part::Item(at));
            for step in 0..machine.steps() {
                let before = |step: u32| machine.at(cell, step);
                if let Some(last) = machine.last_write(cell, step) {
                    assert!(last.step <= step);
                    assert_eq!(last.value, before(step));
                } else {
                    assert!(before(step).is_absent());
                }
                // Up to the next write nothing changes.
                let next = machine.next_write(cell, step);
                let until = next.map_or(machine.steps(), |next| next.step);
                assert!(until > step);
                assert!((step..until).all(|later| before(later) == before(step)));
            }
        }
        assert_eq!(all.len(), machine.steps() as usize);
    }
}

#[test]
fn the_events_of_a_step_lead_from_one_state_to_the_next() {
    let (file, all) = random_run(5, 120);
    let machine = read_all(&file);
    let mut now = Plain::default();
    for (step, want) in all.iter().enumerate() {
        for event in machine.events(step as u32) {
            let mut item = |at: u64, value: Value| {
                now.list.resize(now.list.len().max(at as usize + 1), None);
                now.list[at as usize] = value.as_whole();
            };
            match machine.event(event) {
                Event::One((0, Part::Itself), value) => {
                    now.set.insert(0, value.as_whole().unwrap());
                }
                Event::One((2, Part::Item(at)), value) => item(at, value),
                Event::Many(bulk) if bulk.place == 2 => {
                    for at in bulk.from..bulk.from + bulk.count {
                        item(at, machine.bulk_value(bulk, at));
                    }
                }
                _ => {}
            }
        }
        assert_eq!(now.set, want.set);
        let length = |list: &[Option<i64>]| list.iter().rposition(Option::is_some);
        let (got, all) = (length(&now.list), length(&want.list));
        assert_eq!(got, all);
        assert!((0..got.map_or(0, |last| last + 1)).all(|at| now.list[at] == want.list[at]));
    }
}

#[test]
fn a_place_is_found_below_the_one_it_belongs_to() {
    let mut file = File::new();
    file.site(0, true).text("x").text("y").step(0, Some(4));
    file.place(None, 0, LOCAL, 1).place(None, 0, NAME, 0);
    file.place(Some(1), 0, NAME, 1)
        .place(Some(1), 0, Key::Item as u8, 3)
        .set(2, 9)
        .end(1);
    let machine = read_all(&file);
    assert_eq!(machine.roots(), [0, 1]);
    assert_eq!(machine.children(1), [2, 3]);
    assert_eq!(machine.child(1, Key::Item, 3), Some(3));
    assert_eq!(machine.child(1, Key::Item, 0), None);
    assert_eq!(
        (machine.pick(0), machine.position(0), machine.ended),
        (Some(4), (1, 3), Some(0))
    );
    assert!(machine.site.wasm);
    assert_eq!(
        (machine.site.paused, machine.site.sha256.as_str()),
        (7, "ab")
    );
    assert!(read(file.0.as_slice(), 3).unwrap().is_none());
}

#[test]
fn a_kind_of_place_that_is_not_known_is_passed_over_with_all_below_it() {
    let mut file = File::new();
    file.site(0, false).site(1, false);
    for text in ["vm", "kind", "Uint8Array", "tag"] {
        file.text(text);
    }
    file.step(0, None).place(None, 0, NAME, 0); // 0 is vm
    file.place(Some(0), 0, 10, 1) // 1 says what vm is
        .place(Some(0), 0, 11, 3) // 2 is a property whose key is a symbol
        .place(Some(0), 0, 200, 77) // 3 is of a kind that no version has yet
        .place(Some(3), 0, NAME, 0) // 4 and 5 are below it
        .place(Some(4), 0, 201, 0)
        .place(None, 1, 200, 0) // 6 is of another dispatcher
        .place(Some(0), 0, NAME, 3); // 7
    file.0.extend([6, 1, 10, 2]);
    file.set(2, 5).set(3, 6).set(4, 7).set(6, 1).set(7, 8);
    file.list(3).items(3, 400, 0, &[1; 400]);
    file.memory(5, 64, 0, &[1, 2, 3]);
    file.step(0, None).set(7, 9).set(4, 8).end(2);
    let machine = read_all(&file);
    assert_eq!(
        machine.passed_over,
        PassedOver {
            places: 3,
            changes: 6
        }
    );
    assert_eq!(machine.children(0), [1, 2, 7]);
    assert_eq!(machine.roots(), [0]);
    let at = |place, step| machine.at((place, Part::Itself), step);
    assert_eq!((at(7, 0), at(7, 1)), (Value::whole(8), Value::whole(9)));
    assert_eq!(at(2, 1), Value::whole(5));
    assert!((3..7).all(|place| at(place, 1).is_absent() && !machine.is_mine(place)));
    assert_eq!(machine.events(1).len(), 1);
    assert_eq!(machine.path((1, Part::Itself)), "vm.(kind)");
    assert_eq!(machine.path((2, Part::Itself)), "vm[Symbol(tag)]");
    assert_eq!(machine.inner(0, "kind"), Some(1));
    assert!(machine.is_note(1) && !machine.is_note(2) && !machine.is_note(7));
}

#[test]
fn numbers_that_are_not_whole_and_64_bit_integers_keep_their_value() {
    let mut file = File::new();
    file.site(0, false).text("a").place(None, 0, NAME, 0);
    for bits in [
        0.5f64.to_bits(),
        (-0.0f64).to_bits(),
        f64::NAN.to_bits(),
        f64::NAN.to_bits() | 1,
    ] {
        file.step(0, None).0.extend([6, 0, 7]);
        file.0.extend(bits.to_le_bytes());
    }
    file.step(0, None).0.extend([6, 0, 9]);
    file.signed(i64::MIN);
    let machine = read_all(&file);
    let number = |step| machine.number(machine.at((0, Part::Itself), step)).unwrap();
    assert_eq!(number(0), 0.5);
    assert!(number(1) == 0.0 && number(1).is_sign_negative());
    assert!(number(2).is_nan());
    // One NaN after the other is no change.
    assert_eq!(machine.last_write((0, Part::Itself), 3).unwrap().step, 2);
    let whole = machine.at((0, Part::Itself), 4);
    assert_eq!(
        (whole.tag(), machine.integer(whole)),
        (Tag::Int64, Some(i64::MIN))
    );
}

#[test]
fn a_file_that_is_cut_anywhere_is_read_up_to_there() {
    let (file, all) = random_run(11, 12);
    let mut whole = 0;
    for end in 0..file.0.len() {
        match read(&file.0[..end], 0) {
            Ok(Some(machine)) => {
                whole += 1;
                assert!(machine.ended.is_none());
                // The step it was cut in can lack changes; those before are whole.
                let steps = (machine.steps() as usize).saturating_sub(1);
                for (step, plain) in all[..steps].iter().enumerate() {
                    assert_eq!(machine.length(2, step as u32), plain.list.len() as u64);
                }
            }
            Ok(None) => {}
            Err(Unread::Damaged { at, .. }) => assert!(at <= 8 && end < 8, "cut at {end}"),
            Err(other) => panic!("{other}"),
        }
    }
    // Every cut behind the record of the site, inside a record or between two.
    assert!(whole >= file.0.len() - 30, "{whole} of {}", file.0.len());
}

#[test]
fn bytes_that_mean_nothing_are_damage_and_never_a_panic() {
    let (file, _) = random_run(3, 20);
    let mut random = Random(99);
    for _ in 0..4000 {
        let mut bytes = file.0.clone();
        for _ in 0..1 + random.next(4) {
            let at = random.next(bytes.len() as u64) as usize;
            bytes[at] = random.next(256) as u8;
        }
        // A length of gigabytes is a hole, and costs nothing to read over.
        let _ = read(bytes.as_slice(), 0);
    }
}

#[test]
fn an_item_that_is_in_no_list_is_damage() {
    let mut file = File::new();
    file.site(0, false).place(None, 0, 1, 3).step(0, None);
    let read = read(file.end(1).0.as_slice(), 0);
    let Err(Unread::Damaged { what, .. }) = read else {
        panic!("it is read");
    };
    assert_eq!(what, "an item is in no list");
}

#[test]
fn a_memory_takes_the_room_of_what_is_in_it() {
    const LARGE: u64 = 1 << 33;
    let mut file = File::new();
    file.site(0, true).place(None, 0, MEMORY, 0);
    for step in 0..2000 {
        // It grows each time, and is written at its very end.
        file.step(0, Some(1));
        file.memory(0, LARGE + 4 * step, LARGE + 4 * step - 4, &[1, 2, 3, 4]);
    }
    let since = std::time::Instant::now();
    let machine = read_all(file.end(2000));
    let word = |at: u64, step| machine.at((0, Part::Item(at / 4)), step);
    assert_eq!(word(LARGE + 4 * 9, 10).as_whole(), Some(0x0403_0201));
    assert!(word(LARGE + 4 * 9, 9).is_absent());
    assert_eq!(word(1 << 20, 1999).as_whole(), Some(0));
    assert!(since.elapsed().as_secs() < 5, "{:?}", since.elapsed());
}
