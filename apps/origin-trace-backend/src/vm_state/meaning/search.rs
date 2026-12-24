//! Where an instruction puts its value, what it can have made it of, and what is often
//! met there.
use super::{
    chance::Pool,
    fits::settle,
    moves::{Holder, leaps, place_key},
    *,
};
use crate::vm_state::finder::code::Cut;
use std::hash::BuildHasher;

/// Steps whose values, and rules by which wrong values, say what is often met.
const POOL_STEPS: usize = 200;
const POOL_RULES: usize = 4000;

/// A value as one number, the same for the same.
pub(super) fn key(reader: &Reader, value: Value) -> u64 {
    match value.tag() {
        Tag::Whole | Tag::Number => reader.machine.number(value).unwrap_or(0.0).to_bits(),
        _ => value.raw() ^ (0xffff << 48),
    }
}

impl Reader<'_> {
    pub(super) fn pools(&self, from: u32, to: u32) -> Pools {
        let steps: Vec<u32> = spread((to - from) as usize, POOL_STEPS)
            .map(|nth| from + nth as u32)
            .collect();
        let sources = self.sources(None, 7);
        let table: Vec<Vec<Value>> = steps
            .iter()
            .map(|step| {
                sources
                    .iter()
                    .filter_map(|one| self.read(*one, *step))
                    .collect()
            })
            .collect();
        let mut one = Pool::default();
        for value in table.iter().flatten() {
            one.add(key(self, *value));
        }
        let two = self.mixed(&table, POOL_RULES);
        let place = |step| Some((self.reading.codes.at(step), self.position(step)?, step));
        let mut places: Vec<(u32, i64, u32)> = (from..to).filter_map(place).collect();
        places.sort_unstable();
        places.dedup_by_key(|place| (place.0, place.1));
        let mut numbers = Pool::default();
        for at in spread(places.len(), POOL_RULES) {
            for source in sources.iter().filter(|source| source.is_number()) {
                if let Some(value) = self.read(*source, places[at].2) {
                    numbers.add(key(self, value));
                }
            }
        }
        let places = places.into_iter().map(|place| (place.0, place.1)).collect();
        Pools {
            one,
            two,
            numbers,
            places,
        }
    }

    /// What operators give that work on any two values of a step.
    pub(super) fn mixed(&self, steps: &[Vec<Value>], rules: usize) -> Pool {
        let hash = foldhash::fast::FixedState::default();
        let mut out = Pool::default();
        for nth in 0..rules {
            let random = hash.hash_one(nth);
            let nth = |below: usize, bits: u32| (random >> bits) as usize % below.max(1);
            let Some(values) = steps.get(nth(steps.len(), 0)).filter(|one| !one.is_empty()) else {
                continue;
            };
            let (a, b) = (values[nth(values.len(), 16)], values[nth(values.len(), 32)]);
            if let (Some(a), Some(b)) = (self.as_number(a), self.as_number(b)) {
                let number = OPERATORS[nth(OPERATORS.len(), 48)].of(a, b);
                let cut = random >> 60 & 1 == 0;
                out.add(if cut { f64::from(int(number)) } else { number }.to_bits());
            }
        }
        out
    }

    /// Where an instruction stands, as one number.
    pub(super) fn place_key(&self, step: u32) -> u64 {
        place_key(
            self.reading.codes.at(step),
            self.position(step).unwrap_or(-1),
        )
    }

    pub(super) fn learn(&self, steps: &Steps) -> Meaning {
        let leaps = leaps(self, &steps.all);
        let target = self.find_target(steps.op, &some_of(&steps.all, RUNS), leaps);
        let moves = moves::learn(self, &steps.all, target.is_some());
        let claim = target.and_then(|target| {
            settle(
                &steps.all,
                |runs| self.find_rule(target, runs, moves.long),
                |rule, runs| self.check(rule, target, runs),
                |rule, runs| self.doubt(rule, target, runs, moves.long),
            )
        });
        Meaning {
            target,
            claim,
            moves,
        }
    }

    /// How often a rule is right, and the runs it is wrong on.
    fn check(&self, rule: Rule, target: Target, runs: &[u32]) -> (usize, Vec<u32>) {
        let (mut right, mut wrong) = (0, Vec::new());
        for step in runs {
            let goal = self
                .target(target, *step)
                .and_then(|cell| self.identity(cell, *step + 1));
            let Some(goal) = goal else { continue };
            if self.gives(rule, *step, goal) {
                right += 1;
            } else if !goal.holds() {
                wrong.push(*step);
            }
        }
        (right, wrong)
    }

    /// Says what the instruction of a step wrote, and what of.
    pub(super) fn tell_value(&self, meaning: &Meaning, step: u32, told: &mut Told) {
        let cell = meaning
            .target
            .and_then(|target| Some((target, self.target(target, step)?)));
        let Some((target, cell)) = cell else { return };
        let left = match target {
            Target::Stack => "top".into(),
            Target::Memory | Target::Register(_) => self.item(cell),
            Target::Single(place) => self.name(place),
        };
        let goal = self.identity(cell, step + 1);
        let claim = meaning
            .claim
            .filter(|claim| goal.is_some_and(|goal| self.gives(claim.rule, step, goal)));
        if let (Some(claim), Some(goal)) = (claim, goal) {
            let other = claim.other.filter(|other| self.gives(*other, step, goal));
            told.right = Some(self.words(claim.rule, step));
            told.other = other.map(|other| self.words(other, step));
            told.reads = self.reads(claim.rule, step);
            told.checks = claim.checks;
            (told.sure, told.doubted) = (claim.sure, claim.doubted);
        } else {
            told.blank = true;
            // Nothing says that it wrote there at all.
            if self.machine.at(cell, step) == self.machine.at(cell, step + 1) {
                return;
            }
        }
        told.left = Some(left);
        told.writes = Some(cell);
    }

    /// Where an instruction puts its value: a register it names, a place of the
    /// memory, the top of the stack, or a single variable.
    pub(super) fn find_target(&self, op: Value, runs: &[u32], leaps: bool) -> Option<Target> {
        if let Some(link) = &self.parts.link
            && let Some(nth) = link.by_op.get(&op)
        {
            let which = self.reading.operands[*nth];
            let writes = |step: &u32| match self.parts.registers {
                Some(registers) => {
                    self.changed(registers, *step).next().is_some()
                        || self.length(registers, *step + 1) > self.length(registers, *step)
                }
                None => self.register(which, *step).is_some_and(|cell| {
                    self.machine.at(cell, *step) != self.machine.at(cell, *step + 1)
                }),
            };
            if runs.iter().any(writes) {
                return Some(Target::Register(which));
            }
        }
        if let Some(memory) = self.parts.memory
            && runs
                .iter()
                .any(|step| self.changed(memory, *step).next().is_some())
        {
            return Some(Target::Memory);
        }
        if let Some(first) = runs.first().and_then(|step| self.grown(*step)) {
            let on = |step: u32| self.cell(Source::Stack(1), step + 1).is_some();
            let steady = first >= -1
                && runs
                    .iter()
                    .all(|step| on(*step) && self.grown(*step) == Some(first));
            // Taking something off and leaving the rest alone puts nothing there.
            if steady && (first > 0 || runs.iter().any(|step| self.put_on(*step))) {
                return Some(Target::Stack);
            }
        }
        let alone = !self.parts.has_registers() && self.parts.stack.is_none();
        let single = self.parts.singles.iter().find(|(place, loose)| {
            (!leaps || !loose || alone)
                && runs.iter().any(|step| {
                    self.machine.at(whole(*place), *step)
                        != self.machine.at(whole(*place), *step + 1)
                })
        });
        single.map(|(place, _)| Target::Single(*place))
    }

    /// Everything an instruction can have made its value of.
    pub(super) fn sources(&self, target: Option<Target>, long: i64) -> Vec<Source> {
        let mut out = Vec::new();
        if self.parts.stack.is_some() {
            out.push(Source::Stack(1));
            out.extend(
                self.parts
                    .tables
                    .iter()
                    .map(|list| Source::TableAtTop(*list)),
            );
            out.push(Source::Stack(2));
        }
        let own = if let Some(Target::Register(which)) = target {
            Some(which)
        } else {
            None
        };
        let used = self.reading.operands.iter().filter(|which| {
            (which.cut.is_whole() || which.ahead <= 1)
                && (which.part || i64::from(which.ahead) < long)
        });
        for which in used.copied().filter(|which| Some(*which) != own) {
            if self.parts.has_registers() {
                out.push(Source::Register(which));
            }
            out.push(Source::Number(which));
            if self.parts.turn() != Turn::Same {
                out.push(Source::Turned(which));
            }
            out.extend(
                self.parts
                    .tables
                    .iter()
                    .map(|list| Source::Table(*list, which)),
            );
            if self.parts.memory.is_some() && self.parts.has_registers() {
                out.push(Source::Memory(which));
            }
        }
        if self.reading.code.kind == Kind::Numbers && self.reading.code.max <= 0xff {
            for count in [2, 4, 8] {
                for ahead in (1..=6).filter(|ahead| i64::from(*ahead) < long) {
                    let both =
                        [false, true].map(|big| Source::Joined(Joined { ahead, count, big }));
                    out.extend(both);
                }
            }
        }
        out.extend(own.map(Source::Register));
        out.extend(
            self.parts
                .singles
                .iter()
                .map(|(place, _)| Source::Single(*place)),
        );
        out
    }
}
impl Look for Reader<'_> {
    type Source = Source;
    type Value = Value;
    const ANYWHERE: bool = false;

    fn position(&self, step: u32) -> Option<i64> {
        self.machine.at(self.reading.position, step).as_whole()
    }

    fn code(&self, step: u32) -> u32 {
        self.reading.codes.at(step)
    }

    fn room(&self, code: u32, at: i64) -> i64 {
        self.pools.room(code, at)
    }

    fn shown(&self, at: i64) -> i64 {
        at + self.reading.off
    }

    fn goals(&self, long: i64) -> Vec<(Source, Holder, Vec<u8>)> {
        let goal = |source: Source| match source {
            Source::Joined(which) if which.count < 8 => {
                (source, Holder::Number, vec![8 * which.count])
            }
            Source::Number(_) => {
                let signs = match self.reading.code.max {
                    ..=0xff => vec![8],
                    0x100..=0xffff => vec![16],
                    _ => Vec::new(),
                };
                (source, Holder::Number, signs)
            }
            Source::Joined(_) | Source::Turned(_) | Source::Table(..) => {
                (source, Holder::Program, Vec::new())
            }
            _ => (source, Holder::Machine, Vec::new()),
        };
        self.sources(None, long).into_iter().map(goal).collect()
    }

    fn units(&self) -> i64 {
        1
    }

    fn deciders(&self, long: i64) -> Vec<Source> {
        let mut out = self.sources(None, long);
        out.retain(|source| {
            !matches!(
                source,
                Source::Table(..) | Source::TableAtTop(_) | Source::Joined(_)
            )
        });
        out.push(Source::Always(0));
        out
    }

    fn loose(&self) -> &[Cell] {
        &self.parts.loose
    }

    fn number_in(&self, cell: Cell, step: u32) -> Option<f64> {
        self.as_number(self.machine.at(cell, step))
    }

    fn is_number(&self, source: Source) -> bool {
        source.is_number()
    }

    fn is_given(&self, source: Source) -> bool {
        source.is_number() || matches!(source, Source::Table(..))
    }

    fn names_more(&self, goal: Source, steps: &[u32]) -> bool {
        let apart = |a: Cut, b: Cut| a.shift + a.width <= b.shift || b.shift + b.width <= a.shift;
        let is_other = |which: &&Operand| match goal {
            Source::Number(own) | Source::Turned(own) | Source::Table(_, own) => {
                let same = which.ahead == own.ahead && !which.cut.is_whole();
                which.part == own.part
                    && (which.ahead < own.ahead
                        || own.part && which.ahead > own.ahead
                        || same && apart(which.cut, own.cut))
            }
            Source::Joined(own) => !which.part && which.ahead < own.ahead,
            _ => false,
        };
        let mut others = self.reading.operands.iter().filter(is_other);
        others.any(|which| {
            let number = |step: &u32| self.operand(*which, *step);
            steps
                .iter()
                .any(|step| number(step).is_some_and(|number| number != 0))
        })
    }

    fn is_near(&self, source: Source) -> bool {
        match source {
            Source::Stack(_) | Source::Always(_) => true,
            Source::Register(which) | Source::Number(which) => {
                which.cut.is_whole() && which.ahead <= 3
            }
            _ => false,
        }
    }

    fn is_taken(&self, source: Source, steps: &[u32]) -> bool {
        let less = |step: &u32| self.grown(*step).is_some_and(|grew| grew < 0);
        source == Source::Stack(1) && steps.iter().all(less)
    }

    fn value(&self, source: Source, step: u32) -> Option<Value> {
        self.read(source, step)
    }

    fn whole(&self, value: Value) -> Option<i64> {
        value.as_whole()
    }

    fn truth_of(&self, value: Value) -> Option<bool> {
        (!matches!(value.tag(), Tag::LeftOut | Tag::Other)).then(|| self.truth(value))
    }

    fn is(&self, a: Value, operator: Operator, b: Value) -> Option<bool> {
        self.compare(a, operator, b)
    }

    fn key_of(&self, value: Value) -> u64 {
        key(self, value)
    }

    fn rate(&self, holder: Holder, value: u64) -> f64 {
        match holder {
            Holder::Machine => self.pools.one.rate(value),
            _ => self.pools.numbers.rate(value),
        }
    }

    fn word(&self, source: Source, step: u32) -> String {
        self.source_words(source, step)
    }

    fn stands(&self, source: Source, step: u32) -> Option<Cell> {
        self.cell(source, step)
    }

    fn grew(&self, step: u32) -> Option<i64> {
        // Another one can stand there in a call.
        let list = self.parts.stack?.list;
        let stays = self.machine.depth(step) == self.machine.depth(step + 1)
            && !is_swap(self.machine, list, step + 1);
        self.grown(step).filter(|_| stays)
    }

    fn deep(&self, below: i64, step: u32) -> Option<Cell> {
        self.cell(Source::Stack(below as u64 + 1), step)
    }
}
