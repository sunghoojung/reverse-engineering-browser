//! A machine with what was found out about it: one way to ask what an instruction
//! did, whether the interpreter was written in JavaScript or compiled to
//! WebAssembly.
use super::{
    finder::{
        self, Chosen, Found, Reading, Sure, Verdict, What,
        codes::{Codes, is_near},
        window::Window,
    },
    finder_wasm::{self, Number, Region, WasmFound},
    machine::{Cell, Key, Machine, Part, Write},
    meaning::{Meanings, Told, wasm::WasmMeanings},
    value::{Tag, Value},
};
use std::sync::atomic::{AtomicBool, Ordering};

/// Letters of a text that a line shows. The whole text is read on its own.
pub const SHOWN: u64 = 120;
/// Windows that are looked at when the first says little: the start of a run is
/// often a loader that is another machine than the rest.
const WINDOWS: u32 = 3;
/// One of so many steps has to be understood for a reading to be likely.
const FEW: u32 = 10;

pub enum Kind {
    JavaScript {
        found: Box<Found>,
        meanings: Option<Meanings>,
    },
    WebAssembly {
        found: WasmFound,
        meanings: Option<WasmMeanings>,
    },
    /// Nothing says what a dispatcher in WebAssembly picked, or it has no memory.
    Unread,
}

pub struct Model {
    pub kind: Kind,
}

impl Model {
    /// `None` when `ended` was set before it was done.
    pub fn new(machine: &Machine, chosen: Chosen, ended: &AtomicBool) -> Option<Self> {
        let last = machine.steps().saturating_sub(finder::window::STEPS);
        let starts = (0..WINDOWS)
            .map(|nth| (u64::from(last) * u64::from(nth) / u64::from(WINDOWS - 1)) as u32);
        let mut starts: Vec<u32> = starts.collect();
        starts.dedup();
        let kind = if machine.site.wasm {
            of_wasm(machine, &starts, chosen.position, ended)?
        } else {
            of_js(machine, &starts, chosen, ended)?
        };
        let mut model = Self { kind };
        model.settle(machine);
        (!ended.load(Ordering::Relaxed)).then_some(model)
    }

    /// A reading by which half of the instructions are understood is not one by chance.
    fn settle(&mut self, machine: &Machine) {
        let (from, steps) = self.looked();
        let told = |model: &Self| {
            let is_told = |step: &u32| model.told(machine, *step).is_worked_out();
            (from..from + steps).filter(is_told).count() as u32
        };
        match &self.kind {
            Kind::JavaScript { found, .. }
                if matches!(found.verdict, Verdict::Vm(Sure::Likely)) =>
            {
                let told = told(self);
                self.settle_js(told, steps);
                self.add_reason(told, steps);
            }
            Kind::JavaScript { found, .. } if matches!(found.verdict, Verdict::Vm(_)) => {
                let told = told(self);
                self.add_reason(told, steps);
            }
            // That it runs a program is known there, as that is what the dispatcher read.
            Kind::WebAssembly { found, .. }
                if matches!(found.verdict, Verdict::Vm(Sure::Strong)) =>
            {
                let few = told(self) * FEW < steps;
                if let Kind::WebAssembly { found, .. } = &mut self.kind
                    && few
                {
                    found.verdict = Verdict::Vm(Sure::Likely);
                    let more = "What most of its instructions do was not worked out.";
                    finder::add_note(&mut found.note, more);
                }
            }
            _ => {}
        }
    }

    fn settle_js(&mut self, told: u32, steps: u32) {
        let Kind::JavaScript { found, .. } = &mut self.kind else {
            return;
        };
        if told * 2 >= steps {
            found.verdict = Verdict::Vm(Sure::Strong);
            return;
        }
        // Then nothing says that the operation is the right number of the program.
        if told * FEW < steps {
            found.verdict = Verdict::Vm(Sure::Unsure);
            for role in &mut found.roles {
                role.sure = Sure::Unsure;
            }
        }
        let more = "What most of its instructions do was not worked out, so this rests on how the values move.";
        finder::add_note(&mut found.note, more);
    }

    /// Says what can be the reason when next to nothing is understood of a program that
    /// stays as it is.
    fn add_reason(&mut self, told: u32, steps: u32) {
        let Kind::JavaScript { found, .. } = &mut self.kind else {
            return;
        };
        let is_still = |one: &Reading| one.away > 0 && one.codes.opened == 0 && one.codes.is_one();
        if told * FEW < steps && found.reading.as_ref().is_some_and(is_still) {
            let more = "The program may be decrypted as it runs. Then the operation is not a number that stands in it, and the one shown here is wrong.";
            finder::add_note(&mut found.note, more);
        }
    }

