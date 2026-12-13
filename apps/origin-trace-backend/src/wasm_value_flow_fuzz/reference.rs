//! The independent flow-sensitive reference: for every value, the leaves it
//! is built from backward and the leaves it carries forward, through locals,
//! joins, loop back edges to a fixpoint and same-block constant-address
//! stores.
use super::NLOC;
use std::collections::{BTreeSet, HashMap};

/// A leaf of the reference: kind and instruction index (or local).
pub(super) type Leaf = (&'static str, usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Prod {
    Instr(usize),
    Param(usize),
    Init(usize),
    LoopPhi(usize, usize),
    Phi(usize, usize),
}

/// The base of an address key: a constant, or the producer a `local.get`,
/// `local.tee` or add of a constant reads through to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Abs,
    Prod(Prod),
}

/// An address key: base and 32-bit displacement, as wasm_def_use keys cells.
type Key = (Base, u32);

#[derive(Clone, Debug)]
pub(super) struct V {
    pub(super) b: BTreeSet<Leaf>,
    pub(super) f: BTreeSet<Leaf>,
    prod: Prod,
    cval: Option<i64>,
    key: Key,
}

impl V {
    fn leaf(leaf: Leaf, prod: Prod, cval: Option<i64>) -> Self {
        Self {
            b: BTreeSet::from([leaf]),
            f: BTreeSet::from([leaf]),
            prod,
            cval,
            key: match cval {
                Some(value) => (Base::Abs, value as u32),
                None => (Base::Prod(prod), 0),
            },
        }
    }
    /// The same value seen through a `local.get` or `local.tee`: it keeps its
    /// address key.
    fn renamed(&self, prod: Prod) -> Self {
        Self {
            b: self.b.clone(),
            f: self.f.clone(),
            prod,
            cval: None,
            key: self.key,
        }
    }
    /// A new definition of the value (a `local.set`, a join, a forwarded
    /// read): a base of its own.
    fn rebased(&self, prod: Prod) -> Self {
        Self {
            key: (Base::Prod(prod), 0),
            ..self.renamed(prod)
        }
    }
}

fn join(values: &[V], ident: Prod) -> V {
    let mut b = BTreeSet::new();
    let mut f = BTreeSet::new();
    for value in values {
        b.extend(value.b.iter().copied());
        f.extend(value.f.iter().copied());
    }
    let same = values.iter().all(|value| value.prod == values[0].prod);
    V {
        b,
        f,
        prod: if same { values[0].prod } else { ident },
        cval: if same { values[0].cval } else { None },
        key: if same {
            values[0].key
        } else {
            (Base::Prod(ident), 0)
        },
    }
}

#[derive(Clone)]
struct Frame {
    kind: &'static str,
    arity: usize,
    height: usize,
    entry: Vec<V>,
    incoming: Vec<(Vec<V>, Vec<V>)>,
    reachable_at_entry: bool,
    index: usize,
    then: Option<(Vec<V>, Vec<V>)>,
}

pub(super) struct Reference {
    pub(super) rec: HashMap<usize, Vec<V>>,
    pub(super) live: Vec<bool>,
    pub(super) sinks: Vec<(usize, usize, V)>,
}

