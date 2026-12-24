//! What a machine is made of, one row for each thing that has a role.
use super::{
    finder::{
        Role, Sure, What, grouped,
        window::{behind, standing},
    },
    finder_wasm::{Number, Region, WasmFound, WasmReading},
    machine::{Cell, Machine, Part},
    model::{self, Kind, Model},
    value::Tag,
};

/// What is behind a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Holds {
    Value(Cell),
    /// The items of a list, or of an object that has some, by its place.
    List(u32),
    /// The slots of a region of a memory, by its number.
    Slots(usize),
    /// Bytes of a memory from one address up to another.
    Bytes(u32, u64, u64),
}

pub struct Row {
    pub id: String,
    pub name: String,
    pub what: What,
    pub sure: Sure,
    pub why: String,
    pub holds: Holds,
    /// The row it is a second name of.
    pub twin: Option<String>,
    /// A program that the machine writes to as well.
    pub also_memory: bool,
}

/// Every row, what the machine runs first.
pub fn rows(model: &Model, machine: &Machine) -> Vec<Row> {
    match &model.kind {
        Kind::JavaScript { found, .. } => {
            let mut rows: Vec<Row> = found
                .roles
                .iter()
                .map(|role| of_role(machine, role, found.from))
                .collect();
            sort(&mut rows);
            rows
        }
        Kind::WebAssembly { found, .. } => match &found.reading {
            Some(reading) => of_reading(machine, reading, found),
            None => Vec::new(),
        },
        Kind::Unread => Vec::new(),
    }
}

/// Puts what is known best first.
pub fn sort(rows: &mut [Row]) {
    rows.sort_by_key(|row| order(row.what));
}

fn order(what: What) -> u8 {
    match what {
        What::Position => 0,
        What::Program => 1,
        What::Instruction => 2,
        What::Registers | What::Variables | What::Register => 3,
        What::Stack => 4,
        What::StackPointer | What::Pointer => 5,
        What::Memory => 6,
        What::Output => 7,
        What::Flag | What::Counter => 8,
        What::Handlers => 9,
        What::Alias => 10,
        What::Scratch => 11,
        What::Unknown => 12,
    }
}

fn of_role(machine: &Machine, role: &Role, step: u32) -> Row {
    let place = model::place_of(machine, role.cell).filter(|_| role.what != What::Alias);
    let list = place.filter(|place| has_items(machine, *place, step));
    Row {
        id: model::id(machine, role.cell),
        name: machine.path(role.cell),
        what: role.what,
        sure: role.sure,
        why: role.why.clone(),
        holds: list.map_or(Holds::Value(role.cell), Holds::List),
        twin: role.twin.map(|twin| model::id(machine, twin)),
        also_memory: role.also_memory,
    }
}

/// Whether a place has a list, or an object with items, such as registers kept in a
/// `Map`.
fn has_items(machine: &Machine, place: u32, step: u32) -> bool {
    let (place, value) = behind(machine, place, step);
    let lengths = || machine.writes((place, Part::Length), 0, machine.steps() - 1);
    match value.tag() {
        Tag::List => true,
        Tag::Object => lengths().any(|write| write.value.as_whole() > Some(0)),
        _ => false,
    }
}

/// The place whose items a list has at a step. It can be the same as another one, and
/// a variable can hold something else for a while.
pub fn list_at(machine: &Machine, place: u32, step: u32) -> Option<u32> {
    let (place, value) = behind(machine, place, step);
    matches!(value.tag(), Tag::List | Tag::Object).then_some(place)
}

/// Whether a list is ever the same as one at another place.
pub fn moves(machine: &Machine, place: u32) -> bool {
    let mut writes = machine.writes(standing(machine, place), 0, machine.steps() - 1);
    writes.any(|write| write.value.tag() == Tag::Same)
}

/// Items of a list at a step.
pub fn length(machine: &Machine, place: u32, step: u32) -> u64 {
    list_at(machine, place, step).map_or(0, |place| machine.length(place, step))
}

/// The number of a region in an answer.
pub fn region_id(nth: usize) -> String {
    format!("slots{nth}")
}

