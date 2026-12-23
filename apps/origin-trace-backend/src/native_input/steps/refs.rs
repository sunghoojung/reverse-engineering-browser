//! The refs of the latest page snapshot, and what each of them stood for then.
use super::*;
use crate::browser_page::{PageNode, Snapshot, again, ref_name, tells_apart};

/// A snapshot with the element and the ref of each of its nodes.
pub(in crate::native_input) struct Refs<N> {
    /// The web area it read: a page that a tab shows since has no refs.
    pub page: N,
    pub snapshot: Snapshot,
    pub handles: Vec<N>,
    pub numbers: Vec<u64>,
}

/// What a ref names.
pub(in crate::native_input) struct Kept<N> {
    pub node: N,
    /// What it read in the snapshot, without the value of a field, which the
    /// agent changes itself.
    pub was: PageNode,
    /// What stood beside it then and told it from the controls that read alike,
    /// with a value where that is what did.
    pub beside: Vec<(PageNode, N)>,
}

impl<N: Live> Refs<N> {
    fn at(&self, number: u64) -> Result<usize> {
        self.numbers
            .iter()
            .position(|item| *item == number)
            .ok_or_else(|| stale(number))
    }

    /// What a ref names, copied out, so that the browser is asked about it
    /// without holding the refs.
    pub fn kept(&self, number: u64) -> Result<Kept<N>> {
        let at = self.at(number)?;
        let nodes = &self.snapshot.nodes;
        let read = |index: usize, value: bool| {
            let mut was = nodes[index].clone();
            if !value {
                (was.value, was.whole_value) = (None, None);
            }
            was
        };
        let (beside, by_value) = tells_apart(nodes, at);
        Ok(Kept {
            node: self.handles[at].clone_handle(),
            was: read(at, false),
            beside: beside
                .into_iter()
                .map(|index| (read(index, by_value), self.handles[index].clone_handle()))
                .collect(),
        })
    }

    /// The ref of an element, or of the one around it that has one.
    pub fn number_of(&self, node: &N) -> Option<u64> {
        let mut node = node.clone_handle();
        for _ in 0..8 {
            if let Some(index) = self.handles.iter().position(|handle| handle.same(&node)) {
                return Some(self.numbers[index]);
            }
            node = node.parent()?;
        }
        None
    }

    /// Gives a ref to the element that took the place of the one it named,
    /// which the page has made anew since, or only what told it from others that
    /// read alike. `now` is the page as it is, with the element of each node,
    /// and `place` where the old one was last seen, if it was since the snapshot.
    pub fn renew(
        &mut self,
        number: u64,
        place: Option<Rect>,
        now: &Snapshot,
        handles: &[N],
    ) -> Result<()> {
        let at = self.at(number)?;
        let place = place.unwrap_or(self.snapshot.nodes[at].frame);
        let taken = |of: usize, index: usize| {
            let mut others = self.handles.iter().enumerate();
            others.any(|(other, handle)| other != of && handle.same(&handles[index]))
        };
        let gone = || {
            Error::conflict(format!(
                "The page has removed {} or made it anew since the snapshot, and nothing there now is certain to be the same control. Call get_browser_snapshot and use a ref from it. If the page keeps drawing itself anew, click by role and name (with nth), or by x and y.",
                ref_name(number)
            ))
            .with_code(Code::StateConflict)
        };
        let found_now = |index: usize| {
            let old = &self.handles[index];
            handles.iter().position(|new| new.same(old))
        };
        // One that lives on can have moved with its row, whose words are new.
        let found = found_now(at)
            .or_else(|| again(&self.snapshot, at, &place, now, |index| taken(at, index)))
            .ok_or_else(gone)?;
        // What told it apart and was made anew is as far away from it as it was,
        // and is compared with what stood there before the ref is used.
        let beside = tells_apart(&self.snapshot.nodes, at)
            .0
            .into_iter()
            .filter(|index| found_now(*index).is_none())
            .map(|index| {
                (found + index)
                    .checked_sub(at)
                    .filter(|new| *new < handles.len() && !taken(index, *new))
                    .map(|new| (index, new))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(gone)?;
        for (index, new) in beside {
            self.handles[index] = handles[new].clone_handle();
        }
        self.handles[at] = handles[found].clone_handle();
        self.snapshot.nodes[at].frame = now.nodes[found].frame;
        Ok(())
    }
}