    pub fn verdict(&self) -> (&Verdict, &str) {
        match &self.kind {
            Kind::JavaScript { found, .. } => (&found.verdict, &found.note),
            Kind::WebAssembly { found, .. } => (&found.verdict, &found.note),
            Kind::Unread => (
                &Verdict::No,
                "The replay has no memory of this instance, or not what its dispatcher picked.",
            ),
        }
    }

    /// How much speaks for its being a machine, to compare two dispatchers.
    pub fn weight(&self) -> f64 {
        let sure = match self.verdict().0 {
            Verdict::Vm(Sure::Strong) => 1.0,
            Verdict::Vm(Sure::Likely) => 0.5,
            Verdict::Vm(Sure::Unsure) => 0.1,
            Verdict::No => return 0.0,
        };
        let (told, steps) = match &self.kind {
            Kind::JavaScript { found, .. } => (found.roles.len() as f64, f64::from(found.steps)),
            Kind::WebAssembly { found, .. } => (
                found.reading.as_ref().map_or(0, |one| one.regions.len()) as f64,
                f64::from(found.steps),
            ),
            Kind::Unread => return 0.0,
        };
        sure * (1.0 + told.min(8.0) / 8.0) * steps
    }

    /// The steps the finder looked at: the first, and how many.
    pub fn looked(&self) -> (u32, u32) {
        match &self.kind {
            Kind::JavaScript { found, .. } => (found.from, found.steps),
            Kind::WebAssembly { found, .. } => (found.from, found.steps),
            Kind::Unread => (0, 0),
        }
    }

    pub fn position(&self) -> Option<Cell> {
        match &self.kind {
            Kind::JavaScript { found, .. } => found.reading.as_ref().map(|one| one.position),
            Kind::WebAssembly { found, .. } => found.reading.as_ref().map(|one| one.position),
            Kind::Unread => None,
        }
    }

    /// How far from the position the operation stands, and where it can be as well when
    /// nothing tells which is right.
    pub fn operation_offsets(&self) -> [Option<i64>; 2] {
        match &self.kind {
            Kind::JavaScript { found, .. } => [
                found.reading.as_ref().map(|one| one.off),
                found.other_offset,
            ],
            _ => [None, None],
        }
    }

    /// Whether the operation of the steps can be another number just as well.
    pub fn is_doubted(&self) -> bool {
        matches!(&self.kind, Kind::JavaScript { found, .. } if found.doubted)
    }

    /// Where in the program the instruction of a step stands.
    pub fn place(&self, machine: &Machine, step: u32) -> Option<i64> {
        match &self.kind {
            Kind::JavaScript { found, .. } => found.reading.as_ref()?.at(machine, step),
            Kind::WebAssembly { found, .. } => found.reading.as_ref()?.at(machine, step),
            Kind::Unread => None,
        }
    }

    /// The programs that the interpreter ran. One in WebAssembly has them all in its
    /// memory, where each place is another.
    pub fn codes(&self) -> Option<&Codes> {
        match &self.kind {
            Kind::JavaScript { found, .. } => found.reading.as_ref().map(|one| &one.codes),
            _ => None,
        }
    }

    /// Whether an instruction led into another program, and the place is of that.
    pub fn is_other_program(&self, machine: &Machine, place: u32, step: u32) -> bool {
        self.code(step) != self.code(step + 1)
            && matches!(&self.kind, Kind::JavaScript { found, .. }
                if found.reading.as_ref().is_some_and(|one| one.code.has(machine, place)))
    }

    /// Whether an item that a step changed is of the next instruction, which is decrypted
    /// where it stands, or of the last one, which is put back.
    pub fn is_opened(&self, machine: &Machine, (place, item): (u32, u64), step: u32) -> bool {
        let Kind::JavaScript { found, .. } = &self.kind else {
            return false;
        };
        let Some(one) = (found.reading.as_ref()).filter(|one| one.codes.opened > 0) else {
            return false;
        };
        let at = |step| machine.at(one.position, step).as_whole();
        let item = one.code.item(machine, place, Some(item)).flatten();
        item.is_some_and(|item| is_near(item, [at(step + 1), at(step)]))
    }

