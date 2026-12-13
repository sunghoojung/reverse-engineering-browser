//! The matching passes in contract order: the exact keys, rounds of exact
//! matching and propagation, the structural pass, and the rows that matched,
//! tied and open functions become.
use super::{
    ADDED, AMBIGUOUS, BY_BYTES, BY_EXPORT, BY_IMPORT, BY_NAME, BY_NORMALIZED, Budget, CHANGED,
    EXACT, Func, Group, IDENTICAL, MAX_EXACT_ROUNDS, Matcher, Module, NONE, REMOVED, RENUMBERED,
    Row, Shape, UNCLASSIFIED, bytes_key,
};
use std::collections::{BTreeMap, HashMap};

fn ratio(a: u32, b: u32) -> f64 {
    if a == b {
        1.0
    } else {
        f64::from(a.min(b)) / f64::from(a.max(b))
    }
}

/// A score in [0, 1]: weighted histogram overlap, size, control shape, calls,
/// and whether the control skeletons are identical. The weights are part of
/// fingerprint version 1.
fn similarity(x: &Shape, y: &Shape) -> f64 {
    let (mut low, mut high) = (0u64, 0u64);
    for (a, b) in x.histogram.iter().zip(&y.histogram) {
        low += u64::from(*a.min(b));
        high += u64::from(*a.max(b));
    }
    let histogram = if high == 0 {
        1.0
    } else {
        low as f64 / high as f64
    };
    let control =
        (ratio(x.blocks, y.blocks) + ratio(x.loops, y.loops) + ratio(x.branches, y.branches)) / 3.0;
    let calls = (ratio(x.calls, y.calls) + ratio(x.callees, y.callees)) / 2.0;
    let skeleton = if x.skeleton == y.skeleton { 1.0 } else { 0.0 };
    0.45 * histogram
        + 0.15 * ratio(x.instructions, y.instructions)
        + 0.2 * control
        + 0.1 * calls
        + 0.1 * skeleton
}

fn single(status: u8, a: Option<u32>, b: Option<u32>) -> Row {
    Row {
        status,
        method: None,
        score: 0.0,
        a,
        b,
        group: None,
    }
}

