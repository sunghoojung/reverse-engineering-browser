//! The structural pass: open functions of one signature scored against
//! their nearest-size candidates, where only a mutual best by the tie margin
//! is a match and ties become ambiguous groups.
use super::{
    BY_STRUCTURE, MAX_CANDIDATES, MIN_CANDIDATES, Matcher, SIMILARITY_THRESHOLD, STRUCTURAL,
    TIE_MARGIN,
};
use std::collections::{BTreeMap, HashMap};

/// The best score among `scored` and the candidates within the tie margin
/// of it, sorted, for function `x`.
fn tied_best(x: u32, scored: &[(u32, f64)]) -> Option<(u32, f64, Vec<u32>)> {
    let top = scored.iter().map(|s| s.1).reduce(f64::max)?;
    let mut tied = scored
        .iter()
        .filter(|s| top - s.1 < TIE_MARGIN)
        .map(|s| s.0)
        .collect::<Vec<_>>();
    tied.sort_unstable();
    Some((x, top, tied))
}

/// Union-find over A functions (0..na) then B functions (na..na+nb), with
/// each set's size, so whether a function joined anything is explicit rather
/// than read from which member became the root.
pub(super) struct Sets {
    parent: Vec<u32>,
    pub(super) size: Vec<u32>,
}
impl Sets {
    pub(super) fn new(n: usize) -> Self {
        Self {
            parent: (0..n as u32).collect(),
            size: vec![1; n],
        }
    }
    pub(super) fn find(&mut self, mut x: u32) -> u32 {
        while self.parent[x as usize] != x {
            let parent = self.parent[x as usize];
            self.parent[x as usize] = self.parent[parent as usize];
            x = parent;
        }
        x
    }
    pub(super) fn union(&mut self, x: u32, y: u32) {
        let (x, y) = (self.find(x), self.find(y));
        if x != y {
            let (root, child) = (x.min(y), x.max(y));
            self.parent[child as usize] = root;
            self.size[root as usize] += self.size[child as usize];
        }
    }
    /// Whether `x` was joined with anything.
    pub(super) fn joined(&mut self, x: u32) -> bool {
        let root = self.find(x);
        self.size[root as usize] > 1
    }
}

