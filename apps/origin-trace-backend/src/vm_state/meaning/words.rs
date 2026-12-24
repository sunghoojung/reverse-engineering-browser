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
                number.to_string()
            }
            Source::Number(_) | Source::Turned(_) => {
                let number = self.read(source, step).and_then(Value::as_whole);
                number.map_or_else(|| "?".into(), |number| number.to_string())
            }
            Source::Always(number) => number.to_string(),
            Source::Single(place) => self.name(place),
            _ => self
                .cell(source, step)
                .map_or_else(|| "?".into(), |cell| self.item(cell)),
        }
    }

    pub(super) fn words(&self, rule: Rule, step: u32) -> String {
        let made = match rule.make {
            Make::One(source) if source.is_number() && rule.keep == Keep::Signed => {
                let number = match source {
                    Source::Joined(which) => self.joined(which, step),
                    _ => self
                        .read(source, step)
                        .and_then(|value| self.as_number(value)),
                };
                return int(number.unwrap_or(f64::NAN)).to_string();
            }
            Make::One(source) => self.source_words(source, step),
            Make::Turned(single, source) => {
                format!("{}{}", single.word(), self.source_words(source, step))
            }
            Make::Two(a, operator, b) => {
                let (a, b) = (self.source_words(a, step), self.source_words(b, step));
                match operator {
                    Operator::Member => format!("{a}[{b}]"),
                    Operator::Multiply32 => format!("Math.imul({a}, {b})"),
                    _ => format!("{a} {} {b}", operator.word()),
                }
            }
        };
        let long = matches!(rule.make, Make::Two(_, operator, _) if !matches!(operator, Operator::Member | Operator::Multiply32));
        let inner = if long && rule.keep != Keep::Number {
            format!("({made})")
        } else {
            made.clone()
        };
        match rule.keep {
            Keep::Plain => made,
            Keep::Signed => format!("{inner} | 0"),
            Keep::Unsigned => format!("{inner} >>> 0"),
            Keep::Byte => format!("{inner} & 255"),
            Keep::Half => format!("{inner} & 65535"),
            Keep::Truth => format!("!!{inner}"),
            Keep::Number => format!("{made} ? 1 : 0"),
        }
    }

    pub(super) fn reads(&self, rule: Rule, step: u32) -> Vec<Cell> {
        let sources = match rule.make {
            Make::One(source) | Make::Turned(_, source) => [Some(source), None],
            Make::Two(a, _, b) => [Some(a), Some(b)],
        };
        let mut out = Vec::new();
        for source in sources.into_iter().flatten() {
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
