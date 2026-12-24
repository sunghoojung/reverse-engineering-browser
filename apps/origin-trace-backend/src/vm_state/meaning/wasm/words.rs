//! What a rule in WebAssembly reads, in words and as places.
use super::*;

pub(super) fn operator_word(operator: Operator) -> &'static str {
    match operator {
        Operator::Equal => "==",
        Operator::Unequal => "!=",
        _ => operator.word(),
    }
}

impl Reader<'_> {
    pub(super) fn slot_words(&self, region: usize, at: i64, step: u32, after: u32) -> String {
        let one = self.region(region);
        if one.is_stack() {
            return match one.top(self.machine, after) {
                Some(top) if top == at => "top".into(),
                Some(top) if one.below(top) == Some(at) => "next".into(),
                _ => format!("stack[{}]", one.depth(at)),
            };
        }
        match one.number(self.machine, step, at) {
            Some(number) if one.what == What::Variables => format!("variables[{number}]"),
            Some(number) => format!("registers[{number}]"),
            None => format!("memory[{at}]"),
        }
    }

    pub(super) fn source_words(&self, source: Source, step: u32) -> String {
        match source {
            Source::Stack(_, 0) => "top".into(),
            Source::Stack(..) => "next".into(),
            Source::Slot(region, _) | Source::Own(region) => match self.place(source, step) {
                Some((at, _)) => self.slot_words(region, at, step, step),
                None => "?".into(),
            },
            Source::Table(_, _, field) => {
                let number = self.reading.field(self.machine, step, field).unwrap_or(0);
                format!("constants[{number}]")
            }
            Source::Fixed(pointer, size, add) => {
                let region = self.reading.regions.iter().position(|region| {
                    !region.is_stack()
                        && region.pointer == self.pointers[pointer]
                        && region.size == size
                });
                match (region, self.place(source, step)) {
                    (Some(region), Some((at, _))) => self.slot_words(region, at, step, step),
                    (None, Some((at, _))) => format!("memory[{at}]"),
                    _ => format!("memory[pointer + {add}]"),
                }
            }
            _ => self
                .read(source, step)
                .map_or_else(|| "?".into(), |raw| self.raw_words(raw)),
        }
    }

    pub(super) fn words(&self, rule: Rule, step: u32) -> String {
        match rule {
            Rule::One(source) => self.source_words(source, step),
            Rule::Turned(single, source) => {
                format!("{}{}", single.word(), self.source_words(source, step))
            }
            Rule::Two(a, operator, b) => format!(
                "{} {} {}",
                self.source_words(a, step),
                operator_word(operator),
                self.source_words(b, step)
            ),
        }
    }

    pub(super) fn reads(&self, rule: Rule, step: u32) -> Vec<Cell> {
        let sources = rule.sources().into_iter().flatten();
        let places = sources.filter_map(|source| self.place(source, step));
        places.filter_map(|(at, _)| self.cell(at)).collect()
    }
}