    /// Which of them ran at a step, by its number.
    pub fn code(&self, step: u32) -> u32 {
        self.codes().map_or(0, |codes| codes.at(step))
    }

    /// The operation of a step, as a value that can be told from others.
    pub fn op(&self, machine: &Machine, step: u32) -> Option<Value> {
        match &self.kind {
            Kind::JavaScript { found, .. } => found.reading.as_ref()?.op(machine, step),
            Kind::WebAssembly { found, .. } => {
                found.reading.as_ref()?.op(machine, step).map(Value::whole)
            }
            Kind::Unread => None,
        }
    }

    /// The numbers of the instruction of a step, from its operation on, and the parts of
    /// them that can be one.
    pub fn numbers(&self, machine: &Machine, step: u32, most: i64) -> Vec<Option<Value>> {
        let whole = |number: Option<i64>| number.map(Value::whole);
        match &self.kind {
            Kind::JavaScript { found, .. } => {
                let Some((one, at)) = found
                    .reading
                    .as_ref()
                    .and_then(|one| Some((one, one.at(machine, step)?)))
                else {
                    return Vec::new();
                };
                let all = (0..most).map(|ahead| one.code.read(machine, step, at + ahead));
                let parts = one.operands.iter();
                let parts = parts.map(|which| whole(one.operand(machine, step, *which)));
                all.chain(parts).collect()
            }
            Kind::WebAssembly { found, .. } => {
                let Some(one) = &found.reading else {
                    return Vec::new();
                };
                let number = |ahead| one.number(machine, step, ahead, one.width);
                let number = |ahead| whole(number(ahead).map(|number| number as i64));
                let fields = one.regions.iter().filter_map(|region| region.field);
                let fields = fields.map(|field| whole(one.field(machine, step, field)));
                (0..most).map(number).chain(fields).collect()
            }
            Kind::Unread => Vec::new(),
        }
    }

    pub fn op_words(&self, machine: &Machine, op: Value) -> String {
        words(machine, op)
    }

    /// Whether the operations are what the dispatcher picked, as the program could
    /// not be read.
    pub fn is_sealed(&self) -> bool {
        matches!(&self.kind, Kind::WebAssembly { found, .. } if found.reading.as_ref().is_some_and(|one| one.sealed))
    }

    pub fn told(&self, machine: &Machine, step: u32) -> Told {
        match &self.kind {
            Kind::JavaScript {
                found,
                meanings: Some(meanings),
            } => match &found.reading {
                Some(reading) => meanings.at(machine, reading, step),
                None => Told::default(),
            },
            Kind::WebAssembly {
                found,
                meanings: Some(meanings),
            } => match &found.reading {
                Some(reading) => meanings.at(machine, reading, step),
                None => Told::default(),
            },
            _ => Told::default(),
        }
    }

    /// The cell that a step is known to have written, whether it changed or not.
    pub fn wrote(&self, machine: &Machine, step: u32) -> Option<Cell> {
        match &self.kind {
            Kind::JavaScript {
                found,
                meanings: Some(meanings),
            } => meanings.wrote(machine, found.reading.as_ref()?, step),
            Kind::WebAssembly { .. } => {
                let told = self.told(machine, step);
                told.writes.filter(|_| told.right.is_some() && told.sure)
            }
            _ => None,
        }
    }

    /// Whether a cell is a slot of a stack that a number points into, behind its top.
    pub fn is_off(&self, machine: &Machine, cell: Cell, step: u32) -> bool {
        match &self.kind {
            Kind::JavaScript {
                found,
                meanings: Some(meanings),
            } => {
                let reading = found.reading.as_ref();
                reading.is_some_and(|one| meanings.is_off(machine, one, cell, step))
            }
            _ => false,
        }
    }

    /// The number that says where the top of the stack is that a step is told of.
    pub fn top_pointer(&self) -> Option<Cell> {
        match &self.kind {
            Kind::JavaScript { meanings, .. } => meanings.as_ref()?.top_pointer(),
            _ => match self
                .regions()
                .iter()
                .find(|region| region.has_top())?
                .pointer
            {
                Number::Cell(cell) => Some(cell),
                Number::Fixed => None,
            },
        }
    }

    pub fn regions(&self) -> &[Region] {
        match &self.kind {
            Kind::WebAssembly { found, .. } => {
                found.reading.as_ref().map_or(&[], |one| &one.regions)
            }
            _ => &[],
        }
    }

