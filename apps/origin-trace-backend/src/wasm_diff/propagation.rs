//! Call-graph propagation: each matched pair proposes its open callees and
//! callers, and a round accepts only the proposals no other proposer
//! contests.
use super::{
    BY_CALL_GRAPH, MAX_NEIGHBOURHOOD, Matcher, NONE, PROPAGATION, PROPAGATION_FLOOR, TIE_MARGIN,
};
use std::collections::BTreeMap;

impl<'m> Matcher<'m> {
    fn open_neighbours(&self, list: &[u32], side_a: bool) -> Vec<u32> {
        list.iter()
            .copied()
            .filter(|index| {
                if side_a {
                    self.open_a(*index)
                } else {
                    self.open_b(*index)
                }
            })
            .collect()
    }
    /// A similarity score, computed once per pair and then reused, so a
    /// pair seen from many parents or call sites spends the cap once.
    fn cached_score(&mut self, a: u32, b: u32) -> Option<f64> {
        if let Some(score) = self.scores.get(&(a, b)) {
            return Some(*score);
        }
        let score = self.score(PROPAGATION, a, b)?;
        self.scores.insert((a, b), score);
        Some(score)
    }
    /// Scores of every same-signature pair between `xs` and `ys`, row by row;
    /// other pairs are negative infinity. `None` when the budget ran out.
    fn matrix(&mut self, xs: &[u32], ys: &[u32]) -> Option<Vec<f64>> {
        let mut scores = vec![f64::NEG_INFINITY; xs.len() * ys.len()];
        for (i, x) in xs.iter().enumerate() {
            for (j, y) in ys.iter().enumerate() {
                if self.same_signature(*x, *y) {
                    scores[i * ys.len() + j] = self.cached_score(*x, *y)?;
                }
            }
        }
        Some(scores)
    }
    /// What one matched pair proposes. `None` when the budget ran out.
    ///
    /// A pair whose bodies normalize equally proposes its k-th callees, which
    /// sit at corresponding places in both bodies, but only when no other open
    /// callee looks more like either one. Any matched pair proposes the open
    /// callees, and separately the open callers, that are each other's best
    /// candidate by at least the tie margin. A proposal never overrides a
    /// better-shaped candidate, so a reordered call sequence cannot carry a
    /// wrong pair.
    fn proposals(&mut self, a: u32, b: u32) -> Option<Vec<(u32, u32, f64)>> {
        let (module_a, module_b) = (self.a, self.b);
        let (fa, fb) = (&module_a.funcs[a as usize], &module_b.funcs[b as usize]);
        let mut proposed = Vec::new();
        let sets = [
            (
                self.open_neighbours(&fa.callees, true),
                self.open_neighbours(&fb.callees, false),
            ),
            (
                self.open_neighbours(&module_a.callers[a as usize], true),
                self.open_neighbours(&module_b.callers[b as usize], false),
            ),
        ];
        for (kind, (xs, ys)) in sets.iter().enumerate() {
            if xs.is_empty()
                || ys.is_empty()
                || xs.len() > MAX_NEIGHBOURHOOD
                || ys.len() > MAX_NEIGHBOURHOOD
            {
                continue;
            }
            let scores = self.matrix(xs, ys)?;
            let at = |i: usize, j: usize| scores[i * ys.len() + j];
            let row_max = |i: usize| {
                (0..ys.len())
                    .map(|j| at(i, j))
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            let column_max = |j: usize| {
                (0..xs.len())
                    .map(|i| at(i, j))
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            if kind == 0
                && !self.positional_done[a as usize]
                && fa.import.is_none()
                && fa.normalized == fb.normalized
                && fa.calls.len() == fb.calls.len()
            {
                self.positional_done[a as usize] = true;
                // Each distinct pair of call targets once, however many call
                // sites repeat it.
                let sites = fa
                    .calls
                    .iter()
                    .zip(&fb.calls)
                    .map(|(x, y)| (*x, *y))
                    .collect::<std::collections::BTreeSet<_>>();
                for (x, y) in sites {
                    let (Ok(i), Ok(j)) = (xs.binary_search(&x), ys.binary_search(&y)) else {
                        continue;
                    };
                    let score = at(i, j);
                    if score >= PROPAGATION_FLOOR && score >= row_max(i) && score >= column_max(j) {
                        proposed.push((x, y, score));
                    }
                }
            }
            let best = |values: &mut dyn Iterator<Item = (usize, f64)>| {
                let mut first = (usize::MAX, f64::NEG_INFINITY);
                let mut second = f64::NEG_INFINITY;
                for (index, value) in values {
                    if value > first.1 {
                        second = first.1;
                        first = (index, value);
                    } else if value > second {
                        second = value;
                    }
                }
                (first.1 - second >= TIE_MARGIN).then_some(first)
            };
            for i in 0..xs.len() {
                let Some((j, value)) = best(&mut (0..ys.len()).map(|j| (j, at(i, j)))) else {
                    continue;
                };
                if value >= PROPAGATION_FLOOR
                    && best(&mut (0..xs.len()).map(|k| (k, at(k, j)))).is_some_and(|(k, _)| k == i)
                {
                    proposed.push((xs[i], ys[j], value));
                }
            }
        }
        Some(proposed)
    }
    /// Carries matches along the call graph from the `seeds` (matched A
    /// functions), one round at a time. A round collects what every pair in
    /// it proposes and only then accepts: a function proposed for one partner
    /// by every proposer is paired, and one proposed for two different
    /// partners is a tie with them. The order pairs are visited in therefore
    /// never decides a contested function. A round the budget stops accepts
    /// nothing. The next round looks at the new pairs and the matched pairs
    /// beside them, whose open neighbourhoods just shrank.
    pub(super) fn propagate(&mut self, seeds: &[u32]) -> Vec<u32> {
        let (module_a, module_b) = (self.a, self.b);
        let mut made = Vec::new();
        let mut frontier = seeds.to_vec();
        frontier.sort_unstable();
        frontier.dedup();
        while !frontier.is_empty() {
            let mut proposed = BTreeMap::<(u32, u32), f64>::new();
            for a in &frontier {
                if self.budget.late(PROPAGATION) {
                    return made;
                }
                let b = self.a_to_b[*a as usize];
                if b == NONE {
                    continue;
                }
                let Some(pairs) = self.proposals(*a, b) else {
                    return made;
                };
                for (x, y, score) in pairs {
                    let entry = proposed.entry((x, y)).or_insert(score);
                    *entry = entry.max(score);
                }
            }
            let mut partners_a = BTreeMap::<u32, Vec<u32>>::new();
            let mut partners_b = BTreeMap::<u32, Vec<u32>>::new();
            for (x, y) in proposed.keys() {
                partners_a.entry(*x).or_default().push(*y);
                partners_b.entry(*y).or_default().push(*x);
            }
            let mut accepted = Vec::new();
            let mut contested = Vec::new();
            for ((x, y), score) in &proposed {
                if partners_a[x].len() == 1 && partners_b[y].len() == 1 {
                    accepted.push((*x, *y, *score));
                } else {
                    contested.push((*x, *y, *score));
                }
            }
            if !contested.is_empty() {
                // A small union-find over just the contested functions: A
                // functions as themselves, B functions offset past every A.
                let offset = module_a.funcs.len() as u64;
                let mut parent = BTreeMap::<u64, u64>::new();
                fn root(parent: &mut BTreeMap<u64, u64>, mut x: u64) -> u64 {
                    while let Some(&up) = parent.get(&x) {
                        if up == x {
                            break;
                        }
                        x = up;
                    }
                    x
                }
                for (x, y, _) in &contested {
                    let (x, y) = (u64::from(*x), offset + u64::from(*y));
                    parent.entry(x).or_insert(x);
                    parent.entry(y).or_insert(y);
                    let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
                    if rx != ry {
                        parent.insert(rx.max(ry), rx.min(ry));
                    }
                }
                type Tie = (
                    std::collections::BTreeSet<u32>,
                    std::collections::BTreeSet<u32>,
                    f64,
                );
                let mut ties = BTreeMap::<u64, Tie>::new();
                for (x, y, score) in &contested {
                    let entry = ties.entry(root(&mut parent, u64::from(*x))).or_default();
                    entry.0.insert(*x);
                    entry.1.insert(*y);
                    entry.2 = entry.2.max(*score);
                }
                for (_, (a, b, score)) in ties {
                    self.group(
                        BY_CALL_GRAPH,
                        score,
                        a.into_iter().collect(),
                        b.into_iter().collect(),
                    );
                }
            }
            let mut next = Vec::new();
            for (x, y, score) in accepted {
                self.pair(x, y, BY_CALL_GRAPH, score);
                made.push(x);
                let fx = &module_a.funcs[x as usize];
                let fy = &module_b.funcs[y as usize];
                next.push(x);
                next.extend(
                    fx.callees
                        .iter()
                        .chain(&module_a.callers[x as usize])
                        .copied()
                        .filter(|n| self.a_to_b[*n as usize] != NONE),
                );
                next.extend(
                    fy.callees
                        .iter()
                        .chain(&module_b.callers[y as usize])
                        .map(|n| self.b_to_a[*n as usize])
                        .filter(|n| *n != NONE),
                );
            }
            next.sort_unstable();
            next.dedup();
            frontier = next;
        }
        made
    }
}
