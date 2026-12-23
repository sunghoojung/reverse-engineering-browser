//! Which text of the source the code at a place belongs to.
//!
//! V8 keeps a source position for some bytecodes and none for the others. The
//! bytecodes it writes itself have none, and one of them is where every
//! `switch` goes when no case takes the value: a lone jump to the body of
//! `default`, or past the switch when there is none. It stands right before the
//! first case's body, so the nearest position in either direction is a
//! neighbour's: the switch's own or the first case's. The position of a place is
//! found by going on as the code does instead. A place whose own code does
//! something and has no position, as the `5` of `x === 1 ? 5 : 6`, has none.
use super::js_code::{BytecodeTable, JClass, JsCode};

/// `SourcePosition::flags` of a position that begins a statement.
const STATEMENT: u32 = 1;

/// What a reader is told in place of a position.
pub const NO_POSITION: &str = "V8 keeps no source position for the code at this place";

/// What a bytecode does with the accumulator it finds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Accumulator {
    /// Leaves it alone.
    Keeps,
    /// Puts another value there without a look at it.
    Replaces,
    /// Reads it, or may: a bytecode this module has no name for.
    Reads,
}

fn accumulator(name: &str, class: JClass) -> Accumulator {
    const KEEPS: [&str; 5] = [
        "Mov",
        "PopContext",
        "IncBlockCounter",
        "ForInStep",
        "Debugger",
    ];
    const REPLACES: [&str; 14] = [
        "CreateBlockContext",
        "CreateCatchContext",
        "CreateFunctionContext",
        "CreateEvalContext",
        "CreateClosure",
        "CreateArrayLiteral",
        "CreateEmptyArrayLiteral",
        "CreateObjectLiteral",
        "CreateEmptyObjectLiteral",
        "CreateRegExpLiteral",
        "CallRuntime",
        "InvokeIntrinsic",
        "GetIterator",
        "GetNamedProperty",
    ];
    if matches!(
        class,
        JClass::Jump | JClass::JumpLoop | JClass::TraceEnter
    ) || KEEPS.contains(&name)
    {
        Accumulator::Keeps
    } else if name.starts_with("Lda") || REPLACES.contains(&name) {
        Accumulator::Replaces
    } else {
        Accumulator::Reads
    }
}

/// The ordinals a branch goes to, past the bytecode after it: code there is not
/// only what the bytecode before it goes on with. The jump back of a loop is
/// left out, because the loop is entered from above.
pub fn joins(code: &JsCode) -> Vec<bool> {
    let mut joins = vec![false; code.insns.len()];
    let mut mark = |to: u32| {
        if let Some(join) = joins.get_mut(to as usize) {
            *join = true;
        }
    };
    for (at, insn) in code.insns.iter().enumerate() {
        match insn.class {
            JClass::Jump | JClass::JumpIf => mark(insn.a),
            JClass::Switch => (0..insn.b)
                .filter_map(|index| code.switch_target(at as u32, index).ok())
                .for_each(&mut mark),
            _ => {}
        }
    }
    joins
}

/// The source position of the code control goes on with at `ordinal`, or
/// `None` when the bytecode does not say it. `joins` is the function's own.
pub fn source_position(
    code: &JsCode,
    table: &BytecodeTable,
    joins: &[bool],
    ordinal: u32,
) -> Option<u32> {
    let mut at = ordinal as usize;
    // Where the code that runs without a branch to or from it began.
    let mut start = at;
    // It has done something that no position stands for.
    let mut worked = false;
    // The accumulator still holds what the code before `start` left there.
    // Code that reads it is in the middle of an expression.
    let mut carried = true;
    loop {
        let insn = code.insns.get(at)?;
        if joins[at] && at != start {
            // Other code comes here too, so what follows is not only this one's.
            if worked {
                return None;
            }
            (start, carried) = (at, true);
        }
        let name = table.name(insn.opcode);
        let does = accumulator(name, insn.class);
        if at != ordinal as usize && carried && does == Accumulator::Reads {
            return None;
        }
        let next = code.positions.partition_point(|p| p.offset < insn.offset);
        if let Some(own) = code.positions.get(next).filter(|p| p.offset == insn.offset) {
            // Behind a join only a statement, or the loop that goes round, is
            // where this place goes on: any other position belongs to an
            // expression that began before.
            let begins = own.flags & STATEMENT != 0 || insn.class == JClass::JumpLoop;
            return (start == ordinal as usize || begins).then_some(own.position);
        }
        match does {
            Accumulator::Reads if carried => return None,
            Accumulator::Reads | Accumulator::Keeps => {}
            Accumulator::Replaces => carried = false,
        }
        match insn.class {
            JClass::Plain | JClass::TraceEnter => {
                // V8 loads a register again before a jump of its own, and
                // leaves a block's context behind.
                worked |= !["Ldar", "PopContext", "IncBlockCounter"].contains(&name);
                at += 1;
            }
            JClass::Jump if insn.a as usize > at && !worked => {
                at = insn.a as usize;
                (start, carried) = (at, true);
            }
            _ => return None,
        }
    }
}
