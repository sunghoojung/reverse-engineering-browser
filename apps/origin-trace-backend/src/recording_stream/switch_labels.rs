//! Which comparisons of a JavaScript function are the labels of one `switch`.
//!
//! V8 writes a `switch` without a jump table this way. A register keeps the
//! value. The labels follow each other: V8 works one out, compares it with the
//! register and jumps forward when they are equal. Behind the last stands a jump
//! that has no position in the source, to `default` or past the `switch`. The
//! code of the cases comes after it, in the order of the labels. When enough of
//! the first labels are integers there is a jump table, and the labels it does
//! not hold follow it in the same way.
//!
//! So all that stands between two of these comparisons works out a label,
//! whatever it does and whichever statement begins in it: `case (n++, f(n)):`
//! begins one. Nothing but the shape is looked at here. Whether control goes from
//! one label to the next only is for [`super::dispatch_tree`] to find.
use super::{
    dispatch_tree::{STRICTLY, written},
    js_code::{BytecodeTable, JClass, JsCode, Use},
};
use std::collections::{BTreeMap, HashMap};

/// The labels of what may be a `switch`, as far as they were read.
struct Chain {
    /// The jump of the last label, or the jump table.
    last: u32,
    /// Where the last label goes, or 0 behind the table.
    to: u32,
    /// The least ordinal that one of them goes to.
    least: u32,
    labels: Vec<(u32, u32)>,
}

impl Chain {
    fn new(last: u32, to: u32, least: u32) -> Self {
        Chain {
            last,
            to,
            least,
            labels: Vec::new(),
        }
    }
}

/// Per jump of a label that another label or a jump table stands before, where
/// its own code begins. The bytecode before that place is the jump of the other
/// label, or the table.
pub fn labels(code: &JsCode, table: &BytecodeTable) -> BTreeMap<u32, u32> {
    let name = |at: u32| table.name(code.insns[at as usize].opcode);
    let mut chains: Vec<Chain> = Vec::new();
    // The chain whose value a register holds.
    let mut held: HashMap<i64, usize> = HashMap::new();
    for (at, insn) in (0..).zip(&code.insns) {
        let (chain, registers) = match insn.class {
            JClass::JumpIf if insn.a > at && name(at).starts_with("JumpIfTrue") => {
                let registers = compared(code, table, at);
                let chain = registers.first().and_then(|r| held.get(r));
                let chain = chain.map(|c| &mut chains[*c]);
                if let Some(chain) = chain.filter(|c| c.least > at && c.to <= insn.a) {
                    chain.labels.push((at, chain.last + 1));
                    (chain.last, chain.to) = (at, insn.a);
                    chain.least = chain.least.min(insn.a);
                    continue;
                }
                (Chain::new(at, insn.a, insn.a), registers)
            }
            // V8 asks whether the value is an integer right before the table.
            JClass::Switch => {
                let mut before = (0..at).rev();
                let asks = before.find(|o| code.insns[*o as usize].class != JClass::Plain);
                let targets = (0..insn.b).filter_map(|i| code.switch_target(at, i).ok());
                // A number the table leaves out goes on behind it.
                let least = targets.filter(|to| *to > at + 1).min();
                match (asks, least) {
                    (Some(asks), Some(least)) if code.insns[asks as usize].a == at + 1 => {
                        (Chain::new(at, 0, least), compared(code, table, asks))
                    }
                    _ => continue,
                }
            }
            JClass::Plain => {
                for register in written(code, table, at) {
                    held.remove(&register);
                }
                if let ("Mov", [Use::Reg(from), Use::RegOut(to)]) =
                    (name(at), code.uses(at, table).as_slice())
                    && let Some(chain) = held.get(from).copied()
                {
                    held.insert(*to, chain);
                }
                continue;
            }
            _ => continue,
        };
        held.extend(registers.into_iter().map(|r| (r, chains.len())));
        chains.push(chain);
    }
    let placed = |offset: u32| {
        let position = code.position_at(offset);
        position.is_some_and(|position| position.offset == offset)
    };
    chains.retain(|chain| {
        let own = code.insns.get(chain.last as usize + 1);
        !chain.labels.is_empty()
            && chain.last + 1 < chain.least
            && own.is_some_and(|jump| jump.class == JClass::Jump && !placed(jump.offset))
    });
    chains.into_iter().flat_map(|chain| chain.labels).collect()
}

/// The registers that hold what the accumulator is compared with by the `===`
/// that the jump at `at` decides on. V8 may copy the register in between.
fn compared(code: &JsCode, table: &BytecodeTable, at: u32) -> Vec<i64> {
    let mut copies = Vec::new();
    for before in (0..at).rev() {
        let name = table.name(code.insns[before as usize].opcode);
        match (name, code.uses(before, table).as_slice()) {
            ("Mov", [Use::Reg(from), Use::RegOut(to)]) => copies.push((*from, *to)),
            (STRICTLY, [Use::Reg(register), ..]) => {
                let mut registers = vec![*register];
                for (from, to) in copies.iter().rev() {
                    if registers.contains(from) {
                        registers.push(*to);
                    }
                }
                return registers;
            }
            _ => break,
        }
    }
    Vec::new()
}
