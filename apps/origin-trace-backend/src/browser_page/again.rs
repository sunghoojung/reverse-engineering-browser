//! Finding a control again after the page has made its elements anew, or saying
//! that nothing there now is certain to be the same.
//!
//! A click on the wrong control cannot be taken back, and a refused ref costs
//! one more snapshot, so every doubt is a refusal.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// How many nodes to each side of a control have to be as they were.
const AROUND: usize = 16;

/// Whether two nodes are the same to read. A place, a state and a field's value
/// change while a control stays what it is.
fn reads_alike(a: &PageNode, b: &PageNode) -> bool {
    a.kind == b.kind
        && a.name == b.name
        && a.text == b.text
        && a.url == b.url
        && a.whole == b.whole
        && a.hint == b.hint
}

/// The same of what stands around a control, where a value tells as much as a
/// text: the amount in the field beside an Approve button, for one.
fn same_beside(a: &PageNode, b: &PageNode) -> bool {
    reads_alike(a, b) && a.value == b.value && a.whole_value == b.whole_value
}

/// Whether a frame is where another one was, but for a rounded point.
fn same_place(a: &Rect, b: &Rect) -> bool {
    let apart = [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height];
    apart.iter().all(|apart| apart.abs() <= 1.0)
}

/// A control among the nodes of a snapshot, and what stands around it.
struct Place<'a> {
    nodes: &'a [PageNode],
    at: usize,
    /// The controls that read as it does, itself included.
    alike: Vec<usize>,
}

impl<'a> Place<'a> {
    fn new(nodes: &'a [PageNode], at: usize) -> Self {
        let alike = (0..nodes.len())
            .filter(|index| reads_alike(&nodes[*index], &nodes[at]))
            .collect();
        Self { nodes, at, alike }
    }

    /// The nodes after one of the controls that read alike, from the nearest
    /// on, up to the next of them.
    fn after(&self, at: usize) -> impl Iterator<Item = &'a PageNode> {
        let end = self.alike.iter().find(|next| **next > at);
        self.nodes[at + 1..end.copied().unwrap_or(self.nodes.len())].iter()
    }
    /// The same before it, back to the one in front of it.
    fn before(&self, at: usize) -> impl Iterator<Item = &'a PageNode> {
        let start = self.alike.iter().rev().find(|last| **last < at);
        self.nodes[start.map_or(0, |start| start + 1)..at]
            .iter()
            .rev()
    }

    /// Whether something of its own stands beside this control, unlike beside
    /// each of the others that read as it does. Where a row of a table begins
    /// is not known, only that a row is as long as the way from one of these
    /// controls to the next. So the rows of two of them can read the same when
    /// what is alike after both and before both is as long as that together.
    fn is_told_apart(&self) -> bool {
        let row = self
            .alike
            .windows(2)
            .map(|pair| pair[1] - pair[0] - 1)
            .min()
            .unwrap_or(0);
        let others = self.alike.iter().filter(|other| **other != self.at);
        let alike = |a: &(&PageNode, &PageNode)| same_beside(a.0, a.1);
        others.into_iter().all(|other| {
            let after = self.after(self.at).zip(self.after(*other));
            let before = self.before(self.at).zip(self.before(*other));
            after.take_while(alike).count() + before.take_while(alike).count() < row
        })
    }

    /// Whether the control stands among the same things as another one: all of
    /// them up to the next control that reads alike, or as many as a row has
    /// where there is none, and under the same heading.
    fn is_among_the_same(&self, other: &Self) -> bool {
        let (before, after) = (
            self.before(self.at).collect::<Vec<_>>(),
            self.after(self.at).collect::<Vec<_>>(),
        );
        let (first, last) = (self.alike.first(), self.alike.last());
        let near = |side: &[&PageNode], opposite: usize, ends: bool| {
            if ends {
                AROUND.max(opposite).min(side.len())
            } else {
                side.len()
            }
        };
        // A side without another such control goes on to the end of the page.
        let ends = (first == Some(&self.at), last == Some(&self.at));
        let opposite = |side: &[&PageNode], ends: bool| if ends { 0 } else { side.len() };
        let kept = (
            near(&before, opposite(&after, ends.1), ends.0),
            near(&after, opposite(&before, ends.0), ends.1),
        );
        let same = |mine: &[&PageNode], kept: usize, its: &mut dyn Iterator<Item = &PageNode>| {
            let whole = kept == mine.len();
            mine[..kept]
                .iter()
                .all(|mine| its.next().is_some_and(|its| same_beside(mine, its)))
                && !(whole && its.next().is_some())
        };
        let heading = |place: &Self| {
            place.nodes[..place.at]
                .iter()
                .rev()
                .find(|node| node.kind == Kind::Heading)
                .map(|node| node.text.clone())
        };
        same(&before, kept.0, &mut other.before(other.at))
            && same(&after, kept.1, &mut other.after(other.at))
            && heading(self) == heading(other)
    }
}