    /// The memory a machine in WebAssembly works in.
    pub fn memory(&self) -> Option<u32> {
        match &self.kind {
            Kind::WebAssembly { found, .. } => found.reading.as_ref().map(|one| one.memory),
            _ => None,
        }
    }

    /// The region an address of a memory is in, and the first address of its slot.
    pub fn slot_of(&self, at: i64) -> Option<(&Region, i64)> {
        let region = self
            .regions()
            .iter()
            .find(|one| (one.from..one.to).contains(&at))?;
        Some((
            region,
            region.from + (at - region.from) / region.size * region.size,
        ))
    }

    /// The cell a slot of a memory starts with, and any other cell itself.
    pub fn slot_cell(&self, machine: &Machine, cell: Cell) -> Cell {
        match cell {
            (place, Part::Item(word)) if machine.is_memory(place) => {
                let slot = self.slot_of(word as i64 * 4);
                slot.map_or(cell, |(_, at)| (place, Part::Item(at as u64 / 4)))
            }
            _ => cell,
        }
    }

    /// Whether two cells are of one value.
    pub fn is_same(&self, machine: &Machine, a: Cell, b: Cell) -> bool {
        a == b || self.slot_cell(machine, a) == self.slot_cell(machine, b)
    }

    /// The last instruction that changed what a cell is about. A slot of a memory
    /// can be more than the four bytes of a cell.
    pub fn last_write(&self, machine: &Machine, cell: Cell, step: u32) -> Option<Write> {
        let words = self.words_of(machine, cell);
        words
            .into_iter()
            .filter_map(|word| machine.last_write(word, step))
            .max_by_key(|write| write.step)
    }

    pub fn next_write(&self, machine: &Machine, cell: Cell, step: u32) -> Option<Write> {
        let words = self.words_of(machine, cell);
        words
            .into_iter()
            .filter_map(|word| machine.next_write(word, step))
            .min_by_key(|write| write.step)
    }

    fn words_of(&self, machine: &Machine, cell: Cell) -> Vec<Cell> {
        if let (place, Part::Item(word)) = cell
            && machine.is_memory(place)
            && let Some((region, at)) = self.slot_of(word as i64 * 4)
        {
            let first = at as u64 / 4;
            return (first..first + region.size.min(8) as u64 / 4)
                .map(|word| (place, Part::Item(word)))
                .collect();
        }
        vec![cell]
    }

    /// What a cell holds at a step, for people.
    pub fn value(&self, machine: &Machine, cell: Cell, step: u32) -> String {
        if let (place, Part::Item(word)) = cell
            && machine.is_memory(place)
            && let Kind::WebAssembly {
                found,
                meanings: Some(meanings),
            } = &self.kind
            && let Some(reading) = &found.reading
            && let Some((region, at)) = self.slot_of(word as i64 * 4)
        {
            return meanings.shown(machine, reading, at, region.size, step);
        }
        let value = machine.at(cell, step);
        match value.tag() {
            Tag::Same => format!(
                "same as {}",
                machine.path((value.bits() as u32, Part::Itself))
            ),
            Tag::List | Tag::Object => match place_of(machine, cell) {
                Some(place) => holds_words(machine, place, value.tag() == Tag::List, step),
                None => words(machine, value),
            },
            _ => words(machine, value),
        }
    }

    /// How a cell is called at a step: by its slot, when it is one. A frame of a
    /// machine counts its registers from its own first one.
    pub fn name(&self, machine: &Machine, cell: Cell, step: u32) -> String {
        let (place, part) = cell;
        match part {
            Part::Item(word) if machine.is_memory(place) => {
                let at = word as i64 * 4;
                match self.slot_of(at) {
                    Some((region, slot)) => slot_name(machine, region, slot, step),
                    None => format!("memory[{at}]"),
                }
            }
            Part::Item(at) => format!("{}[{at}]", machine.short(place)),
            Part::Length => format!("{}.length", machine.short(place)),
            Part::Itself => machine.short(place),
        }
    }
}

/// The name of the slot at an address, as the instructions of a step have it.
pub fn slot_name(machine: &Machine, region: &Region, slot: i64, step: u32) -> String {
    let number = if region.is_stack() {
        Some(region.depth(slot))
    } else {
        region.number(machine, step, slot)
    };
    format!(
        "{}[{}]",
        region_name(region),
        number.unwrap_or((slot - region.from) / region.size)
    )
}