pub(super) fn analyze(instrs: &[String]) -> Reference {
    let op = |i: usize| instrs[i].split_whitespace().next().unwrap_or("");
    let arg = |i: usize| -> usize {
        instrs[i]
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };
    let mut writes: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    let mut open: Vec<usize> = Vec::new();
    for i in 0..instrs.len() {
        match op(i) {
            "block" | "loop" | "if" => open.push(i),
            "end" => {
                open.pop();
            }
            "local.set" | "local.tee" => {
                for &j in &open {
                    if op(j) == "loop" {
                        writes.entry(j).or_default().insert(arg(i));
                    }
                }
            }
            _ => {}
        }
    }
    let mut back: HashMap<usize, Vec<V>> = HashMap::new();
    for _pass in 0..60 {
        let mut rec: HashMap<usize, Vec<V>> = HashMap::new();
        let mut live = vec![false; instrs.len()];
        let mut sinks = Vec::new();
        let mut changed = false;
        let mut locals: Vec<V> = (0..NLOC)
            .map(|n| {
                if n < 2 {
                    V::leaf(("param", n), Prod::Param(n), None)
                } else {
                    V::leaf(("init", n), Prod::Init(n), None)
                }
            })
            .collect();
        let mut st: Vec<V> = Vec::new();
        let mut reach = true;
        let mut store: Option<(Key, V)> = None;
        // The value of each `global.set` in this block, read by a `global.get`
        // of the same global with no call or control transfer between.
        let mut globals: HashMap<usize, V> = HashMap::new();
        let mut frames = vec![Frame {
            kind: "func",
            arity: 1,
            height: 0,
            entry: Vec::new(),
            incoming: Vec::new(),
            reachable_at_entry: true,
            index: 0,
            then: None,
        }];
        let label_arity = |frames: &[Frame], depth: usize| {
            let frame = &frames[frames.len() - 1 - depth];
            if frame.kind == "loop" { 0 } else { frame.arity }
        };
        let top = |st: &[V], n: usize| st[st.len() - n..].to_vec();
        for i in 0..instrs.len() {
            let o = op(i);
            live[i] = reach;
            if !reach && !matches!(o, "block" | "loop" | "if" | "else" | "end") {
                continue;
            }
            if matches!(
                o,
                "block"
                    | "loop"
                    | "if"
                    | "else"
                    | "end"
                    | "br"
                    | "br_if"
                    | "br_table"
                    | "return"
                    | "call"
                    | "i32.store"
            ) {
                store = None;
                if o != "i32.store" {
                    globals.clear();
                }
            }
            let mut branch = |frames: &mut Vec<Frame>,
                              depth: usize,
                              values: Vec<V>,
                              locals: &[V],
                              sinks: &mut Vec<(usize, usize, V)>| {
                let at = frames.len() - 1 - depth;
                match frames[at].kind {
                    "func" => {
                        for (k, value) in values.into_iter().enumerate() {
                            sinks.push((i, k, value));
                        }
                    }
                    "loop" => {
                        let index = frames[at].index;
                        let current = locals.to_vec();
                        let merged: Vec<V> = match back.get(&index) {
                            None => current,
                            Some(old) => old
                                .iter()
                                .zip(&current)
                                .enumerate()
                                .map(|(n, (a, b))| {
                                    join(&[a.clone(), b.clone()], Prod::LoopPhi(index, n))
                                })
                                .collect(),
                        };
                        let differs = back.get(&index).is_none_or(|old| {
                            old.iter()
                                .zip(&merged)
                                .any(|(a, b)| a.b != b.b || a.f != b.f)
                        });
                        if differs {
                            changed = true;
                        }
                        back.insert(
                            index,
                            merged
                                .iter()
                                .enumerate()
                                .map(|(n, v)| v.rebased(Prod::LoopPhi(index, n)))
                                .collect(),
                        );
                    }
                    _ => frames[at].incoming.push((values, locals.to_vec())),
                }
            };
            match o {
                "i32.const" => {
                    let value: i64 = instrs[i]
                        .split_whitespace()
                        .nth(1)
                        .unwrap()
                        .parse()
                        .unwrap();
                    st.push(V::leaf(("const", i), Prod::Instr(i), Some(value)));
                }
                "local.get" => {
                    let v = locals[arg(i)].renamed(Prod::Instr(i));
                    st.push(v);
                }
                "local.set" | "local.tee" => {
                    let v = st.pop().unwrap();
                    rec.insert(i, vec![v.clone()]);
                    // A tee is read through to its input; a set is a definition.
                    locals[arg(i)] = if o == "local.tee" {
                        v.renamed(Prod::Instr(i))
                    } else {
                        v.rebased(Prod::Instr(i))
                    };
                    if o == "local.tee" {
                        st.push(v.renamed(Prod::Instr(i)));
                    }
                }
                "global.get" => match globals.get(&arg(i)) {
                    Some(value) => {
                        let mut v = value.rebased(Prod::Instr(i));
                        v.f.insert(("global", i));
                        st.push(v);
                    }
                    None => st.push(V::leaf(("global", i), Prod::Instr(i), None)),
                },
                "global.set" | "drop" => {
                    let v = st.pop().unwrap();
                    rec.insert(i, vec![v.clone()]);
                    if o == "global.set" {
                        globals.insert(arg(i), v.clone());
                    }
                    sinks.push((i, 0, v));
                }
                "i32.add" => {
                    let b = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    let mut sum = join(&[a.clone(), b.clone()], Prod::Instr(i));
                    sum.prod = Prod::Instr(i);
                    sum.cval = None;
                    // An add of a constant moves the other operand's key.
                    sum.key = match (a.cval, b.cval) {
                        (_, Some(c)) => (a.key.0, a.key.1.wrapping_add(c as u32)),
                        (Some(c), None) => (b.key.0, b.key.1.wrapping_add(c as u32)),
                        (None, None) => (Base::Prod(Prod::Instr(i)), 0),
                    };
                    rec.insert(i, vec![a, b]);
                    st.push(sum);
                }
                "select" => {
                    let c = st.pop().unwrap();
                    let b = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    let mut bs: BTreeSet<Leaf> = a.b.union(&b.b).copied().collect();
                    bs.extend(c.b.iter().copied());
                    let fs: BTreeSet<Leaf> = a.f.union(&b.f).copied().collect();
                    rec.insert(i, vec![a, b, c.clone()]);
                    sinks.push((i, 2, c));
                    st.push(V {
                        b: bs,
                        f: fs,
                        prod: Prod::Instr(i),
                        cval: None,
                        key: (Base::Prod(Prod::Instr(i)), 0),
                    });
                }
                "i32.load" => {
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    // A load of the latest store's key in this block is that
                    // store's value, not a source of its own; its address is
                    // still followed.
                    let forwarded = match &store {
                        Some((key, value)) if *key == a.key => Some(value.clone()),
                        _ => None,
                    };
                    // A forwarded load is still an instruction a forward
                    // slice can start from: its own leaf joins the value's
                    // forward origins but not its backward sources.
                    let mut v = match &forwarded {
                        Some(value) => {
                            let mut v = value.rebased(Prod::Instr(i));
                            v.f.insert(("load", i));
                            v
                        }
                        None => V::leaf(("load", i), Prod::Instr(i), None),
                    };
                    v.b.extend(a.b.iter().copied());
                    let mut inputs = vec![a.clone()];
                    if let Some(value) = forwarded {
                        inputs.push(value);
                    }
                    rec.insert(i, inputs);
                    st.push(v);
                }
                "i32.store" => {
                    let v = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    sinks.push((i, 1, v.clone()));
                    store = Some((a.key, v.clone()));
                    rec.insert(i, vec![a, v]);
                }
                "call" => {
                    let a = st.pop().unwrap();
                    rec.insert(i, vec![a.clone()]);
                    sinks.push((i, 0, a));
                    st.push(V::leaf(("call", i), Prod::Instr(i), None));
                }
                "block" | "loop" | "if" => {
                    let arity = usize::from(instrs[i].contains("(result"));
                    if o == "if" && reach {
                        let c = st.pop().unwrap();
                        rec.insert(i, vec![c.clone()]);
                        sinks.push((i, 0, c));
                    }
                    frames.push(Frame {
                        kind: if o == "block" {
                            "block"
                        } else if o == "loop" {
                            "loop"
                        } else {
                            "if"
                        },
                        arity,
                        height: st.len(),
                        entry: locals.clone(),
                        incoming: Vec::new(),
                        reachable_at_entry: reach,
                        index: i,
                        then: None,
                    });
                    if o == "loop" && reach {
                        let previous = back.get(&i).cloned();
                        for &n in writes.get(&i).into_iter().flatten() {
                            let mut values = vec![locals[n].clone()];
                            if let Some(previous) = &previous {
                                values.push(previous[n].clone());
                            }
                            locals[n] =
                                join(&values, Prod::LoopPhi(i, n)).rebased(Prod::LoopPhi(i, n));
                        }
                    }
                }
                "else" => {
                    let frame = frames.last_mut().unwrap();
                    if reach {
                        frame.then = Some((top(&st, frame.arity), locals.clone()));
                    }
                    st.truncate(frame.height);
                    locals = frame.entry.clone();
                    reach = frame.reachable_at_entry;
                    frame.kind = "else";
                }
                "end" => {
                    let frame = frames.last().unwrap().clone();
                    if frame.kind == "func" {
                        if reach {
                            let values = top(&st, 1);
                            rec.insert(i, values.clone());
                            for (k, value) in values.into_iter().enumerate() {
                                sinks.push((i, k, value));
                            }
                        }
                        break;
                    }
                    frames.pop();
                    if frame.kind == "loop" {
                        if reach {
                            let values = top(&st, frame.arity);
                            st.truncate(frame.height);
                            st.extend(values.iter().cloned());
                            if !values.is_empty() {
                                rec.insert(i, values);
                            }
                        } else {
                            st.truncate(frame.height);
                        }
                        continue;
                    }
                    let mut incoming = frame.incoming.clone();
                    if let Some(then) = frame.then.clone() {
                        incoming.insert(0, then);
                    }
                    if reach {
                        incoming.push((top(&st, frame.arity), locals.clone()));
                    }
                    if frame.kind == "if" && frame.reachable_at_entry {
                        incoming.push((Vec::new(), frame.entry.clone()));
                    }
                    st.truncate(frame.height);
                    if incoming.is_empty() {
                        reach = false;
                        locals = frame.entry.clone();
                        continue;
                    }
                    reach = true;
                    if frame.arity > 0 {
                        let values: Vec<V> = incoming
                            .iter()
                            .map(|(values, _)| values[0].clone())
                            .collect();
                        let v = join(&values, Prod::Phi(i, usize::MAX));
                        st.push(v.clone());
                        rec.insert(i, vec![v]);
                    }
                    locals = (0..NLOC)
                        .map(|n| {
                            let values: Vec<V> = incoming
                                .iter()
                                .map(|(_, locals)| locals[n].clone())
                                .collect();
                            join(&values, Prod::Phi(i, n))
                        })
                        .collect();
                }
                "br" => {
                    let depth = arg(i);
                    let values = top(&st, label_arity(&frames, depth));
                    rec.insert(i, values.clone());
                    branch(&mut frames, depth, values, &locals, &mut sinks);
                    reach = false;
                    let height = frames.last().unwrap().height;
                    st.truncate(height);
                }
                "br_if" => {
                    let depth = arg(i);
                    let c = st.pop().unwrap();
                    let values = top(&st, label_arity(&frames, depth));
                    let mut inputs = values.clone();
                    inputs.push(c.clone());
                    sinks.push((i, values.len(), c));
                    rec.insert(i, inputs);
                    branch(&mut frames, depth, values, &locals, &mut sinks);
                }
                "br_table" => {
                    let targets: Vec<usize> = instrs[i]
                        .split_whitespace()
                        .skip(1)
                        .map(|t| t.parse().unwrap())
                        .collect();
                    let mut distinct = targets.clone();
                    distinct.sort_unstable();
                    distinct.dedup();
                    let c = st.pop().unwrap();
                    let values = top(&st, label_arity(&frames, *targets.last().unwrap()));
                    let mut inputs = values.clone();
                    inputs.push(c.clone());
                    sinks.push((i, values.len(), c));
                    rec.insert(i, inputs);
                    for depth in distinct {
                        branch(&mut frames, depth, values.clone(), &locals, &mut sinks);
                    }
                    reach = false;
                    let height = frames.last().unwrap().height;
                    st.truncate(height);
                }
                "return" => {
                    let values = top(&st, 1);
                    rec.insert(i, values.clone());
                    for (k, value) in values.into_iter().enumerate() {
                        sinks.push((i, k, value));
                    }
                    reach = false;
                    let height = frames.last().unwrap().height;
                    st.truncate(height);
                }
                other => panic!("unexpected {other}"),
            }
        }
        if !changed {
            return Reference { rec, live, sinks };
        }
    }
    panic!("reference did not reach a fixpoint");
}
