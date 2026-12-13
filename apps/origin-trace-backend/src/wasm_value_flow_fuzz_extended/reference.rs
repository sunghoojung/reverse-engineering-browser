//! The independent flow-sensitive reference over typed values: frames,
//! catch clauses and the fixpoint analysis of one generated body.
use super::{
    NLOC,
    values::{Base, Key, Leaf, Prod, V, add_join, join, op_join},
};
use std::collections::{BTreeSet, HashMap};

#[derive(Clone)]
struct Frame {
    kind: &'static str,
    params: usize,
    results: usize,
    height: usize,
    entry: Vec<V>,
    param_values: Vec<V>,
    incoming: Vec<(Vec<V>, Vec<V>)>,
    reachable_at_entry: bool,
    index: usize,
    then: Option<(Vec<V>, Vec<V>)>,
    /// try_table: (label depth from outside, values count)
    catches: Vec<(usize, usize)>,
    writes: Vec<Vec<V>>,
}

impl Frame {
    fn label_arity(&self) -> usize {
        if self.kind == "loop" {
            self.params
        } else {
            self.results
        }
    }
}

pub(super) struct Reference {
    pub(super) rec: HashMap<usize, Vec<V>>,
    pub(super) live: Vec<bool>,
    pub(super) sinks: Vec<(usize, usize, V)>,
}

fn group_count(text: &str, key: &str) -> usize {
    let mut count = 0;
    let mut rest = text;
    while let Some(at) = rest.find(key) {
        let after = &rest[at + key.len()..];
        let close = after.find(')').unwrap();
        count += after[..close].split_whitespace().count();
        rest = &after[close..];
    }
    count
}

fn catches_of(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("(catch") {
        let after = &rest[at + 1..];
        let close = after.find(')').unwrap();
        let words: Vec<&str> = after[..close].split_whitespace().collect();
        let tag_count = |t: &str| if t == "0" { 1 } else { 2 };
        let entry = match words[0] {
            "catch" => (words[2].parse().unwrap(), tag_count(words[1])),
            "catch_ref" => (words[2].parse().unwrap(), tag_count(words[1]) + 1),
            "catch_all" => (words[1].parse().unwrap(), 0),
            "catch_all_ref" => (words[1].parse().unwrap(), 1),
            other => panic!("{other}"),
        };
        out.push(entry);
        rest = &after[close..];
    }
    out
}

