//! Which end of a list values are added at and taken off. Only a list where both happen
//! at its end is a stack whose top is its last item.
use super::{LEFT, List, Window, grouped, some, some_of};
use crate::vm_state::machine::Part;

/// Steps that have to tell the end.
const SEEN: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum End {
    Front,
    Back,
    Both,
    /// Too few of the steps tell.
    Unknown,
}

impl End {
    fn words(self) -> &'static str {
        match self {
            End::Front => "its front",
            End::Back => "its end",
            End::Both => "both of its ends",
            End::Unknown => "one of its ends",
        }
    }
}

/// What a list is that gets longer and shorter, when it is not a stack with its top at
/// the end.
pub(super) fn not_stack(window: &Window, list: &List) -> Option<String> {
    let (adds, takes) = (end(window, list, true), end(window, list, false));
    let (up, down) = (some(list.up, "step", "steps"), grouped(list.down));
    match (adds, takes) {
        (End::Back | End::Unknown, End::Back | End::Unknown) => None,
        (End::Front, End::Front) => Some(format!(
            "It is a stack with its top at the front: values are added there on {up} and taken off there on {down}, and all that is below moves along."
        )),
        (End::Front, End::Back) | (End::Back, End::Front) => Some(format!(
            "It is a queue: values are added at {}, on {up}, and taken off {}, on {down}.",
            adds.words(),
            takes.words()
        )),
        _ => Some(format!(
            "Values are added at {}, on {up}, and taken off {}, on {down}.",
            adds.words(),
            takes.words()
        )),
    }
}

/// Where a list gets longer, or shorter: what stays in it moves when that is at the
/// front. An instruction that takes two values off a stack and leaves one can look so
/// where the stack holds no more than them, so those with more below say it when there
/// are some.
fn end(window: &Window, list: &List, longer: bool) -> End {
    let moves = list.moves.iter();
    let moves = moves.filter(|(_, one)| if longer { one.grew > 0 } else { one.grew < 0 });
    let moves: Vec<(usize, u64)> = moves
        .map(|(t, one)| (*t, one.grew.unsigned_abs()))
        .collect();
    // At the front and in all, with one item that stays and with more.
    let mut seen = [[0, 0]; 2];
    for (t, by) in some_of(&moves, LEFT) {
        let (short, long) = if longer { (t, t + 1) } else { (t + 1, t) };
        let stay = window
            .machine
            .length(list.place, window.from + short as u32);
        let stay = stay.min(LEFT as u64);
        let at = |item: u64, t: usize| window.at((list.place, Part::Item(item)), t);
        let front = (0..stay).all(|item| at(item, short) == at(item + by, long));
        let back = (0..stay).all(|item| at(item, short) == at(item, long));
        if !(front && back) {
            let seen = &mut seen[usize::from(stay > 1)];
            seen[0] += usize::from(front);
            seen[1] += 1;
        }
    }
    let [few, more] = seen;
    let ([front, all], least) = if more[1] >= SEEN {
        (more, 2)
    } else {
        ([few[0] + more[0], few[1] + more[1]], 8)
    };
    if all < SEEN {
        End::Unknown
    } else if front * 10 >= all * 8 {
        End::Front
    } else if front * 10 >= all * least {
        End::Both
    } else {
        End::Back
    }
}
