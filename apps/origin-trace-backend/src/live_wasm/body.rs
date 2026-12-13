//! Function bodies in the peer's closed operator set: decoding operators into
//! instructions, matching block ends, the real `br_table` opcode offset, and
//! the control-stack steps the interpreter takes on a branch.
use super::{
    MAX_OPERATORS, NumType, Status, Val,
    engine::{Func, Inst, Recorded},
    numeric,
};
use wasmparser::{BlockType, Operator};

pub(super) fn pop(stack: &mut Vec<Val>, ty: NumType) -> Option<Val> {
    let value = stack.pop()?;
    (value.ty() == ty).then_some(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CtrlKind {
    Func,
    Block,
    Loop,
}

pub(super) struct Ctrl {
    pub(super) kind: CtrlKind,
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) height: usize,
    /// Values a branch to this label produces, in stack order. Loop labels are
    /// empty because the accepted block types have no parameters.
    pub(super) label: Vec<NumType>,
}

pub(super) fn branch(
    depth: u32,
    ctrl: &mut Vec<Ctrl>,
    stack: &mut Vec<Val>,
    ip: &mut usize,
) -> bool {
    let depth = depth as usize;
    if depth >= ctrl.len() {
        return false;
    }
    let index = ctrl.len() - 1 - depth;
    let target_kind = ctrl[index].kind;
    let target_end = ctrl[index].end;
    let target_start = ctrl[index].start;
    let height = ctrl[index].height;
    let label = ctrl[index].label.clone();
    let mut produced = Vec::with_capacity(label.len());
    for ty in label.iter().rev() {
        let Some(value) = pop(stack, *ty) else {
            return false;
        };
        produced.push(value);
    }
    produced.reverse();
    if stack.len() < height {
        return false;
    }
    stack.truncate(height);
    stack.extend(produced);
    if target_kind == CtrlKind::Loop {
        ctrl.truncate(index + 1);
        *ip = target_start + 1;
    } else {
        ctrl.truncate(index + 1);
        *ip = target_end;
    }
    true
}

pub(super) enum Run {
    Values(Vec<Val>, Recorded),
    Status(Status, Recorded),
}

pub(super) fn signature(
    signatures: &[(Vec<NumType>, Vec<NumType>, bool)],
    index: u32,
) -> std::result::Result<(Vec<NumType>, Vec<NumType>, bool), String> {
    signatures
        .get(index as usize)
        .cloned()
        .ok_or_else(|| "function type index is out of range".into())
}

pub(super) fn parse_body(
    func: &mut Func,
    body: &wasmparser::FunctionBody<'_>,
    module: &[u8],
) -> std::result::Result<(), String> {
    let mut reader = body
        .get_locals_reader()
        .map_err(|error| error.to_string())?;
    for _ in 0..reader.get_count() {
        let (count, ty) = reader.read().map_err(|error| error.to_string())?;
        let Some(ty) = numeric(ty) else {
            func.executable = false;
            return Ok(());
        };
        if func.locals.len() + count as usize > 256 {
            func.executable = false;
            return Ok(());
        }
        func.locals.extend(std::iter::repeat_n(ty, count as usize));
    }
    let operators = body
        .get_operators_reader()
        .map_err(|error| error.to_string())?;
    for op in operators.into_iter_with_offsets() {
        let (op, offset) = op.map_err(|error| error.to_string())?;
        if func.ops.len() >= MAX_OPERATORS {
            func.executable = false;
            func.ops.clear();
            return Ok(());
        }
        let Some(inst) = decode_operator(op, offset) else {
            func.executable = false;
            func.ops.clear();
            return Ok(());
        };
        func.ops.push(inst);
    }
    let mut stack = Vec::new();
    func.block_end = vec![None; func.ops.len()];
    for (ip, inst) in func.ops.iter().enumerate() {
        match inst {
            Inst::Block(_) | Inst::Loop(_) => stack.push(ip),
            Inst::End => {
                if let Some(start) = stack.pop() {
                    func.block_end[start] = Some(ip);
                } else if ip + 1 != func.ops.len() {
                    func.executable = false;
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        func.executable = false;
        return Ok(());
    }
    // A dispatch sample is the physical br_table. The opcode byte and the arm
    // count immediate have to match the decoded instruction before entry.
    for op in &func.ops {
        let Inst::BrTable { labels, offset, .. } = op else {
            continue;
        };
        let Some(count) = declared_br_table_arms(module, *offset) else {
            func.executable = false;
            func.ops.clear();
            return Ok(());
        };
        if usize::try_from(count).ok() != Some(labels.len()) {
            func.executable = false;
            func.ops.clear();
            return Ok(());
        }
    }
    Ok(())
}

/// Arm count immediate of a `br_table`, matching native dispatch admission.
/// The byte at `offset` must be the opcode `0x0e`, and it must sit past the
/// 8-byte module header. The count does not include the default label.
fn declared_br_table_arms(module: &[u8], offset: u32) -> Option<u32> {
    let mut cursor = usize::try_from(offset).ok()?;
    if cursor < 8 || module.get(cursor).copied() != Some(0x0e) {
        return None;
    }
    cursor += 1;
    let mut count = 0u32;
    for i in 0..5 {
        let byte = *module.get(cursor)?;
        cursor += 1;
        if i == 4 && byte & 0xf0 != 0 {
            return None;
        }
        count |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some(count);
        }
    }
    None
}

fn decode_operator(op: Operator<'_>, offset: usize) -> Option<Inst> {
    let offset = u32::try_from(offset).ok()?;
    Some(match op {
        Operator::LocalGet { local_index } => Inst::LocalGet(local_index),
        Operator::I32Const { value } => Inst::I32Const(value as u32),
        Operator::I64Const { value } => Inst::I64Const(value as u64),
        Operator::I32Add => Inst::I32Add,
        Operator::I64Add => Inst::I64Add,
        Operator::Unreachable => Inst::Unreachable,
        Operator::Block { blockty } => Inst::Block(block_result(blockty)?),
        Operator::Loop { blockty } => Inst::Loop(block_result(blockty)?),
        Operator::End => Inst::End,
        Operator::Br { relative_depth } => Inst::Br(relative_depth),
        Operator::BrTable { targets } => {
            let labels = targets
                .targets()
                .collect::<std::result::Result<Vec<_>, _>>()
                .ok()?;
            if labels.len() > 256 {
                return None;
            }
            Inst::BrTable {
                labels,
                default: targets.default(),
                offset,
            }
        }
        _ => return None,
    })
}

fn block_result(ty: BlockType) -> Option<Option<NumType>> {
    match ty {
        BlockType::Empty => Some(None),
        BlockType::Type(ty) => Some(Some(numeric(ty)?)),
        // A function-typed block can carry parameters. This peer does not.
        BlockType::FuncType(_) => None,
    }
}
