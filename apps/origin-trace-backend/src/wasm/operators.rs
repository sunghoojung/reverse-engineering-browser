//! Operator spellings shared by every Wasm view: the dotted mnemonic, looked
//! up once per operator, and an instruction's text with its named immediates.
use std::{collections::HashMap, fmt::Write as _, sync::OnceLock};
use wasmparser::Operator;

macro_rules! operator_names {
    ($(@$proposal:ident $op:ident $({ $($field:ident: $ty:ty),* })? => $visit:ident ($($ann:tt)*))*) => {
        pub(crate) fn operator_name(op: &Operator<'_>) -> &'static str {
            match op { $(Operator::$op $( { $($field: _),* } )? => stringify!($visit),)* _ => "visit_unknown" }
        }
        const OPERATOR_NAMES: &[&str] = &[$(stringify!($visit)),*];
    };
}
wasmparser::for_each_operator!(operator_names);

/// The dotted mnemonic for an operator. The linear listing and the block graph
/// share one spelling so a row can be matched between the two views.
pub(crate) fn mnemonic(op: &Operator<'_>) -> String {
    spelled(op).to_owned()
}

/// Each operator's mnemonic, spelled once: a listing of millions of rows
/// looks it up instead of rebuilding it per instruction.
fn spelled(op: &Operator<'_>) -> &'static str {
    static SPELLED: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    let name = operator_name(op);
    SPELLED
        .get_or_init(|| {
            OPERATOR_NAMES
                .iter()
                .map(|name| (*name, spell(name)))
                .collect()
        })
        .get(name)
        .map_or("unknown", String::as_str)
}

fn spell(name: &str) -> String {
    let name = name.trim_start_matches("visit_");
    let mut mnemonic = if let Some((prefix, suffix)) = name.split_once('_') {
        if [
            "i32", "i64", "f32", "f64", "v128", "i8x16", "i16x8", "i32x4", "i64x2", "f32x4",
            "f64x2", "local", "global", "memory", "table", "ref", "struct", "array",
        ]
        .contains(&prefix)
        {
            format!("{prefix}.{suffix}")
        } else {
            name.into()
        }
    } else {
        name.into()
    };
    mnemonic = mnemonic.replace(".atomic_", ".atomic.");
    if mnemonic.contains(".atomic.rmw")
        && let Some(index) = mnemonic.find('_')
    {
        mnemonic.replace_range(index..index + 1, ".");
    }
    mnemonic
}

/// An instruction's mnemonic and named immediates. A branch table lists every
/// target, however many it has.
pub(crate) fn instruction(op: &Operator<'_>) -> String {
    let mnemonic = spelled(op);
    if let Operator::BrTable { targets } = op {
        let labels = targets
            .targets()
            .map(|t| {
                t.map(|v| v.to_string())
                    .unwrap_or_else(|_| "invalid".into())
            })
            .collect::<Vec<_>>();
        return format!(
            "{mnemonic} [{}] default={}",
            labels.join(", "),
            targets.default()
        );
    }
    // The immediates are the parser's Debug fields after its variant name,
    // written once into the row's own string.
    let mut text = String::with_capacity(mnemonic.len() + 32);
    text.push_str(mnemonic);
    let start = text.len();
    let _ = write!(text, "{op:?}");
    match text[start..].find(" { ") {
        Some(index) => text.replace_range(start..start + index, ""),
        None => text.truncate(start),
    }
    text
}
