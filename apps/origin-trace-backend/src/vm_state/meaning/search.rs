//! Which rule gives what an operation wrote, tried from the simple to the long.
use super::*;

impl Reader<'_> {
    /// Where an instruction puts its value: a register it names, a place of the
    /// memory, the top of the stack, or a single variable.
    pub(super) fn find_target(&self, op: Value, runs: &[u32], leaps: bool) -> Option<Target> {
        if let (Some(registers), Some(link)) = (self.parts.registers, &self.parts.link)
            && let Some(nth) = link.by_op.get(&op)
            && runs.iter().any(|step| {
                self.changed(registers, *step).next().is_some()
                    || self.length(registers, *step + 1) > self.length(registers, *step)
            })
        {
            return Some(Target::Register(self.reading.operands[*nth]));
        }
        if let Some(memory) = self.parts.memory
            && runs
                .iter()
                .any(|step| self.changed(memory, *step).next().is_some())
        {
            return Some(Target::Memory);
        }
        if let Some(stack) = self.parts.stack {
            let grew = |step: &u32| self.length(stack, *step + 1) - self.length(stack, *step);
            let first = runs.first().map_or(-2, grew);
            let steady = first >= -1
                && runs
                    .iter()
                    .all(|step| self.length(stack, *step + 1) > 0 && grew(step) == first);
            // Taking something off and leaving the rest alone puts nothing there.
            let only_off = first < 0
                && runs.iter().all(|step| {
                    self.changed(stack, *step)
                        .all(|at| at as i64 >= self.length(stack, *step + 1))
                });
            let idle = first == 0
                && runs
                    .iter()
                    .all(|step| self.changed(stack, *step).next().is_none());
            if steady && !only_off && !idle {
                return Some(Target::Stack);
            }
        }
        let alone = self.parts.registers.is_none() && self.parts.stack.is_none();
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
    pub(super) fn sources(&self, target: Target, long: i64) -> Vec<Source> {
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
        let own = if let Target::Register(which) = target {
            Some(which)
        } else {
            None
        };
        let used = self.reading.operands.iter().filter(|which| {
            (which.cut.is_whole() || which.ahead <= 1)
                && (which.part || i64::from(which.ahead) < long)
        });
        for which in used.copied().filter(|which| Some(*which) != own) {
            if self.parts.registers.is_some() {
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
            if self.parts.memory.is_some() && self.parts.registers.is_some() {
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

    /// Whether a list only ever held bytes.
    pub(super) fn is_small(&self, target: Target) -> bool {
        let list = match target {
            Target::Register(_) if self.parts.turn() == Turn::Same => self.parts.registers,
            Target::Memory => self.parts.memory,
            _ => None,
        };
        let Some(list) = list else { return false };
        let steps = self.machine.steps();
        spread(steps as usize, 64).all(|step| {
            let step = step as u32;
            (0..self.machine.length(list, step).min(4096)).all(|at| {
                let value = self.machine.at((list, Part::Item(at)), step);
                value.as_whole().is_none_or(|value| value <= 0xff)
            })
        })
    }

    pub(super) fn find_rule(
        &self,
        target: Target,
        runs: &[u32],
        byte: bool,
        long: i64,
    ) -> Option<(Rule, usize)> {
        let goals: Vec<(u32, Value)> = runs
            .iter()
            .filter_map(|step| {
                Some((
                    *step,
                    self.identity(self.target(target, *step)?, *step + 1)?,
                ))
            })
            .collect();
        if goals.is_empty() {
            return None;
        }
        let distinct = goals
            .iter()
            .map(|goal| goal.1)
            .collect::<HashSet<_>>()
            .len();
        let table: Vec<(Source, Vec<Option<Value>>)> = self
            .sources(target, long)
            .into_iter()
            .map(|source| {
                (
                    source,
                    goals
                        .iter()
                        .map(|(step, _)| self.read(source, *step))
                        .collect(),
                )
            })
            .collect();
        let mut ones: Vec<_> = table
            .iter()
            .filter(|(source, _)| {
                goals
                    .iter()
                    .all(|(step, goal)| self.gives(Rule::One(*source), *step, *goal, byte))
            })
            .collect();
        ones.sort_by_key(|(source, _)| source.order());
        let varied = |values: &Vec<Option<Value>>| values.iter().collect::<HashSet<_>>().len() >= 2;
        let telling = ones
            .iter()
            .find(|(source, values)| source.is_number() || varied(values));
        // One value stored each time fits too much, unless the program has it.
        if let Some((source, _)) = telling.or(ones.first())
            && (distinct >= 2 || goals.len() < 3 || source.is_number())
        {
            return Some((Rule::One(*source), goals.len()));
        }
        for single in SINGLES.into_iter().filter(|_| distinct >= 2) {
            let gives = |source: Source| {
                goals.iter().all(|(step, goal)| {
                    self.gives(Rule::Turned(single, source), *step, *goal, byte)
                })
            };
            let read = table.iter().filter(|(source, _)| !source.is_number());
            if let Some((source, _)) = read.into_iter().find(|(source, _)| gives(*source)) {
                return Some((Rule::Turned(single, *source), goals.len()));
            }
        }
        // Which sources can stand on which side of an operator.
        let all = |values: &[Option<Value>], tags: &[Tag]| {
            values
                .iter()
                .all(|value| value.is_some_and(|value| tags.contains(&value.tag())))
        };
        let numbers = |values: &[Option<Value>]| all(values, &[Tag::Whole, Tag::Number]);
        let texts = |values: &[Option<Value>]| all(values, &[Tag::Text]);
        let holders = [
            Tag::Text,
            Tag::Same,
            Tag::Function,
            Tag::Outside,
            Tag::Other,
        ];
        for operator in OPERATORS {
            // One value stored each time says too little, but a member has the name it
            // was asked for by.
            if distinct < 2 && operator != Operator::Member {
                break;
            }
            for (nth, (a, left)) in table.iter().enumerate() {
                let (count, text) = (numbers(left), texts(left));
                let ready = match operator {
                    Operator::Member => all(left, &holders),
                    Operator::Add => count || text,
                    _ => count,
                };
                if !ready {
                    continue;
                }
                for (other, (b, right)) in table.iter().enumerate() {
                    let fits = match operator {
                        Operator::Member => numbers(right) || texts(right),
                        Operator::Add if text => texts(right),
                        _ => numbers(right) && !(operator.swaps() && other < nth),
                    };
                    if a == b || a.is_number() && b.is_number() || !fits {
                        continue;
                    }
                    let gives = left
                        .iter()
                        .zip(right)
                        .zip(&goals)
                        .all(|((a, b), (step, goal))| {
                            a.zip(*b)
                                .and_then(|(a, b)| self.combine(a, operator, b, *step))
                                .is_some_and(|got| self.same(*goal, got, byte))
                        });
                    if gives {
                        let turned = count && operator.swaps() && *a == Source::Stack(1);
                        let (a, b) = if turned { (*b, *a) } else { (*a, *b) };
                        return Some((Rule::Two(a, operator, b), goals.len()));
                    }
                }
            }
        }
        None
    }

    /// Whether an operation went on and jumped from one place. Of one that is only
    /// longer at some places nothing is said to decide it.
    pub(super) fn goes_both_ways(&self, runs: &[u32], usual: i64) -> bool {
        let at = |step| self.machine.at(self.reading.position, step).as_whole();
        let mut ways: Map<i64, [bool; 2]> = Map::default();
        runs.iter().any(|step| {
            let (Some(from), Some(to)) = (at(*step), at(step + 1)) else {
                return false;
            };
            let ways = ways.entry(from).or_default();
            ways[usize::from(to - from != usual)] = true;
            ways[0] && ways[1]
        })
    }

    /// What says whether an instruction jumps.
    pub(super) fn find_condition(&self, runs: &[u32], long: i64) -> Option<(Source, bool)> {
        let at = |step| self.machine.at(self.reading.position, step).as_whole();
        let went: Vec<(u32, i64)> = runs
            .iter()
            .filter_map(|step| Some((*step, at(step + 1)? - at(*step)?)))
            .collect();
        let next = went
            .iter()
            .map(|one| one.1)
            .filter(|went| (1..=12).contains(went))
            .min()?;
        let jumps = went.iter().filter(|one| one.1 != next).count();
        if jumps == 0 || went.len() < 4 {
            return None;
        }
        let sources = self
            .sources(Target::Stack, long)
            .into_iter()
            .filter(|source| !source.is_number());
        sources
            .map(|source| {
                let truth = |(step, went): &(u32, i64)| {
                    Some((self.truth(self.read(source, *step)?), *went != next))
                };
                let all: Option<Vec<(bool, bool)>> = went.iter().map(truth).collect();
                all.and_then(|all| {
                    let when = all.iter().all(|(yes, jumped)| yes == jumped);
                    let not = all.iter().all(|(yes, jumped)| yes != jumped);
                    (when || not).then_some((source, when))
                })
            })
            .find_map(|found| found)
    }

    /// Whether a page takes a value as true.
    pub(super) fn truth(&self, value: Value) -> bool {
        match value.tag() {
            Tag::Absent | Tag::Undefined | Tag::Null | Tag::False | Tag::NotSet => false,
            Tag::Whole => value.as_whole() != Some(0),
            Tag::Number => self
                .machine
                .number(value)
                .is_some_and(|number| number != 0.0 && !number.is_nan()),
            Tag::Text => self.machine.texts.len(value.bits()) > 0,
            _ => true,
        }
    }
}
