//! What the sources of a rule hold at a step.
use super::{keep::TEXT, *};

impl Reader<'_> {
    pub(super) fn operand(&self, which: Operand, step: u32) -> Option<i64> {
        self.reading.operand(self.machine, step, which)
    }

    pub(super) fn register(&self, which: Operand, step: u32) -> Option<Cell> {
        let number = self.operand(which, step)?;
        if let Some(names) = &self.parts.names {
            return names.places.get(&number).map(|place| whole(*place));
        }
        let slot = u64::try_from(self.parts.turn().of(number)).ok()?;
        Some((self.parts.registers?, Part::Item(slot)))
    }

    pub(super) fn held(&self, cell: Cell, step: u32) -> Option<Value> {
        let value = self.machine.at(cell, step);
        (!value.is_absent()).then_some(value)
    }

    /// The cell a source reads.
    pub(super) fn cell(&self, source: Source, step: u32) -> Option<Cell> {
        match source {
            Source::Number(_) | Source::Turned(_) | Source::Joined(_) | Source::Always(_) => None,
            Source::Register(which) => self.register(which, step),
            Source::Table(list, which) => Some((
                list,
                Part::Item(u64::try_from(self.operand(which, step)?).ok()?),
            )),
            Source::TableAtTop(list) => {
                let top = self
                    .held(self.cell(Source::Stack(1), step)?, step)?
                    .as_whole()?;
                Some((list, Part::Item(u64::try_from(top).ok()?)))
            }
            Source::Memory(which) => {
                let memory = self.parts.memory?;
                let at = self.held(self.register(which, step)?, step)?.as_whole()?;
                let length = self.machine.length(memory, step) as i64;
                (length > 0).then(|| (memory, Part::Item(at.rem_euclid(length) as u64)))
            }
            Source::Stack(from) => {
                let stack = self.parts.stack?;
                let length = self.machine.length(stack.list, step) as i64;
                let at = match stack.top {
                    None => length - from as i64,
                    Some(top) if from == 1 => top.at(self.machine, step)?,
                    Some(top) if top.way == 0 => return None,
                    Some(top) => top.at(self.machine, step)? - top.way * (from as i64 - 1),
                };
                (0..length)
                    .contains(&at)
                    .then_some((stack.list, Part::Item(at as u64)))
            }
            Source::Single(place) => Some(whole(place)),
        }
    }

    /// What a cell holds, and for an object the place it stands at, by which two
    /// cells that hold one object can be told.
    pub(super) fn identity(&self, cell: Cell, step: u32) -> Option<Value> {
        let value = self.held(cell, step)?;
        let place = match (value.tag(), cell.1) {
            (Tag::Same, _) => behind(self.machine, value.bits() as u32, step).0,
            (Tag::Object | Tag::List, Part::Item(at)) => {
                self.machine.child(cell.0, Key::Item, at)?
            }
            (Tag::Object | Tag::List, _) => cell.0,
            _ => return Some(value),
        };
        Some(Value::new(Tag::Same, place.into()))
    }

    pub(super) fn joined(&self, which: Joined, step: u32) -> Option<f64> {
        let at = self.reading.at(self.machine, step)? + i64::from(which.ahead);
        let mut number = 0u64;
        for nth in 0..i64::from(which.count) {
            let nth = if which.big {
                nth
            } else {
                i64::from(which.count) - 1 - nth
            };
            let byte = self
                .reading
                .code
                .read(self.machine, step, at + nth)?
                .as_whole()?;
            number = number << 8 | u64::try_from(byte).ok().filter(|byte| *byte <= 0xff)?;
        }
        Some(if which.count == 8 {
            f64::from_bits(number)
        } else {
            number as f64
        })
    }

    pub(super) fn read(&self, source: Source, step: u32) -> Option<Value> {
        match source {
            Source::Joined(which) => {
                let number = self.joined(which, step)?;
                (number.trunc() == number && number.abs() <= 9e15)
                    .then(|| Value::whole(number as i64))
            }
            Source::Always(number) => Some(Value::whole(number.into())),
            Source::Number(which) => self.operand(which, step).map(Value::whole),
            Source::Turned(which) => Some(Value::whole(
                self.parts.turn().of(self.operand(which, step)?),
            )),
            Source::Table(list, _) | Source::TableAtTop(list) => {
                let (_, Part::Item(at)) = self.cell(source, step)? else {
                    return None;
                };
                // A text is a table of letters.
                let text = self.machine.at(standing(self.machine, list), step);
                if text.tag() == Tag::Text {
                    let unit = self.machine.texts.unit(text.bits(), at)?;
                    return Some(Value::whole(unit.into()));
                }
                self.identity((list, Part::Item(at)), step)
            }
            _ => self.identity(self.cell(source, step)?, step),
        }
    }

    /// What `a[b]` is, when `a` is a text or something that was followed.
    pub(super) fn member(&self, a: Value, b: Value, step: u32) -> Option<Got> {
        let machine = self.machine;
        let key = (b.tag() == Tag::Text).then(|| machine.texts.read(b.bits(), 64));
        let length = key.as_deref() == Some(b"length");
        match (a.tag(), b.as_whole()) {
            (Tag::Text, Some(at)) => Some(Got::Letter(
                machine.texts.unit(a.bits(), u64::try_from(at).ok()?)?,
            )),
            (Tag::Text, None) if length => {
                Some(Got::Number(machine.texts.unit_count(a.bits())? as f64))
            }
            (Tag::Same, Some(at)) => {
                let cell = (a.bits() as u32, Part::Item(u64::try_from(at).ok()?));
                self.identity(cell, step).map(Got::Value)
            }
            (Tag::Same, None) => {
                let place = a.bits() as u32;
                let own = machine.children(place).iter().find(|child| {
                    let one = machine.place(**child);
                    one.kind == Key::Name && one.key == b.bits() && b.tag() == Tag::Text
                });
                let own = own
                    .and_then(|child| self.identity(whole(*child), step))
                    .map(Got::Value);
                let count = length.then(|| Got::Number(machine.length(place, step) as f64));
                own.or(count).or(Some(Got::Method(b)))
            }
            // What a text, a function or an object of the browser has is not kept. A
            // function it gives has the name it was asked for by.
            _ if key.is_some() => Some(Got::Method(b)),
            _ => None,
        }
    }

    pub(super) fn combine(&self, a: Value, operator: Operator, b: Value, step: u32) -> Option<Got> {
        if operator == Operator::Member {
            return self.member(a, b, step);
        }
        if operator == Operator::Add && a.tag() == Tag::Text && b.tag() == Tag::Text {
            return Some(Got::Joined(a, b));
        }
        if operator.compares() {
            return self.compare(a, operator, b).map(Got::Truth);
        }
        let number = operator.of(self.as_number(a)?, self.as_number(b)?);
        Some(Got::Number(number))
    }

    /// What a page's operator says of two values. Nothing where it would first make
    /// another value of one.
    pub(super) fn compare(&self, a: Value, operator: Operator, b: Value) -> Option<bool> {
        let is_number = |value: Value| matches!(value.tag(), Tag::Whole | Tag::Number);
        let texts = &self.machine.texts;
        let equal = match operator {
            Operator::Equal | Operator::Unequal if !is_number(a) || !is_number(b) => {
                let whole = |value: Value| {
                    !matches!(value.tag(), Tag::LeftOut | Tag::Other)
                        && (value.tag() != Tag::Text || texts.len(value.bits()) <= TEXT)
                };
                if !whole(a) || !whole(b) {
                    return None;
                }
                let text = a.tag() == Tag::Text && b.tag() == Tag::Text;
                a == b || text && texts.read(a.bits(), TEXT) == texts.read(b.bits(), TEXT)
            }
            _ => return Some(operator.of(self.as_number(a)?, self.as_number(b)?) != 0.0),
        };
        Some(equal == (operator == Operator::Equal))
    }

    pub(super) fn turned(&self, single: Single, value: Value) -> Option<Got> {
        match (single, value.tag()) {
            (Single::Not, Tag::LeftOut | Tag::Other) => None,
            (Single::Not, _) => Some(Got::Truth(!self.truth(value))),
            (_, Tag::Whole | Tag::Number) => {
                Some(Got::Number(single.of(self.machine.number(value)?)))
            }
            _ => None,
        }
    }

    /// What a rule gives at a step, before it is kept.
    pub(super) fn make(&self, make: Make, step: u32) -> Option<Got> {
        match make {
            Make::One(Source::Joined(which)) => self.joined(which, step).map(Got::Number),
            Make::One(source) => self.read(source, step).map(Got::Value),
            Make::Turned(single, source) => self.turned(single, self.read(source, step)?),
            Make::Two(a, operator, b) => {
                self.combine(self.read(a, step)?, operator, self.read(b, step)?, step)
            }
        }
    }

    /// Whether a rule gives what was stored behind a step.
    pub(super) fn gives(&self, rule: Rule, step: u32, goal: Value) -> bool {
        let Some(got) = self.make(rule.make, step) else {
            return false;
        };
        self.fits(got, goal).has(rule.keep) || self.has_moved(rule.make, step, got, goal)
    }

    /// Whether an object is the one that was stored, though it stands at the new place
    /// from then on.
    pub(super) fn has_moved(&self, make: Make, step: u32, got: Got, goal: Value) -> bool {
        match (make, got) {
            (Make::One(source), Got::Value(value)) => {
                goal.holds() && value.holds() && self.read(source, step + 1) == Some(goal)
            }
            _ => false,
        }
    }

    /// The items of a list that a step changed, but for the position.
    pub(super) fn changed(&self, list: u32, step: u32) -> impl Iterator<Item = u64> + '_ {
        let events = self.machine.events(step + 1);
        events.filter_map(move |event| match self.machine.event(event) {
            Event::One((place, Part::Item(at)), _)
                if place == list && (place, Part::Item(at)) != self.reading.position =>
            {
                Some(at)
            }
            Event::Many(bulk) if bulk.place == list => Some(bulk.from),
            _ => None,
        })
    }

    /// Where a step put its value.
    pub(super) fn target(&self, target: Target, step: u32) -> Option<Cell> {
        match target {
            Target::Register(which) => self.register(which, step),
            Target::Memory => {
                let memory = self.parts.memory?;
                let at = self.changed(memory, step).next()?;
                Some((memory, Part::Item(at)))
            }
            Target::Stack => self.cell(Source::Stack(1), step + 1),
            Target::Single(place) => Some(whole(place)),
        }
    }

    pub(super) fn length(&self, list: u32, step: u32) -> i64 {
        self.machine.length(list, step) as i64
    }

    /// How many more items the stack has after a step, when that can be told.
    pub(super) fn grown(&self, step: u32) -> Option<i64> {
        let stack = self.parts.stack?;
        match stack.top {
            None => Some(self.length(stack.list, step + 1) - self.length(stack.list, step)),
            Some(top) if top.way == 0 => None,
            Some(top) => {
                let at = |step| top.at(self.machine, step);
                Some((at(step + 1)? - at(step)?) * top.way)
            }
        }
    }

    /// Whether an item of the stack's list is behind its top at a step.
    pub(super) fn is_off(&self, at: u64, step: u32) -> bool {
        let Some(stack) = self.parts.stack else {
            return false;
        };
        match stack.top {
            None => at as i64 >= self.length(stack.list, step),
            Some(top) => top
                .at(self.machine, step)
                .is_some_and(|top_at| (at as i64 - top_at) * top.way > 0),
        }
    }

    /// Whether a step wrote to an item that is on the stack behind it.
    pub(super) fn put_on(&self, step: u32) -> bool {
        self.parts.stack.is_some_and(|stack| {
            let mut changed = self.changed(stack.list, step);
            changed.any(|at| !self.is_off(at, step + 1))
        })
    }
}
