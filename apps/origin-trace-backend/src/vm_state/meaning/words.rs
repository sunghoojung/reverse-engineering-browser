//! What a rule reads, in words and as places.
use super::*;

impl Reader<'_> {
    pub(super) fn name(&self, place: u32) -> String {
        self.machine.short(place)
    }

    pub(super) fn item(&self, cell: Cell) -> String {
        match cell.1 {
            Part::Item(at) => format!("{}[{at}]", self.name(cell.0)),
            _ => self.name(cell.0),
        }
    }

    pub(super) fn source_words(&self, source: Source, step: u32) -> String {
        match source {
            Source::Stack(1) => "top".into(),
            Source::Stack(_) => "next".into(),
            Source::TableAtTop(list) => format!("{}[top]", self.name(list)),
            Source::Joined(which) => {
                let number = self.joined(which, step).unwrap_or(f64::NAN);
                // As a page has it that joins four bytes with its operators on bits.
                if which.count == 4 {
                    int(number).to_string()
                } else {
                    number.to_string()
                }
            }
            Source::Number(_) | Source::Turned(_) => {
                let number = self.read(source, step).and_then(Value::as_whole);
                number.map_or_else(|| "?".into(), |number| number.to_string())
            }
            Source::Single(place) => self.name(place),
            _ => self
                .cell(source, step)
                .map_or_else(|| "?".into(), |cell| self.item(cell)),
        }
    }

    pub(super) fn words(&self, rule: Rule, step: u32) -> String {
        match rule {
            Rule::One(source) => self.source_words(source, step),
            Rule::Turned(single, source) => {
                format!("{}{}", single.word(), self.source_words(source, step))
            }
            Rule::Two(a, Operator::Member, b) => {
                format!(
                    "{}[{}]",
                    self.source_words(a, step),
                    self.source_words(b, step)
                )
            }
            Rule::Two(a, operator, b) => format!(
                "{} {} {}",
                self.source_words(a, step),
                operator.word(),
                self.source_words(b, step)
            ),
        }
    }

    pub(super) fn reads(&self, rule: Rule, step: u32) -> Vec<Cell> {
        let sources = match rule {
            Rule::One(source) | Rule::Turned(_, source) => vec![source],
            Rule::Two(a, _, b) => vec![a, b],
        };
        let mut out = Vec::new();
        for source in sources {
            out.extend(self.cell(source, step));
            // What said which place of the memory it is.
            if let Source::Memory(which) = source {
                out.extend(self.register(which, step));
            }
        }
        out.dedup();
        out
    }
}