impl<'m> Matcher<'m> {
    pub(super) fn new(a: &'m Module, b: &'m Module, budget: Budget<'m>) -> Self {
        Self {
            a,
            b,
            a_to_b: vec![NONE; a.funcs.len()],
            b_to_a: vec![NONE; b.funcs.len()],
            method: vec![(0, 0.0); a.funcs.len()],
            grouped_a: vec![false; a.funcs.len()],
            grouped_b: vec![false; b.funcs.len()],
            groups: Vec::new(),
            budget,
            positional_done: vec![false; a.funcs.len()],
            same_index_space: false,
            scores: HashMap::new(),
            structural_incomplete: false,
        }
    }
    pub(super) fn open_a(&self, index: u32) -> bool {
        self.a_to_b
            .get(index as usize)
            .is_some_and(|b| *b == NONE && !self.grouped_a[index as usize])
    }
    pub(super) fn open_b(&self, index: u32) -> bool {
        self.b_to_a
            .get(index as usize)
            .is_some_and(|a| *a == NONE && !self.grouped_b[index as usize])
    }
    pub(super) fn pair(&mut self, a: u32, b: u32, method: u8, score: f64) {
        self.a_to_b[a as usize] = b;
        self.b_to_a[b as usize] = a;
        self.method[a as usize] = (method, score);
    }
    pub(super) fn same_signature(&self, a: u32, b: u32) -> bool {
        self.a.funcs[a as usize].signature == self.b.funcs[b as usize].signature
    }
    /// A similarity score taken from the budget; `None` once it is spent.
    pub(super) fn score(&mut self, step: &'static str, a: u32, b: u32) -> Option<f64> {
        self.budget.score(step).then(|| {
            similarity(
                &self.a.funcs[a as usize].shape,
                &self.b.funcs[b as usize].shape,
            )
        })
    }
    /// Groups the open functions of both sides by `key`. A key held by exactly
    /// one function on each side is a match; any other shared key is a tie
    /// left for later passes or reported as ambiguous.
    fn groups_by<K: std::hash::Hash + Eq + Ord + Clone>(
        &self,
        key: impl Fn(&Func) -> Option<K>,
    ) -> BTreeMap<K, (Vec<u32>, Vec<u32>)> {
        let mut groups = HashMap::<K, (Vec<u32>, Vec<u32>)>::new();
        for func in &self.a.funcs {
            if self.open_a(func.index)
                && let Some(k) = key(func)
            {
                groups.entry(k).or_default().0.push(func.index);
            }
        }
        for func in &self.b.funcs {
            if self.open_b(func.index)
                && let Some(k) = key(func)
                && let Some(group) = groups.get_mut(&k)
            {
                group.1.push(func.index);
            }
        }
        groups
            .into_iter()
            .filter(|(_, (a, b))| !a.is_empty() && !b.is_empty())
            .collect()
    }
    fn exact<K: std::hash::Hash + Eq + Ord + Clone>(
        &mut self,
        method: u8,
        key: impl Fn(&Func) -> Option<K>,
        made: &mut Vec<u32>,
    ) {
        if self.budget.late(EXACT) {
            return;
        }
        for (_, (a, b)) in self.groups_by(key) {
            if a.len() == 1 && b.len() == 1 {
                let score = match method {
                    BY_BYTES | BY_NORMALIZED => 1.0,
                    _ => similarity(
                        &self.a.funcs[a[0] as usize].shape,
                        &self.b.funcs[b[0] as usize].shape,
                    ),
                };
                self.pair(a[0], b[0], method, score);
                made.push(a[0]);
            }
        }
    }
    /// Every exact key in contract order; returns the A functions it matched.
    fn exact_passes(&mut self) -> Vec<u32> {
        let defined = |f: &Func| f.import.is_none();
        let mut made = Vec::new();
        self.exact(
            BY_IMPORT,
            |f| {
                f.import.as_ref().map(|i| {
                    (
                        i.module.clone(),
                        i.name.clone(),
                        f.signature,
                        i.same_signature,
                    )
                })
            },
            &mut made,
        );
        self.exact(
            BY_IMPORT,
            |f| {
                f.import
                    .as_ref()
                    .map(|i| (i.module.clone(), i.name.clone(), i.same_name))
            },
            &mut made,
        );
        // Equal bytes mean an equal function only when nothing in the body
        // names another item by index: a thunk's `call 1` names a different
        // function in a build with one function inserted before it. The
        // signature is part of the key because the body bytes do not carry
        // it: `local.get 0` is the same bytes over an i32 and an i64.
        self.exact(BY_BYTES, bytes_key, &mut made);
        // The normalized hash with the address map (each address as segment
        // and offset), before the normalized hash alone: moved readers of
        // different offsets pair with the reader of the same offset.
        self.exact(
            BY_NORMALIZED,
            |f| defined(f).then_some((f.normalized, f.addresses)),
            &mut made,
        );
        self.exact(
            BY_NORMALIZED,
            |f| defined(f).then_some(f.normalized),
            &mut made,
        );
        self.exact(
            BY_EXPORT,
            |f| defined(f).then(|| f.export.clone()).flatten(),
            &mut made,
        );
        self.exact(
            BY_NAME,
            |f| defined(f).then(|| f.section_name.clone()).flatten(),
            &mut made,
        );
        made
    }
    /// Exact passes and propagation until neither adds a match, at most
    /// `MAX_EXACT_ROUNDS` times.
    fn settle(&mut self, mut seeds: Vec<u32>) {
        for _ in 0..MAX_EXACT_ROUNDS {
            seeds.extend(self.exact_passes());
            if seeds.is_empty() || self.budget.stopped.is_some() {
                break;
            }
            let carried = self.propagate(&seeds);
            seeds = carried;
            if seeds.is_empty() {
                // Propagation added nothing, so no exact tie can have opened.
                break;
            }
        }
    }
    /// Functions still sharing an exact key with another open function. They
    /// stay out of the structural pass, which could only tie them again.
    pub(super) fn exact_ties(&self) -> Vec<(u8, Vec<u32>, Vec<u32>)> {
        let defined = |f: &Func| f.import.is_none();
        let mut ties = Vec::new();
        for (_, (a, b)) in self.groups_by(bytes_key) {
            ties.push((BY_BYTES, a, b));
        }
        let mut seen_a = vec![false; self.a.funcs.len()];
        for (_, a, _) in &ties {
            for index in a {
                seen_a[*index as usize] = true;
            }
        }
        for (_, (a, b)) in self.groups_by(|f| defined(f).then_some(f.normalized)) {
            if a.iter().all(|index| !seen_a[*index as usize]) {
                ties.push((BY_NORMALIZED, a, b));
            }
        }
        ties
    }
    pub(super) fn group(&mut self, method: u8, score: f64, mut a: Vec<u32>, mut b: Vec<u32>) {
        a.sort_unstable();
        b.sort_unstable();
        for index in &a {
            self.grouped_a[*index as usize] = true;
        }
        for index in &b {
            self.grouped_b[*index as usize] = true;
        }
        self.groups.push(Group {
            method,
            score,
            a,
            b,
        });
    }
    /// Whether each call site and each `ref.func` of a matched pair names the
    /// matched function on the other side.
    fn targets_correspond(&self, fa: &Func, fb: &Func) -> bool {
        let same = |x: &[u32], y: &[u32]| {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(x, y)| self.a_to_b.get(*x as usize) == Some(y))
        };
        same(&fa.calls, &fb.calls) && same(&fa.refs, &fb.refs)
    }
    /// Inside one exact tie, pairs the members whose bytes, signature and
    /// address map no other member on either side shares, and returns the
    /// rest. Only sound when the index space is the same: every index the
    /// bytes name then names the same item, except call and `ref.func`
    /// targets, which the status still checks through the match.
    fn pair_equal_bytes(&mut self, a: Vec<u32>, b: Vec<u32>) -> (Vec<u32>, Vec<u32>) {
        let key = |f: &Func| (f.signature, f.body, f.addresses);
        let mut counts = HashMap::<_, (u32, u32, u32, u32)>::new();
        for index in &a {
            let entry = counts
                .entry(key(&self.a.funcs[*index as usize]))
                .or_default();
            entry.0 += 1;
            entry.1 = *index;
        }
        for index in &b {
            let entry = counts
                .entry(key(&self.b.funcs[*index as usize]))
                .or_default();
            entry.2 += 1;
            entry.3 = *index;
        }
        for (count_a, x, count_b, y) in counts.into_values() {
            if count_a == 1 && count_b == 1 {
                self.pair(x, y, BY_BYTES, 1.0);
            }
        }
        let a = a.into_iter().filter(|i| self.open_a(*i)).collect();
        let b = b.into_iter().filter(|i| self.open_b(*i)).collect();
        (a, b)
    }
    pub(super) fn run(mut self) -> (Vec<Row>, Vec<Group>, Budget<'m>, bool) {
        self.settle(Vec::new());
        if self.budget.stopped.is_none() {
            let made = self.structural();
            if self.budget.stopped.is_none() && !made.is_empty() {
                self.settle(made);
            }
        }
        // A stopped run never resolved its ties, so it reports them as
        // unclassified rather than as settled ambiguity.
        let ties = if self.budget.stopped.is_none() {
            self.exact_ties()
        } else {
            Vec::new()
        };
        for (method, a, b) in ties {
            let a = a
                .into_iter()
                .filter(|i| self.open_a(*i))
                .collect::<Vec<_>>();
            let b = b
                .into_iter()
                .filter(|i| self.open_b(*i))
                .collect::<Vec<_>>();
            let (a, b) = if self.same_index_space {
                self.pair_equal_bytes(a, b)
            } else {
                (a, b)
            };
            if !a.is_empty() && !b.is_empty() {
                self.group(method, 1.0, a, b);
            }
        }
        let unknown = self.budget.stopped.is_some() || self.a.truncated || self.b.truncated;
        let mut rows = Vec::new();
        for (id, group) in self.groups.iter().enumerate() {
            let member = |a: Option<u32>, b: Option<u32>| Row {
                status: AMBIGUOUS,
                method: Some(group.method),
                score: group.score,
                a,
                b,
                group: Some(id as u32),
            };
            rows.extend(group.a.iter().map(|a| member(Some(*a), None)));
            rows.extend(group.b.iter().map(|b| member(None, Some(*b))));
        }
        for (a, b) in self.a_to_b.iter().enumerate() {
            let fa = &self.a.funcs[a];
            if *b == NONE {
                if !self.grouped_a[a] {
                    rows.push(single(
                        if unknown { UNCLASSIFIED } else { REMOVED },
                        Some(fa.index),
                        None,
                    ));
                }
                continue;
            }
            let fb = &self.b.funcs[*b as usize];
            let (method, score) = self.method[a];
            let status = match (&fa.import, &fb.import) {
                (Some(x), Some(y))
                    if fa.signature == fb.signature && x.module == y.module && x.name == y.name =>
                {
                    IDENTICAL
                }
                (Some(_), Some(_)) => CHANGED,
                // Equal bytes are equal meaning only when the items the body
                // names by index have the same types: the normalized hash
                // carries the signature, each global's type and each called
                // or referenced type, so an equal-bytes body that reads an
                // i64 global where A read an i32 one is changed.
                _ if fa.body == fb.body
                    && fa.normalized == fb.normalized
                    && fa.addresses == fb.addresses
                    && self.targets_correspond(fa, fb) =>
                {
                    IDENTICAL
                }
                _ if fa.normalized == fb.normalized
                    && fa.addresses == fb.addresses
                    && self.targets_correspond(fa, fb) =>
                {
                    RENUMBERED
                }
                _ => CHANGED,
            };
            rows.push(Row {
                status,
                method: Some(method),
                score,
                a: Some(fa.index),
                b: Some(fb.index),
                group: None,
            });
        }
        for (b, a) in self.b_to_a.iter().enumerate() {
            if *a == NONE && !self.grouped_b[b] {
                rows.push(single(
                    if unknown { UNCLASSIFIED } else { ADDED },
                    None,
                    Some(b as u32),
                ));
            }
        }
        rows.sort_by_key(|row| {
            (
                row.status,
                row.group.unwrap_or(0),
                row.a.unwrap_or(NONE),
                row.b.unwrap_or(NONE),
            )
        });
        let incomplete = self.structural_incomplete;
        (rows, self.groups, self.budget, incomplete)
    }
}