/// The nodes beside the node `at` that tell it from the others that read as it
/// does: in a list, where the next of them is near, all that differs from the
/// same place in another row, and otherwise the nearest that differs to either
/// side. What the page has more than once, as the buttons of every row, differs
/// only where a list begins or ends, and counts where nothing else differs. A
/// value counts only where nothing else differs, since an agent fills
/// the fields of a row before it presses the row's button, and the second part
/// of the answer says whether it is values that differ. Empty for a control that
/// nothing else reads like, or that nothing tells apart.
pub fn tells_apart(nodes: &[PageNode], at: usize) -> (Vec<usize>, bool) {
    let place = Place::new(nodes, at);
    let ways = place.alike.windows(2).filter(|pair| pair.contains(&at));
    let row = ways
        .map(|pair| pair[1] - pair[0] - 1)
        .filter(|way| (1..=AROUND).contains(way))
        .min();
    let (reach, most) = row.map_or((nodes.len(), 1), |row| (row, row));
    let mut found = BTreeSet::new();
    let mut by_value = false;
    for (alike, value) in [(reads_alike as fn(&_, &_) -> _, false), (same_beside, true)] {
        by_value = value;
        let mut known = BTreeMap::new();
        let mut is_single = |index: usize| {
            *known.entry(index).or_insert_with(|| {
                let mut same = nodes.iter().filter(|node| alike(node, &nodes[index]));
                same.nth(1).is_none()
            })
        };
        for other in place.alike.iter().filter(|other| **other != at) {
            let after = place.after(at).zip(place.after(*other)).enumerate();
            let before = place.before(at).zip(place.before(*other)).enumerate();
            let differs = |(away, (mine, its)): (usize, (&PageNode, &PageNode))| {
                (!alike(mine, its)).then_some(away)
            };
            let after = after.take(reach).filter_map(differs).take(most);
            let before = before.take(reach).filter_map(differs).take(most);
            let all = after
                .map(|away| at + 1 + away)
                .chain(before.map(|away| at - 1 - away))
                .collect::<Vec<_>>();
            let single = all.iter().copied().filter(|index| is_single(*index));
            let single = single.collect::<Vec<_>>();
            found.extend(if single.is_empty() { all } else { single });
        }
        if !found.is_empty() {
            break;
        }
    }
    (found.into_iter().collect(), by_value)
}

/// Which node of `new` stands for the node `at` of `old`, when the page has
/// made its elements anew. `place` is where it was last seen, and `named` says
/// whether another ref names a new node already.
///
/// There is one only when nothing speaks against it: it reads the same, stands
/// in the same place among the same things, and no other ref names it. Of
/// controls that read alike, as the buttons of a table's rows do, it must also
/// have had something of its own beside it, or a row that went away would leave
/// its place to the next one unseen.
pub fn again(
    old: &Snapshot,
    at: usize,
    place: &Rect,
    new: &Snapshot,
    named: impl Fn(usize) -> bool,
) -> Option<usize> {
    // What was left out could be what tells the two apart.
    if old.is_cut() || new.is_cut() || at >= old.nodes.len() {
        return None;
    }
    let wanted = Place::new(&old.nodes, at);
    if wanted.alike.len() > 1 && !wanted.is_told_apart() {
        return None;
    }
    let mut found = (0..new.nodes.len()).filter(|index| {
        let node = &new.nodes[*index];
        reads_alike(node, &old.nodes[at])
            && same_place(&node.frame, place)
            && !named(*index)
            && wanted.is_among_the_same(&Place::new(&new.nodes, *index))
    });
    found.next().filter(|_| found.next().is_none())
}
