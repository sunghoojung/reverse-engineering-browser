//! The reference's value model: a value's backward leaves and forward
//! carriers, how a producer renames or rebases them, and the joins.
use std::collections::BTreeSet;

pub(super) type Leaf = (&'static str, usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Prod {
    Instr(usize),
    Param(usize),
    Init(usize),
    LoopPhi(usize, usize),
    Phi(usize, usize),
    Exc(usize, usize),
}

/// The base of an address key: a constant, or the producer a `local.get`,
/// `local.tee` or add of a constant reads through to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Base {
    Abs,
    Prod(Prod),
}

/// An address key: base and 32-bit displacement, as wasm_def_use keys cells.
pub(super) type Key = (Base, u32);

#[derive(Clone, Debug)]
pub(super) struct V {
    pub(super) b: BTreeSet<Leaf>,
    pub(super) f: BTreeSet<Leaf>,
    pub(super) prod: Prod,
    pub(super) cval: Option<i64>,
    pub(super) key: Key,
}

impl V {
    pub(super) fn leaf(leaf: Leaf, prod: Prod, cval: Option<i64>) -> Self {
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
    pub(super) fn renamed(&self, prod: Prod) -> Self {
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
    pub(super) fn rebased(&self, prod: Prod) -> Self {
        Self {
            key: (Base::Prod(prod), 0),
            ..self.renamed(prod)
        }
    }
}

pub(super) fn join(values: &[V], ident: Prod) -> V {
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

pub(super) fn op_join(values: &[V], i: usize) -> V {
    let mut v = join(values, Prod::Instr(i));
    v.prod = Prod::Instr(i);
    v.cval = None;
    v.key = (Base::Prod(Prod::Instr(i)), 0);
    v
}

/// `i32.add` of a constant moves the other operand's address key.
pub(super) fn add_join(values: &[V], i: usize) -> V {
    let mut v = op_join(values, i);
    if let [a, b] = values {
        v.key = match (a.cval, b.cval) {
            (_, Some(c)) => (a.key.0, a.key.1.wrapping_add(c as u32)),
            (Some(c), None) => (b.key.0, b.key.1.wrapping_add(c as u32)),
            (None, None) => v.key,
        };
    }
    v
}