impl<'m> Matcher<'m> {
    /// Scores open functions of the same signature against the nearest-size
    /// candidates on the other side. Only a mutual best with a margin over
    /// every runner-up becomes a match, and ties become ambiguous groups.
    ///
    /// The decision needs every candidate's score, so a pass the budget stops
    /// accepts nothing: its functions stay open and end up unclassified.
    pub(super) fn structural(&mut self) -> Vec<u32> {
        let (module_a, module_b) = (self.a, self.b);
        let ties = self.exact_ties();
        let mut excluded_a = vec![false; module_a.funcs.len()];
        let mut excluded_b = vec![false; module_b.funcs.len()];
        for (_, a, b) in &ties {
            for index in a {
                excluded_a[*index as usize] = true;
            }
            for index in b {
                excluded_b[*index as usize] = true;
            }
        }
        // Ordered maps throughout: what this pass returns seeds propagation,
        // so its order must not depend on a hasher.
        let mut buckets = BTreeMap::<u64, Vec<u32>>::new();
        for func in &module_b.funcs {
            if func.import.is_none() && self.open_b(func.index) && !excluded_b[func.index as usize]
            {
                buckets.entry(func.signature).or_default().push(func.index);
            }
        }
        for list in buckets.values_mut() {
            list.sort_by_key(|index| (module_b.funcs[*index as usize].shape.instructions, *index));
        }
        let mut buckets_a = BTreeMap::<u64, Vec<u32>>::new();
        for func in &module_a.funcs {
            if func.import.is_none() && self.open_a(func.index) && !excluded_a[func.index as usize]
            {
                buckets_a
                    .entry(func.signature)
                    .or_default()
                    .push(func.index);
            }
        }
        for list in buckets_a.values_mut() {
            list.sort_by_key(|index| (module_a.funcs[*index as usize].shape.instructions, *index));
        }
        // Functions with someone of their signature on the other side. Both
        // directions may be scored, so the comparisons left are shared by all.
        let paired = |buckets: &BTreeMap<u64, Vec<u32>>, other: &BTreeMap<u64, Vec<u32>>| {
            buckets
                .iter()
                .filter(|(signature, _)| other.contains_key(*signature))
                .map(|(_, list)| list.len())
                .sum::<usize>()
        };
        let open = (paired(&buckets_a, &buckets) + paired(&buckets, &buckets_a)).max(1);
        let left = self
            .budget
            .limits
            .max_comparisons
            .saturating_sub(self.budget.comparisons);
        let per = usize::try_from(left / open as u64)
            .unwrap_or(usize::MAX)
            .min(MAX_CANDIDATES);
        if per < MIN_CANDIDATES {
            self.structural_incomplete = true;
            self.budget
                .stopped
                .get_or_insert((STRUCTURAL, "comparison limit"));
            return Vec::new();
        }
        // Each open A function's best score and the B candidates within the
        // tie margin of it.
        let mut best = Vec::<(u32, f64, Vec<u32>)>::new();
        for list in buckets_a.values() {
            for a in list {
                let func = &module_a.funcs[*a as usize];
                let Some(candidates) = buckets.get(&func.signature) else {
                    continue;
                };
                let Some(scored) = self.window(*a, true, candidates, per) else {
                    return Vec::new();
                };
                if let Some(entry) = tied_best(*a, &scored) {
                    best.push(entry);
                }
            }
        }
        // Every open B function also scores its own nearest A candidates. A
        // function outside an A function's window, even one an unrelated A
        // function happened to score, would otherwise look added. A B function
        // that ties an A function's own best, without already being among
        // that function's best candidates, contests it.
        let best_of = best
            .iter()
            .map(|(a, score, tied)| (*a, (*score, tied.as_slice())))
            .collect::<HashMap<_, _>>();
        let mut contests = Vec::new();
        for list in buckets.values() {
            for b in list {
                let func = &module_b.funcs[*b as usize];
                let Some(candidates) = buckets_a.get(&func.signature) else {
                    continue;
                };
                let Some(scored) = self.window(*b, false, candidates, per) else {
                    return Vec::new();
                };
                let Some((_, top, tied)) = tied_best(*b, &scored) else {
                    continue;
                };
                if top < SIMILARITY_THRESHOLD {
                    continue;
                }
                for a in tied {
                    let contested = best_of.get(&a).is_none_or(|(own, own_tied)| {
                        own - top < TIE_MARGIN && !own_tied.contains(b)
                    });
                    if contested {
                        contests.push((a, *b));
                    }
                }
            }
        }
        // Claims on each B function from the A functions that rank it best.
        let mut claims = BTreeMap::<u32, Vec<(u32, f64)>>::new();
        for (a, score, tied) in &best {
            if *score >= SIMILARITY_THRESHOLD {
                for b in tied {
                    claims.entry(*b).or_default().push((*a, *score));
                }
            }
        }
        let na = module_a.funcs.len() as u32;
        let mut sets = Sets::new(na as usize + module_b.funcs.len());
        // Every tie is joined before any pair is accepted, so whether a pair
        // stands does not depend on the order functions were scored in.
        for (a, score, tied) in &best {
            if *score >= SIMILARITY_THRESHOLD && tied.len() > 1 {
                for b in tied {
                    sets.union(*a, na + b);
                }
            }
        }
        // A contested function's best is no longer unique, so its own best
        // candidates join the tie with the contesting one.
        let tied_of = best
            .iter()
            .map(|(a, _, tied)| (*a, tied.as_slice()))
            .collect::<HashMap<_, _>>();
        for (a, b) in &contests {
            sets.union(*a, na + b);
            for own in tied_of.get(a).copied().unwrap_or_default() {
                sets.union(*a, na + own);
            }
        }
        for (b, list) in &claims {
            let top = list.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
            let rivals = list
                .iter()
                .filter(|c| top - c.1 < TIE_MARGIN)
                .collect::<Vec<_>>();
            if rivals.len() > 1 {
                for (a, _) in rivals {
                    sets.union(*a, na + b);
                }
            }
        }
        let mut made = Vec::new();
        let mut members = BTreeMap::<u32, (Vec<u32>, Vec<u32>, f64)>::new();
        for (a, score, tied) in &best {
            if *score < SIMILARITY_THRESHOLD {
                continue;
            }
            let b = tied[0];
            // A function another claimant beats by the margin simply loses
            // this candidate; one that ties was joined into a group above.
            let alone = tied.len() == 1
                && !sets.joined(*a)
                && !sets.joined(na + b)
                && claims[&b]
                    .iter()
                    .all(|(claimant, value)| *claimant == *a || *score - *value >= TIE_MARGIN);
            if alone {
                self.pair(*a, b, BY_STRUCTURE, *score);
                made.push(*a);
            }
        }
        for (a, score, _) in &best {
            if *score < SIMILARITY_THRESHOLD || !self.open_a(*a) {
                continue;
            }
            // A function that lost its candidate outright is alone in its set
            // and, with no B member, forms no group: it stays open.
            let root = sets.find(*a);
            let entry = members.entry(root).or_default();
            entry.0.push(*a);
            entry.2 = entry.2.max(*score);
        }
        let mut listed = vec![false; module_b.funcs.len()];
        for b in claims.keys().chain(contests.iter().map(|(_, b)| b)) {
            if !self.open_b(*b) || std::mem::replace(&mut listed[*b as usize], true) {
                continue;
            }
            let root = sets.find(na + b);
            if let Some(entry) = members.get_mut(&root) {
                entry.1.push(*b);
            }
        }
        for (_, (a, b, score)) in members {
            if !a.is_empty() && !b.is_empty() {
                self.group(BY_STRUCTURE, score, a, b);
            }
        }
        made.sort_unstable();
        made
    }
    /// Scores `x` against up to `per` members of `candidates` (one signature,
    /// sorted by size) nearest to it in instruction count. `None` when the
    /// budget stopped, which leaves the whole pass incomplete.
    fn window(
        &mut self,
        x: u32,
        x_on_a: bool,
        candidates: &[u32],
        per: usize,
    ) -> Option<Vec<(u32, f64)>> {
        if self.budget.late(STRUCTURAL) {
            self.structural_incomplete = true;
            return None;
        }
        let (own, other) = if x_on_a {
            (self.a, self.b)
        } else {
            (self.b, self.a)
        };
        let size_of = |index: u32| other.funcs[index as usize].shape.instructions;
        let size = own.funcs[x as usize].shape.instructions;
        let mid = candidates.partition_point(|index| size_of(*index) < size);
        let (mut low, mut high) = (mid, mid);
        let mut scored = Vec::with_capacity(per);
        while scored.len() < per && (low > 0 || high < candidates.len()) {
            let below = (low > 0).then(|| size - size_of(candidates[low - 1]).min(size));
            let above =
                (high < candidates.len()).then(|| size_of(candidates[high]).saturating_sub(size));
            let candidate = match (below, above) {
                (Some(d), Some(u)) if d <= u => {
                    low -= 1;
                    candidates[low]
                }
                (Some(_), None) => {
                    low -= 1;
                    candidates[low]
                }
                (_, Some(_)) => {
                    high += 1;
                    candidates[high - 1]
                }
                (None, None) => break,
            };
            let (a, b) = if x_on_a {
                (x, candidate)
            } else {
                (candidate, x)
            };
            let Some(score) = self.score(STRUCTURAL, a, b) else {
                self.structural_incomplete = true;
                return None;
            };
            scored.push((candidate, score));
        }
        Some(scored)
    }
}