pub fn region_name(region: &Region) -> &'static str {
    match region.what {
        What::Stack => "stack",
        What::Variables => "variables",
        _ => "registers",
    }
}

fn of_js(machine: &Machine, starts: &[u32], chosen: Chosen, ended: &AtomicBool) -> Option<Kind> {
    let mut best: Option<Found> = None;
    for from in starts {
        let window = Window::new(machine, *from, finder::window::STEPS);
        let found = finder::find(&window, chosen, ended)?;
        let sure = matches!(found.verdict, Verdict::Vm(Sure::Strong));
        if best.as_ref().is_none_or(|best| found.weight > best.weight) {
            best = Some(found);
        }
        if sure {
            break;
        }
    }
    Some(match best {
        Some(mut found) => {
            if let Some(one) = &mut found.reading {
                one.code.widen(machine);
                let at = |step| machine.at(one.position, step).as_whole();
                one.codes = one.code.codes(machine, at);
            }
            let meanings = found
                .reading
                .as_ref()
                .map(|reading| Meanings::new(machine, &found, reading, ended));
            Kind::JavaScript {
                found: Box::new(found),
                meanings,
            }
        }
        None => Kind::Unread,
    })
}

fn of_wasm(
    machine: &Machine,
    starts: &[u32],
    position: Option<Cell>,
    ended: &AtomicBool,
) -> Option<Kind> {
    let mut best: Option<WasmFound> = None;
    for from in starts {
        if ended.load(Ordering::Relaxed) {
            return None;
        }
        let Some(found) = finder_wasm::find(machine, (*from, finder_wasm::STEPS), position, ended)
        else {
            continue;
        };
        let named = found
            .reading
            .as_ref()
            .is_some_and(|reading| !reading.regions.is_empty());
        let sure = matches!(found.verdict, Verdict::Vm(Sure::Strong)) && named;
        if best.as_ref().is_none_or(|best| found.weight > best.weight) {
            best = Some(found);
        }
        if sure {
            break;
        }
    }
    let kind = match best {
        Some(mut found) => {
            let meanings = WasmMeanings::new(machine, &mut found, ended);
            Kind::WebAssembly { found, meanings }
        }
        None => Kind::Unread,
    };
    Some(kind)
}

/// The place that holds what is inside a cell's object.
pub fn place_of(machine: &Machine, (place, part): Cell) -> Option<u32> {
    match part {
        Part::Itself => Some(place),
        Part::Item(at) => machine.child(place, Key::Item, at),
        Part::Length => None,
    }
}

/// Items and names of an object that a line shows.
const PREVIEW: u64 = 6;

/// What a list or an object is, with the start of what it holds.
fn holds_words(machine: &Machine, place: u32, list: bool, step: u32) -> String {
    let inner = |name: &str| {
        let child = machine.inner(place, name)?;
        let value = machine.at((child, Part::Itself), step);
        (!value.is_absent()).then_some(value)
    };
    if let (Some(source), Some(flags)) = (inner("source"), inner("flags")) {
        let text = |value: Value| machine.texts.shown(value.bits(), SHOWN);
        return format!("/{}/{}", text(source), text(flags));
    }
    let kind = kind(machine, place, step);
    if let Some(value) = inner("value") {
        return format!(
            "{} {}",
            kind.as_deref().unwrap_or("object"),
            words(machine, value)
        );
    }
    let cut = |out: Vec<String>| -> String {
        let all = out.join(", ");
        let mut cut: String = all.chars().take(SHOWN as usize).collect();
        if cut.len() < all.len() {
            cut.push_str("...");
        }
        cut
    };
    let item = |at: u64| words(machine, machine.at((place, Part::Item(at)), step));
    if list {
        let long = machine.length(place, step);
        let mut out: Vec<String> = (0..long.min(PREVIEW)).map(item).collect();
        if long > PREVIEW {
            out.push("...".into());
        }
        let kind = kind.as_deref().unwrap_or("list");
        return format!("{kind} of {long}: [{}]", cut(out));
    }
    let (items, more) = machine.items(place, step, 0, PREVIEW as usize);
    let mut out: Vec<String> = items
        .into_iter()
        .map(|at| format!("{at}: {}", item(at)))
        .collect();
    let names = names(machine, place, step).map(|child| machine.own_name(child));
    let left = PREVIEW as usize + 1 - out.len();
    out.extend(names.take(left));
    if out.len() > PREVIEW as usize || more.is_some() {
        out.truncate(PREVIEW as usize);
        out.push("...".into());
    }
    format!("{} {{{}}}", kind.as_deref().unwrap_or("object"), cut(out))
}