fn of_reading(machine: &Machine, reading: &WasmReading, found: &WasmFound) -> Vec<Row> {
    let step = found.from;
    let row = |id: String, name: String, what, why: String, holds| Row {
        id,
        name,
        what,
        sure: Sure::Strong,
        why,
        holds,
        twin: None,
        also_memory: false,
    };
    let value = |cell: Cell, what, why: String| {
        row(
            model::id(machine, cell),
            number_name(machine, cell),
            what,
            why,
            Holds::Value(cell),
        )
    };
    let mut rows = vec![value(
        reading.position,
        What::Position,
        position_words(reading),
    )];
    let memory = reading.memory;
    if !reading.sealed
        && let Some((from, to)) = program(machine, reading, step)
    {
        let why = "The dispatcher picked by what stands here at the position.".into();
        rows.push(row(
            format!("{memory}@{from}"),
            "program".into(),
            What::Program,
            why,
            Holds::Bytes(memory, from, to),
        ));
    }
    let mut pointers: Vec<Cell> = vec![reading.position];
    for (nth, region) in reading.regions.iter().enumerate() {
        rows.push(Row {
            sure: region.sure,
            ..row(
                region_id(nth),
                region_row_name(reading, nth),
                region.what,
                region.why.clone(),
                Holds::Slots(nth),
            )
        });
        if let Number::Cell(cell) = region.pointer
            && !pointers.contains(&cell)
        {
            pointers.push(cell);
            let (what, why) = pointer_words(region);
            rows.push(value(cell, what, why));
        }
    }
    let found = found.locals.iter();
    for (cell, count) in found.filter(|(cell, _)| !pointers.contains(cell)) {
        let why = format!(
            "It changed on {} of the steps that were looked at. It can be a value of the VM, or one its handlers keep for themselves.",
            grouped(*count)
        );
        rows.push(Row {
            sure: Sure::Unsure,
            ..value(*cell, What::Unknown, why)
        });
    }
    let size = machine.length(memory, step);
    let why = "The whole memory of this instance.".into();
    rows.push(row(
        memory.to_string(),
        "memory".into(),
        What::Memory,
        why,
        Holds::Bytes(memory, 0, size),
    ));
    sort(&mut rows);
    rows
}

fn position_words(reading: &WasmReading) -> String {
    let (hits, seen) = (grouped(reading.hits), grouped(reading.seen));
    if reading.sealed {
        format!(
            "It moves on through a program that cannot be read, and where it stands tells which handler runs, on {hits} of {seen} returns to a place."
        )
    } else {
        format!(
            "The number of the program it points at tells which handler runs. Checked between different places in the program, that is right at {hits} of {seen}. It stood at {} places, which hold {} different instructions.",
            grouped(reading.places),
            grouped(reading.kinds)
        )
    }
}

fn pointer_words(region: &Region) -> (What, String) {
    let name = model::region_name(region);
    if region.is_stack() {
        (
            What::StackPointer,
            "It moves with every push and pop: the top of the stack is where it points.".into(),
        )
    } else {
        (
            What::Pointer,
            format!("The {name} are counted from where it points."),
        )
    }
}

/// Two regions with one name have a number.
fn region_row_name(reading: &WasmReading, nth: usize) -> String {
    let name = |region: &Region| model::region_name(region);
    let own = name(&reading.regions[nth]);
    match reading.regions[..nth]
        .iter()
        .filter(|region| name(region) == own)
        .count()
    {
        0 => own.into(),
        before => format!("{own} {}", before + 1),
    }
}

fn number_name(machine: &Machine, cell: Cell) -> String {
    match cell.1 {
        Part::Item(word) if machine.is_memory(cell.0) => format!("memory[{}]", word * 4),
        _ => machine.path(cell),
    }
}

/// The addresses of the program that ran.
fn program(machine: &Machine, reading: &WasmReading, step: u32) -> Option<(u64, u64)> {
    let last = machine.steps() - 1;
    let (mut from, mut to) = (u64::MAX, 0);
    for step in (step..=last).chain(0..step) {
        let Some(at) = reading
            .at(machine, step)
            .and_then(|at| u64::try_from(at).ok())
        else {
            continue;
        };
        from = from.min(at);
        to = to.max(at + u64::from(reading.width));
    }
    (from < to).then_some((from, to))
}
