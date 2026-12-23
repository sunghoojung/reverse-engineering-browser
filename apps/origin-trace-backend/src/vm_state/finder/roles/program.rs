//! The position and the program, what never changed, and what the instructions name.
use super::*;

pub(super) const NEVER: &str = "It never changed.";

impl Said<'_> {
    /// Says when a list changed in which nothing did at the steps that were looked at.
    /// `None` when nothing ever changed it.
    pub(super) fn still(&mut self, list: u32) -> Option<String> {
        let (from, to) = (self.steps.start, self.steps.end);
        if from == 0 && to == self.machine.steps() {
            return None;
        }
        let looked = format!(
            "It did not change at the steps that were looked at, {} to {}",
            grouped(from as usize),
            grouped(to as usize - 2)
        );
        match self.machine.around(list, from..to, &mut self.left) {
            None => Some(format!("{looked}.")),
            Some(Around {
                after: Some(step), ..
            }) => Some(format!(
                "{looked}, but it did at step {}.",
                grouped(step as usize - 1)
            )),
            Some(Around { before: 0, .. }) => None,
            Some(Around { before, .. }) => Some(format!(
                "Step {} was the last that changed it.",
                grouped(before as usize - 1)
            )),
        }
    }

    /// The next change of a list after the steps that were looked at.
    pub(super) fn after(&mut self, list: u32) -> Option<Option<u32>> {
        let around = self
            .machine
            .around(list, self.steps.clone(), &mut self.left);
        around.map(|around| around.after)
    }

    pub(super) fn program(&mut self, finder: &Finder, one: &Reading, sure: Sure) {
        let machine = self.machine;
        let (position, program) = (
            machine.path(one.position),
            machine.path(whole(one.code.place)),
        );
        let spot = match one.off {
            0 => position.clone(),
            off if off > 0 => format!("{position} + {off}"),
            off => format!("{position} - {}", -off),
        };
        let number = match (one.view.is_whole(), one.code.kind) {
            (false, _) => {
                let words = one.view.words();
                format!("B{} of the number", &words[1..])
            }
            (true, Kind::Lists) => "The first part".into(),
            (true, Kind::Text) => "The character".into(),
            (true, Kind::Numbers) => "The number".into(),
        };
        let (got, tells) = (one.got, if one.view.is_whole() { "tells" } else { "tell" });
        let why = if got.total >= 4 && got.weight > 0.0 {
            format!(
                "{number} at {program}[{spot}] {tells} what the step does. Checked between different places in the program, that is right at {}; guessing is right at {}.",
                of(got.hits, got.total),
                grouped(got.base)
            )
        } else {
            format!(
                "It walks through {program}, and the numbers beside it name the slots that change."
            )
        };
        self.say(one.position, What::Position, sure, why);
        let list = &finder.window.lists[one.list];
        for other in &finder.window.lists {
            if other.place != list.place && !finder.is_ended() && finder.is_twin(list, other) {
                let (one, two) = (self.after(list.place), self.after(other.place));
                if one.is_none() || one != two {
                    continue;
                }
                let why = format!("It holds the same as {program}.");
                if let Some(role) = self.say(whole(other.place), What::Alias, Sure::Strong, why) {
                    role.twin = Some(whole(list.place));
                }
            }
        }
        let mut changed = String::new();
        if !one.codes.is_one() {
            changed = format!(
                " {} programs stood there, one after the other, and another one was put there on {}.",
                grouped(one.codes.all.len()),
                some(one.codes.turns(), "step", "steps")
            );
        }
        if one.codes.opened > 0 {
            changed += &format!(
                " Its instructions are put there just before they run, on {}, so it is encrypted until then. Each is shown as it stood when it ran.",
                some(one.codes.opened, "step", "steps")
            );
        }
        if one.writes > 0 {
            changed += &format!(
                " Something in it changed on {}, but never where the program was read, so it is memory too.",
                some(one.writes, "step", "steps")
            );
        } else if one.codes.is_one() && one.codes.opened == 0 {
            let still = self.still(list.place);
            changed = format!(" {}", still.unwrap_or(NEVER.into()));
        }
        let why = format!(
            "{position} walks through it.{changed} {} different instructions ran.",
            got.kinds
        );
        if let Some(role) = self.say(whole(list.place), What::Program, sure, why) {
            role.also_memory = one.writes > 0;
        }
        for body in one.code.bodies().filter(|body| *body != list.place) {
            let why = format!("It is a program that {program} was at some steps.");
            if let Some(role) = self.say(whole(body), What::Alias, Sure::Strong, why) {
                role.twin = Some(whole(list.place));
            }
        }
        for piece in &one.pieces {
            self.say(
                whole(piece.place),
                What::Instruction,
                Sure::Strong,
                piece_words(piece, one.code.kind),
            );
        }
    }

    /// Variables that the instruction names by a number.
    pub(super) fn names(&mut self, names: &Names) {
        let mut places: Vec<(&i64, &u32)> = names.places.iter().collect();
        places.sort_unstable();
        let (link, all) = (&names.link, grouped(places.len()));
        for (number, place) in places {
            let why = format!(
                "The instruction names it by the number {number}. Of these {all} it names the one that changes in {} writes, from {} places in the program.",
                of(link.hits, link.total),
                grouped(link.places)
            );
            self.say(whole(*place), What::Register, Sure::Strong, why);
        }
    }
}

fn piece_words(piece: &Piece, kind: Kind) -> String {
    if piece.whole {
        return "It is the instruction being run.".into();
    }
    let what = match (piece.joined, piece.operand) {
        (Some(words), _) => words.to_owned(),
        (None, Some(which)) if !which.cut.is_whole() => {
            format!("{} of the instruction", which.cut.words())
        }
        (None, Some(_)) => "an operand of the instruction".into(),
        (None, None) => match kind {
            Kind::Lists => "the first part of the instruction".into(),
            Kind::Text => "the character of the instruction".into(),
            Kind::Numbers => "the number of the instruction".into(),
        },
    };
    let turn = if piece.key != 0 {
        format!(" after XOR with {}", piece.key)
    } else {
        String::new()
    };
    let late = if piece.late {
        ", left over from the step before"
    } else {
        ""
    };
    format!("It holds {what}{turn}{late}.")
}
