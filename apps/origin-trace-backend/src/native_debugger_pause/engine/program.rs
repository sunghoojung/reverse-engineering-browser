//! The fixed program the fixture document runs, `FIXTURE_SOURCE` as
//! instructions, and the values and frames it runs on.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Val {
    Undefined,
    Int(i64),
    Str(String),
    Arr(Vec<i64>),
    /// A string as it is shown, with how many lone surrogates it shows as
    /// U+FFFD.
    Torn(&'static str, u32),
    /// A `Map` of names to numbers, whose entries are an internal slot.
    Map(Vec<(&'static str, i64)>),
    /// A variable V8 cannot read here. It is not `undefined`.
    Unavailable,
}

impl Val {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Int(_) => "number",
            Self::Str(_) | Self::Torn(..) => "string",
            Self::Arr(_) | Self::Map(_) => "object",
            Self::Unavailable => "unavailable",
        }
    }
    pub(super) fn text(&self) -> String {
        match self {
            Self::Undefined => "undefined".into(),
            Self::Int(value) => value.to_string(),
            Self::Str(value) => format!("\"{value}\""),
            Self::Torn(value, _) => format!("\"{value}\""),
            Self::Map(entries) => format!("Map({})", entries.len()),
            Self::Unavailable => "(not available)".into(),
            Self::Arr(values) => {
                let inner: Vec<String> = values.iter().take(8).map(i64::to_string).collect();
                let more = if values.len() > 8 { ", ..." } else { "" };
                format!("Array({}) [{}{more}]", values.len(), inner.join(", "))
            }
        }
    }
    pub(super) fn truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Unavailable => false,
            Self::Int(value) => *value != 0,
            Self::Str(value) => !value.is_empty(),
            Self::Torn(value, _) => !value.is_empty(),
            Self::Arr(_) | Self::Map(_) => true,
        }
    }
}

pub(super) enum Inst {
    /// `name = <expr>` at this line.
    Set {
        line: u32,
        name: &'static str,
        expr: &'static str,
    },
    /// Resets the hidden cursor of a `for of` loop.
    IterInit {
        line: u32,
        cursor: &'static str,
    },
    /// Binds the next element or jumps past the loop.
    IterNext {
        line: u32,
        cursor: &'static str,
        list: &'static str,
        var: &'static str,
        exit: usize,
    },
    Jump {
        target: usize,
    },
    Call {
        line: u32,
        function: usize,
        args: &'static [&'static str],
        result: &'static str,
    },
    Return {
        line: u32,
        expr: &'static str,
    },
}

impl Inst {
    pub(super) fn line(&self) -> u32 {
        match self {
            Self::Set { line, .. }
            | Self::IterInit { line, .. }
            | Self::IterNext { line, .. }
            | Self::Call { line, .. }
            | Self::Return { line, .. } => *line,
            // A loop's back edge is not a statement boundary of its own.
            Self::Jump { .. } => 0,
        }
    }
}

pub(super) struct Function {
    pub(super) name: &'static str,
    pub(super) params: &'static [&'static str],
    pub(super) code: &'static [Inst],
}

const ADD: usize = 0;
pub(super) const COLLECT: usize = 1;
pub(super) const MAIN: usize = 2;

pub(super) static PROGRAM: [Function; 3] = [
    Function {
        name: "add",
        params: &["a", "b"],
        code: &[Inst::Return {
            line: 2,
            expr: "a + b",
        }],
    },
    Function {
        name: "collect",
        params: &["items"],
        code: &[
            Inst::Set {
                line: 5,
                name: "total",
                expr: "0",
            },
            Inst::IterInit {
                line: 6,
                cursor: "#cursor",
            },
            Inst::IterNext {
                line: 6,
                cursor: "#cursor",
                list: "items",
                var: "item",
                exit: 5,
            },
            Inst::Call {
                line: 7,
                function: ADD,
                args: &["total", "item"],
                result: "total",
            },
            Inst::Jump { target: 2 },
            Inst::Return {
                line: 9,
                expr: "total",
            },
        ],
    },
    Function {
        name: "(anonymous)",
        params: &[],
        code: &[
            Inst::Call {
                line: 11,
                function: COLLECT,
                args: &["items"],
                result: "result",
            },
            Inst::Return {
                line: 11,
                expr: "result",
            },
        ],
    },
];

pub(super) struct StackFrame {
    pub(super) function: usize,
    pub(super) pc: usize,
    pub(super) env: BTreeMap<String, Val>,
}