/// (pops, pushes, leaf kind or None for an operation) of a plain operator.
pub(super) fn plain(o: &str) -> Option<(usize, usize, Option<&'static str>)> {
    Some(match o {
        "i32.const" | "i64.const" | "f32.const" | "f64.const" | "ref.func" | "ref.null" => {
            (0, 1, Some("const"))
        }
        "i32.add" | "i64.mul" | "f32.add" | "f64.sub" | "i64.eq" | "f32.lt" => (2, 1, None),
        "i32.eqz" | "i32.wrap_i64" | "i64.extend_i32_s" | "f32.convert_i32_s"
        | "f32.demote_f64" | "f64.promote_f32" | "f64.convert_i64_u" | "ref.is_null" => {
            (1, 1, None)
        }
        _ => return None,
    })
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
            "block" | "loop" | "if" | "try_table" => open.push(i),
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
    // loop index -> (params, locals) carried by back edges
    let mut back: HashMap<usize, (Vec<V>, Vec<V>)> = HashMap::new();
    for _pass in 0..80 {
        let mut rec: HashMap<usize, Vec<V>> = HashMap::new();
        let mut live = vec![false; instrs.len()];
        let mut sinks: Vec<(usize, usize, V)> = Vec::new();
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
        // (address, offset, class, value)
        let mut store: Option<(Key, String, String, V)> = None;
        // The value of each `global.set` in this block, read by a `global.get`
        // of the same global with no call or control transfer between.
        let mut globals: HashMap<usize, V> = HashMap::new();
        let mut frames = vec![Frame {
            kind: "func",
            params: 0,
            results: 1,
            height: 0,
            entry: Vec::new(),
            param_values: Vec::new(),
            incoming: Vec::new(),
            reachable_at_entry: true,
            index: 0,
            then: None,
            catches: Vec::new(),
            writes: Vec::new(),
        }];
        let top = |st: &[V], n: usize| st[st.len() - n..].to_vec();
        // Delivers values and locals to the frame at `at`.
        let deliver = |frames: &mut Vec<Frame>,
                       at: usize,
                       i: usize,
                       values: Vec<V>,
                       locals: Vec<V>,
                       sinks: &mut Vec<(usize, usize, V)>,
                       back: &mut HashMap<usize, (Vec<V>, Vec<V>)>,
                       changed: &mut bool| {
            match frames[at].kind {
                "func" => {
                    for (k, value) in values.into_iter().enumerate() {
                        sinks.push((i, k, value));
                    }
                }
                "loop" => {
                    let index = frames[at].index;
                    let merged: (Vec<V>, Vec<V>) = match back.get(&index) {
                        None => (values, locals),
                        Some((op_, ol)) => (
                            op_.iter()
                                .zip(&values)
                                .enumerate()
                                .map(|(n, (a, b))| {
                                    join(&[a.clone(), b.clone()], Prod::LoopPhi(index, 1000 + n))
                                })
                                .collect(),
                            ol.iter()
                                .zip(&locals)
                                .enumerate()
                                .map(|(n, (a, b))| {
                                    join(&[a.clone(), b.clone()], Prod::LoopPhi(index, n))
                                })
                                .collect(),
                        ),
                    };
                    let differs = back.get(&index).is_none_or(|(op_, ol)| {
                        op_.iter()
                            .chain(ol.iter())
                            .zip(merged.0.iter().chain(merged.1.iter()))
                            .any(|(a, b)| a.b != b.b || a.f != b.f)
                    });
                    if differs {
                        *changed = true;
                    }
                    back.insert(index, merged);
                }
                _ => frames[at].incoming.push((values, locals)),
            }
        };
        for i in 0..instrs.len() {
            let o = op(i);
            live[i] = reach;
            if !reach && !matches!(o, "block" | "loop" | "if" | "else" | "end" | "try_table") {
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
                    | "call_indirect"
                    | "call_ref"
                    | "return_call"
                    | "return_call_indirect"
                    | "throw"
                    | "throw_ref"
                    | "try_table"
                    | "i32.atomic.rmw.add"
                    | "i64.atomic.rmw.xchg"
                    | "i32.atomic.store"
                    | "memory.fill"
                    | "memory.copy"
                    | "memory.grow"
                    | "i64.store32"
            ) || o.ends_with(".store")
            {
                // stores set their own fact below
                if !o.ends_with(".store") || o == "i32.atomic.store" {
                    store = None;
                }
                // Memory operations leave globals alone; control transfers,
                // calls and throws end what a `global.set` stands for.
                if !matches!(
                    o,
                    "i32.atomic.rmw.add"
                        | "i64.atomic.rmw.xchg"
                        | "i32.atomic.store"
                        | "memory.fill"
                        | "memory.copy"
                        | "memory.grow"
                        | "i64.store32"
                ) && !o.ends_with(".store")
                {
                    globals.clear();
                }
            }
            // record writes into every open try_table
            let note_write = |frames: &mut Vec<Frame>, n: usize, v: &V| {
                for frame in frames.iter_mut() {
                    if frame.kind == "try_table" && frame.writes.len() == NLOC {
                        frame.writes[n].push(v.clone());
                    }
                }
            };
            if let Some((pops, pushes, leaf)) = plain(o) {
                let args: Vec<V> = st.split_off(st.len() - pops);
                if pops > 0 {
                    rec.insert(i, args.clone());
                }
                let v = match leaf {
                    Some(kind) => {
                        let cval = if o == "i32.const" {
                            Some(
                                instrs[i]
                                    .split_whitespace()
                                    .nth(1)
                                    .unwrap()
                                    .parse()
                                    .unwrap(),
                            )
                        } else {
                            None
                        };
                        V::leaf((kind, i), Prod::Instr(i), cval)
                    }
                    None if o == "i32.add" => add_join(&args, i),
                    None => op_join(&args, i),
                };
                for _ in 0..pushes {
                    st.push(v.clone());
                }
                continue;
            }
            match o {
                "local.get" => {
                    let v = locals[arg(i)].renamed(Prod::Instr(i));
                    st.push(v);
                }
                "local.set" | "local.tee" => {
                    let v = st.pop().unwrap();
                    rec.insert(i, vec![v.clone()]);
                    // A tee is read through to its input; a set is a definition.
                    let def = if o == "local.tee" {
                        v.renamed(Prod::Instr(i))
                    } else {
                        v.rebased(Prod::Instr(i))
                    };
                    note_write(&mut frames, arg(i), &def);
                    locals[arg(i)] = def.clone();
                    if o == "local.tee" {
                        st.push(def);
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
                _ if o.contains(".load") => {
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    let class = o.to_owned();
                    let offset = instrs[i].split_whitespace().nth(1).unwrap_or("").to_owned();
                    let full = matches!(o, "i32.load" | "i64.load" | "f32.load" | "f64.load");
                    // A full-width load of the latest store's key, offset and
                    // type in this block is that store's value, not a source
                    // of its own; its address is still followed.
                    let forwarded = match &store {
                        Some((key, soff, sclass, value))
                            if full
                                && *key == a.key
                                && *soff == offset
                                && sclass.replace(".store", ".load") == class =>
                        {
                            Some(value.clone())
                        }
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
                "i32.store" | "i64.store" | "f32.store" | "f64.store" | "i64.store32"
                | "i32.atomic.store" => {
                    let v = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    sinks.push((i, 1, v.clone()));
                    store = None;
                    if !matches!(o, "i64.store32" | "i32.atomic.store") {
                        let offset = instrs[i].split_whitespace().nth(1).unwrap_or("").to_owned();
                        store = Some((a.key, offset, o.to_owned(), v.clone()));
                    }
                    rec.insert(i, vec![a, v]);
                }
                "i32.atomic.rmw.add" | "i64.atomic.rmw.xchg" => {
                    let v = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    sinks.push((i, 1, v.clone()));
                    let mut r = V::leaf(("atomic", i), Prod::Instr(i), None);
                    r.b.extend(a.b.iter().copied());
                    rec.insert(i, vec![a, v]);
                    st.push(r);
                }
                "memory.fill" | "memory.copy" => {
                    let args = st.split_off(st.len() - 3);
                    for (k, v) in args.iter().enumerate() {
                        sinks.push((i, k, v.clone()));
                    }
                    rec.insert(i, args);
                }
                "memory.grow" => {
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    rec.insert(i, vec![a]);
                    st.push(V::leaf(("memory", i), Prod::Instr(i), None));
                }
                "atomic.fence" => {
                    // A fence orders memory with other agents, so a store
                    // before it no longer stands for a load after it.
                    store = None;
                }
                "table.get" => {
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    let mut r = V::leaf(("table", i), Prod::Instr(i), None);
                    r.b.extend(a.b.iter().copied());
                    rec.insert(i, vec![a]);
                    st.push(r);
                }
                "table.size" => st.push(V::leaf(("table", i), Prod::Instr(i), None)),
                "table.set" => {
                    let v = st.pop().unwrap();
                    let a = st.pop().unwrap();
                    sinks.push((i, 0, a.clone()));
                    sinks.push((i, 1, v.clone()));
                    rec.insert(i, vec![a, v]);
                }
                "call" | "call_indirect" | "call_ref" | "return_call" | "return_call_indirect" => {
                    let (pops, pushes) = match (o, instrs[i].as_str()) {
                        ("call", "call 2") => (2, 2),
                        ("call", _) => (1, 1),
                        ("call_indirect", _) | ("call_ref", _) => (2, 1),
                        ("return_call", _) => (1, 0),
                        _ => (2, 0),
                    };
                    let args = st.split_off(st.len() - pops);
                    for (k, v) in args.iter().enumerate() {
                        sinks.push((i, k, v.clone()));
                    }
                    rec.insert(i, args);
                    for _ in 0..pushes {
                        st.push(V::leaf(("call", i), Prod::Instr(i), None));
                    }
                    if pushes == 0 {
                        reach = false;
                        let height = frames.last().unwrap().height;
                        st.truncate(height);
                    }
                }
                "throw" | "throw_ref" => {
                    let pops = match instrs[i].as_str() {
                        "throw 1" => 2,
                        _ => 1,
                    };
                    let args = st.split_off(st.len() - pops);
                    for (k, v) in args.iter().enumerate() {
                        sinks.push((i, k, v.clone()));
                    }
                    rec.insert(i, args);
                    reach = false;
                    let height = frames.last().unwrap().height;
                    st.truncate(height);
                }
                "block" | "loop" | "if" | "try_table" => {
                    let params = group_count(&instrs[i], "(param");
                    let results = group_count(&instrs[i], "(result");
                    if o == "if" && reach {
                        let c = st.pop().unwrap();
                        rec.insert(i, vec![c.clone()]);
                        sinks.push((i, 0, c));
                    }
                    let height = st
                        .len()
                        .saturating_sub(params)
                        .max(frames.last().unwrap().height);
                    let param_values = if reach {
                        st[height..].to_vec()
                    } else {
                        Vec::new()
                    };
                    let catches = if o == "try_table" {
                        catches_of(&instrs[i])
                    } else {
                        Vec::new()
                    };
                    let is_try = o == "try_table";
                    frames.push(Frame {
                        kind: match o {
                            "block" => "block",
                            "loop" => "loop",
                            "if" => "if",
                            _ => "try_table",
                        },
                        params,
                        results,
                        height,
                        entry: locals.clone(),
                        param_values,
                        incoming: Vec::new(),
                        reachable_at_entry: reach,
                        index: i,
                        then: None,
                        catches,
                        writes: if is_try && reach {
                            vec![Vec::new(); NLOC]
                        } else {
                            Vec::new()
                        },
                    });
                    if o == "loop" && reach {
                        let previous = back.get(&i).cloned();
                        for slot in 0..params {
                            let mut values = vec![st[height + slot].clone()];
                            if let Some((pp, _)) = &previous {
                                values.push(pp[slot].clone());
                            }
                            st[height + slot] = join(&values, Prod::LoopPhi(i, 1000 + slot))
                                .rebased(Prod::LoopPhi(i, 1000 + slot));
                        }
                        for &n in writes.get(&i).into_iter().flatten() {
                            let mut values = vec![locals[n].clone()];
                            if let Some((_, pl)) = &previous {
                                values.push(pl[n].clone());
                            }
                            let v = join(&values, Prod::LoopPhi(i, n)).rebased(Prod::LoopPhi(i, n));
                            note_write(&mut frames, n, &v);
                            locals[n] = v;
                        }
                    }
                }
                "else" => {
                    let frame = frames.last_mut().unwrap();
                    if reach {
                        frame.then = Some((top(&st, frame.results), locals.clone()));
                    }
                    st.truncate(frame.height);
                    st.extend(frame.param_values.iter().cloned());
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
                    if frame.kind == "try_table" && frame.reachable_at_entry {
                        let catch_locals: Vec<V> = (0..NLOC)
                            .map(|n| {
                                if frame.writes[n].is_empty() {
                                    frame.entry[n].clone()
                                } else {
                                    let mut values = vec![frame.entry[n].clone()];
                                    values.extend(frame.writes[n].iter().cloned());
                                    join(&values, Prod::Phi(frame.index, 2000 + n))
                                }
                            })
                            .collect();
                        let outer = frames.len() - 1;
                        for (label, count) in frame.catches.clone() {
                            let at = outer - 1 - label;
                            let values: Vec<V> = (0..count)
                                .map(|k| {
                                    V::leaf(("exc", frame.index), Prod::Exc(frame.index, k), None)
                                })
                                .collect();
                            deliver(
                                &mut frames,
                                at,
                                frame.index,
                                values,
                                catch_locals.clone(),
                                &mut sinks,
                                &mut back,
                                &mut changed,
                            );
                        }
                    }
                    frames.pop();
                    if frame.kind == "loop" {
                        if reach {
                            let values = top(&st, frame.results);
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
                        incoming.push((top(&st, frame.results), locals.clone()));
                    }
                    if frame.kind == "if" && frame.reachable_at_entry {
                        incoming.push((frame.param_values.clone(), frame.entry.clone()));
                    }
                    st.truncate(frame.height);
                    if incoming.is_empty() {
                        reach = false;
                        locals = frame.entry.clone();
                        continue;
                    }
                    reach = true;
                    let mut values = Vec::new();
                    for slot in 0..frame.results {
                        let column: Vec<V> = incoming
                            .iter()
                            .map(|(values, _)| values[slot].clone())
                            .collect();
                        values.push(join(&column, Prod::Phi(i, 1000 + slot)));
                    }
                    st.extend(values.iter().cloned());
                    if !values.is_empty() {
                        rec.insert(i, values);
                    }
                    let merged: Vec<V> = (0..NLOC)
                        .map(|n| {
                            let column: Vec<V> = incoming
                                .iter()
                                .map(|(_, locals)| locals[n].clone())
                                .collect();
                            join(&column, Prod::Phi(i, n))
                        })
                        .collect();
                    for n in 0..NLOC {
                        if merged[n].prod != locals[n].prod
                            || merged[n].b != locals[n].b
                            || merged[n].f != locals[n].f
                        {
                            note_write(&mut frames, n, &merged[n]);
                        }
                    }
                    locals = merged;
                }
                "br" => {
                    let depth = arg(i);
                    let at = frames.len() - 1 - depth;
                    let values = top(&st, frames[at].label_arity());
                    rec.insert(i, values.clone());
                    deliver(
                        &mut frames,
                        at,
                        i,
                        values,
                        locals.clone(),
                        &mut sinks,
                        &mut back,
                        &mut changed,
                    );
                    reach = false;
                    let height = frames.last().unwrap().height;
                    st.truncate(height);
                }
                "br_if" => {
                    let depth = arg(i);
                    let at = frames.len() - 1 - depth;
                    let c = st.pop().unwrap();
                    let values = top(&st, frames[at].label_arity());
                    let mut inputs = values.clone();
                    inputs.push(c.clone());
                    sinks.push((i, values.len(), c));
                    rec.insert(i, inputs);
                    deliver(
                        &mut frames,
                        at,
                        i,
                        values,
                        locals.clone(),
                        &mut sinks,
                        &mut back,
                        &mut changed,
                    );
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
                    let at = frames.len() - 1 - *targets.last().unwrap();
                    let values = top(&st, frames[at].label_arity());
                    let mut inputs = values.clone();
                    inputs.push(c.clone());
                    sinks.push((i, values.len(), c));
                    rec.insert(i, inputs);
                    for depth in distinct {
                        let at = frames.len() - 1 - depth;
                        deliver(
                            &mut frames,
                            at,
                            i,
                            values.clone(),
                            locals.clone(),
                            &mut sinks,
                            &mut back,
                            &mut changed,
                        );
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