/// What an object is, when it is not a plain one: a kind of the language, such as
/// `Map`, or the class that made it.
pub fn kind(machine: &Machine, place: u32, step: u32) -> Option<String> {
    let text = |name: &str| {
        let value = machine.at((machine.inner(place, name)?, Part::Itself), step);
        (value.tag() == Tag::Text).then(|| machine.texts.shown(value.bits(), SHOWN))
    };
    text("kind").or_else(|| text("class"))
}

/// What an object has besides its items at a step, by name or by another key.
pub fn names(machine: &Machine, place: u32, step: u32) -> impl Iterator<Item = u32> + '_ {
    let children = machine.children(place).iter().copied();
    children.filter(move |child| {
        machine.place(*child).kind != Key::Item
            && !machine.is_note(*child)
            && !machine.at((*child, Part::Itself), step).is_absent()
    })
}

/// A value as a page would write it. What JSON has no word for is in words.
pub fn words(machine: &Machine, value: Value) -> String {
    match value.tag() {
        Tag::Absent => "nothing".into(),
        Tag::Undefined => "undefined".into(),
        Tag::Null => "null".into(),
        Tag::True => "true".into(),
        Tag::False => "false".into(),
        Tag::NotSet => "not set yet".into(),
        Tag::Whole | Tag::Word => value.as_whole().unwrap_or(0).to_string(),
        Tag::Int64 => machine.integer(value).unwrap_or(0).to_string(),
        Tag::Number => machine
            .number(value)
            .map_or_else(|| "?".into(), number_words),
        Tag::BigInt => format!("{}n", machine.texts.shown(value.bits(), SHOWN)),
        Tag::Text => {
            let text = machine.texts.shown(value.bits(), SHOWN);
            let quoted = serde_json::Value::from(text).to_string();
            match machine.texts.unit_count(value.bits()) {
                Some(units) if units as u64 > SHOWN => format!("{quoted}... ({units} characters)"),
                _ => quoted,
            }
        }
        Tag::Symbol => format!("symbol {}", machine.texts.shown(value.bits(), SHOWN)),
        Tag::Function => match machine.texts.shown(value.bits(), SHOWN) {
            name if name.is_empty() => "a function".into(),
            name => format!("function {name}"),
        },
        Tag::Object => "an object".into(),
        Tag::List => "a list".into(),
        Tag::Same => "the same object as elsewhere".into(),
        Tag::Accessor => "a getter".into(),
        Tag::Outside => "an object of the browser".into(),
        Tag::LeftOut => "left out".into(),
        Tag::Other => "something else".into(),
    }
}

/// A number as JavaScript writes it.
pub fn number_words(number: f64) -> String {
    if number.is_nan() {
        "NaN".into()
    } else if number.is_infinite() {
        if number > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        }
    } else if number != 0.0 && !(1e-6..1e21).contains(&number.abs()) {
        let text = format!("{number:e}");
        if number.abs() < 1.0 {
            text
        } else {
            text.replace('e', "e+")
        }
    } else {
        number.to_string()
    }
}

/// A cell in an answer and back: `12` is what stands at place 12, `12.length`,
/// `12[7]` an item, and `12@4096` four bytes of a memory.
pub fn id(machine: &Machine, (place, part): Cell) -> String {
    match part {
        Part::Itself => place.to_string(),
        Part::Length => format!("{place}.length"),
        Part::Item(at) if machine.is_memory(place) => format!("{place}@{}", at * 4),
        Part::Item(at) => format!("{place}[{at}]"),
    }
}

pub fn parse_id(machine: &Machine, text: &str) -> Option<Cell> {
    let (place, part) = if let Some(place) = text.strip_suffix(".length") {
        (place, Part::Length)
    } else if let Some((place, at)) = text.split_once('@') {
        (place, Part::Item(at.parse::<u64>().ok()? / 4))
    } else if let Some((place, at)) = text.strip_suffix(']').and_then(|text| text.split_once('[')) {
        (place, Part::Item(at.parse().ok()?))
    } else {
        (text, Part::Itself)
    };
    let place = place
        .parse()
        .ok()
        .filter(|place| *place < machine.places())?;
    let memory = machine.is_memory(place);
    (memory == text.contains('@') || part == Part::Length || memory && part == Part::Itself)
        .then_some((place, part))
}
