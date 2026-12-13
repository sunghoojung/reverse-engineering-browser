//! One body's fingerprints: the opcode class of each instruction, the
//! normalized hash that survives renumbering and relocation, the static data
//! addresses it reads, and the coarse structural fingerprint.
use super::{
    Budget, CHECK_EVERY, FINGERPRINTING, MAX_BODY_BYTES, MAX_LOCALS, MIN_ADDRESS, NONE, Shape, bad,
    first8, fnv,
};
use crate::{
    error::{Error, Result},
    wasm,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use wasmparser::{BlockType, FunctionBody, MemArg, Operator, ValType};

macro_rules! memarg_field {
    (memarg, $value:ident) => {
        return Some(*$value)
    };
    ($other:ident, $value:ident) => {};
}
macro_rules! memarg_of {
    ($(@$proposal:ident $op:ident $({ $($field:ident: $ty:ty),* })? => $visit:ident ($($ann:tt)*))*) => {
        /// The memory immediate of any load, store or atomic access.
        #[allow(unused_variables, unreachable_code)]
        fn memarg_of(op: &Operator<'_>) -> Option<MemArg> {
            match op {
                $(Operator::$op $( { $($field),* } )? => { $($( memarg_field!($field, $field); )*)? None })*
                _ => None,
            }
        }
    };
}
wasmparser::for_each_operator!(memarg_of);

/// Spellings that make a mnemonic a comparison: as its end (`i32_eq`) or
/// followed by a signedness suffix (`i32_lt_s`).
const COMPARE_ENDS: [&str; 7] = ["eqz", "_eq", "_ne", "_lt", "_gt", "_le", "_ge"];
const COMPARE_INFIXES: [&str; 7] = ["eqz_", "_eq_", "_ne_", "_lt_", "_gt_", "_le_", "_ge_"];
const CONVERSIONS: [&str; 7] = [
    "convert",
    "trunc",
    "extend",
    "wrap",
    "demote",
    "promote",
    "reinterpret",
];
const SIMD_PREFIXES: [&str; 7] = ["v128", "i8x16", "i16x8", "i32x4", "i64x2", "f32x4", "f64x2"];

/// The histogram class of one operator (see `CATEGORIES`). It allocates
/// nothing: it runs once per instruction.
pub(super) fn category(op: &Operator<'_>, name: &str) -> usize {
    match op {
        Operator::Block { .. }
        | Operator::Loop { .. }
        | Operator::If { .. }
        | Operator::Else
        | Operator::End
        | Operator::Try { .. }
        | Operator::TryTable { .. }
        | Operator::Catch { .. }
        | Operator::CatchAll
        | Operator::Delegate { .. } => 0,
        Operator::Br { .. }
        | Operator::BrIf { .. }
        | Operator::BrTable { .. }
        | Operator::Return
        | Operator::Throw { .. }
        | Operator::ThrowRef
        | Operator::Rethrow { .. } => 1,
        Operator::Call { .. }
        | Operator::ReturnCall { .. }
        | Operator::CallRef { .. }
        | Operator::ReturnCallRef { .. } => 2,
        Operator::CallIndirect { .. } | Operator::ReturnCallIndirect { .. } => 3,
        Operator::LocalGet { .. } | Operator::LocalSet { .. } | Operator::LocalTee { .. } => 4,
        Operator::GlobalGet { .. } | Operator::GlobalSet { .. } => 5,
        Operator::I32Const { .. }
        | Operator::I64Const { .. }
        | Operator::F32Const { .. }
        | Operator::F64Const { .. } => 8,
        Operator::Drop
        | Operator::Select
        | Operator::TypedSelect { .. }
        | Operator::Nop
        | Operator::Unreachable => 16,
        _ => {
            let name = name.trim_start_matches("visit_");
            if name.contains("atomic") {
                14
            } else if SIMD_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
                13
            } else if name.contains("load") {
                6
            } else if name.contains("store") {
                7
            } else if name.starts_with("br_on") {
                1
            } else if CONVERSIONS.iter().any(|part| name.contains(part)) {
                12
            } else if COMPARE_ENDS.iter().any(|end| name.ends_with(end))
                || COMPARE_INFIXES.iter().any(|infix| name.contains(infix))
            {
                11
            } else if name.starts_with("i32") || name.starts_with("i64") {
                9
            } else if name.starts_with("f32") || name.starts_with("f64") {
                10
            } else {
                15
            }
        }
    }
}

pub(super) struct Context<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) func_types: &'a [u32],
    pub(super) signatures: &'a [u64],
    pub(super) params: &'a [Vec<ValType>],
    pub(super) globals: &'a [u64],
    pub(super) span: Option<(u64, u64)>,
    /// Active data segments of memory 0 with a constant offset, by start.
    pub(super) segments: &'a [(u64, u64)],
}
impl Context<'_> {
    pub(super) fn signature_of_type(&self, ty: u32) -> u64 {
        self.signatures.get(ty as usize).copied().unwrap_or(0)
    }
    fn signature_of_function(&self, index: u32) -> u64 {
        self.func_types
            .get(index as usize)
            .map_or(0, |ty| self.signature_of_type(*ty))
    }
    fn address(&self, value: u64) -> bool {
        value >= MIN_ADDRESS
            && self
                .span
                .is_some_and(|(low, high)| value >= low && value < high)
    }
    /// The segment ordinal and offset of an address, or the offset from the
    /// span start, marked, when it falls between segments.
    fn located(&self, value: u64) -> (u64, u64) {
        let after = self.segments.partition_point(|(start, _)| *start <= value);
        if after > 0 {
            let (start, end) = self.segments[after - 1];
            if value < end {
                return ((after - 1) as u64, value - start);
            }
        }
        let low = self.span.map_or(0, |(low, _)| low);
        (u64::MAX, value - low)
    }
    fn block(&self, ty: BlockType) -> u64 {
        match ty {
            BlockType::Empty => 0,
            BlockType::Type(value) => fnv(value.to_string().as_bytes()),
            BlockType::FuncType(index) => self.signature_of_type(index),
        }
    }
}

/// Scratch buffers reused across functions so a body costs no allocation per
/// instruction. The id tables are sized to the module's locals and globals
/// and reset only where a body touched them.
#[derive(Default)]
pub(super) struct Scratch {
    local_ids: Vec<u32>,
    local_touched: Vec<u32>,
    local_types: Vec<u64>,
    global_ids: Vec<u32>,
    global_touched: Vec<u32>,
    skeleton: Vec<u8>,
}

fn token(hasher: &mut Sha256, kind: u8, payload: &[u64]) {
    hasher.update([1, kind]);
    for value in payload {
        hasher.update(value.to_le_bytes());
    }
}

pub(super) struct Print {
    pub(super) body: [u8; 16],
    pub(super) pure: bool,
    pub(super) normalized: u64,
    pub(super) addresses: u64,
    pub(super) structure: u64,
    pub(super) shape: Shape,
    pub(super) calls: Vec<u32>,
    pub(super) refs: Vec<u32>,
}

/// Both fingerprints and the call list of one body, or `None` when the budget
/// stopped inside it. The normalized hash takes each instruction's original
/// bytes, except that it rewrites the immediates that only renumber or
/// relocate (see the contract for the exact list).
pub(super) fn fingerprint(
    body: &FunctionBody<'_>,
    ty: u32,
    context: &Context<'_>,
    scratch: &mut Scratch,
    budget: &mut Budget<'_>,
) -> Result<Option<Print>> {
    let range = body.range();
    if range.len() > MAX_BODY_BYTES {
        return Err(Error::protocol(
            "A WASM function body exceeds the 7,654,321 bytes web engines accept",
        ));
    }
    let raw = Sha256::digest(&context.bytes[range.clone()]);
    let mut body_hash = [0u8; 16];
    body_hash.copy_from_slice(&raw[..16]);
    let signature = context.signature_of_type(ty);
    let params = context
        .params
        .get(ty as usize)
        .map_or(&[][..], Vec::as_slice);
    scratch.local_types.clear();
    for param in params {
        scratch.local_types.push(fnv(param.to_string().as_bytes()));
    }
    let mut declared = BTreeMap::<u64, u64>::new();
    let mut locals = body.get_locals_reader().map_err(bad)?;
    for _ in 0..locals.get_count() {
        let (count, value) = locals.read().map_err(bad)?;
        let tag = fnv(value.to_string().as_bytes());
        *declared.entry(tag).or_default() += u64::from(count);
        if scratch.local_types.len() + count as usize > MAX_LOCALS {
            return Err(Error::protocol(
                "A WASM function declares more than the 50,000 locals web engines accept",
            ));
        }
        scratch
            .local_types
            .extend(std::iter::repeat_n(tag, count as usize));
    }
    let parameters = params.len() as u32;
    let total = scratch.local_types.len();
    if scratch.local_ids.len() < total {
        scratch.local_ids.resize(total, NONE);
    }
    if scratch.global_ids.len() < context.globals.len() {
        scratch.global_ids.resize(context.globals.len(), NONE);
    }
    scratch.skeleton.clear();
    let mut next_local = parameters;
    let mut next_global = 0u32;
    let mut normalized = Sha256::new();
    normalized.update(signature.to_le_bytes());
    for (tag, count) in &declared {
        normalized.update(tag.to_le_bytes());
        normalized.update(count.to_le_bytes());
    }
    let mut addresses = Sha256::new();
    let mut shape = Shape::default();
    let mut calls = Vec::new();
    let mut refs = Vec::new();
    let mut reader = body.get_operators_reader().map_err(bad)?;
    let mut stopped = false;
    let mut pure = true;
    while !reader.eof() {
        if shape.instructions.is_multiple_of(CHECK_EVERY) && budget.late(FINGERPRINTING) {
            stopped = true;
            break;
        }
        let (op, offset) = reader.read_with_offset().map_err(bad)?;
        let end = reader.original_position();
        shape.instructions += 1;
        let name = wasm::operator_name(&op);
        shape.histogram[category(&op, name)] += 1;
        pure = pure && !names_by_index(&op, name, context);
        let mut address = |value: u64| {
            let (segment, within) = context.located(value);
            addresses.update(segment.to_le_bytes());
            addresses.update(within.to_le_bytes());
        };
        match &op {
            Operator::Call { function_index } | Operator::ReturnCall { function_index } => {
                let kind = if matches!(op, Operator::Call { .. }) {
                    1
                } else {
                    2
                };
                token(
                    &mut normalized,
                    kind,
                    &[context.signature_of_function(*function_index)],
                );
                calls.push(*function_index);
            }
            Operator::RefFunc { function_index } => {
                token(
                    &mut normalized,
                    3,
                    &[context.signature_of_function(*function_index)],
                );
                refs.push(*function_index);
            }
            Operator::CallIndirect {
                type_index,
                table_index,
            } => token(
                &mut normalized,
                4,
                &[
                    context.signature_of_type(*type_index),
                    u64::from(*table_index),
                ],
            ),
            Operator::ReturnCallIndirect {
                type_index,
                table_index,
            } => token(
                &mut normalized,
                5,
                &[
                    context.signature_of_type(*type_index),
                    u64::from(*table_index),
                ],
            ),
            Operator::CallRef { type_index } => token(
                &mut normalized,
                6,
                &[context.signature_of_type(*type_index)],
            ),
            Operator::ReturnCallRef { type_index } => token(
                &mut normalized,
                7,
                &[context.signature_of_type(*type_index)],
            ),
            Operator::LocalGet { local_index }
            | Operator::LocalSet { local_index }
            | Operator::LocalTee { local_index } => {
                let kind = match op {
                    Operator::LocalGet { .. } => 8,
                    Operator::LocalSet { .. } => 9,
                    _ => 10,
                };
                let index = *local_index;
                let id = if index < parameters {
                    u64::from(index)
                } else if (index as usize) < total {
                    let slot = &mut scratch.local_ids[index as usize];
                    if *slot == NONE {
                        *slot = next_local;
                        next_local += 1;
                        scratch.local_touched.push(index);
                    }
                    u64::from(*slot)
                } else {
                    // Past the declared locals: invalid, kept verbatim and marked.
                    u64::from(index) | 1 << 40
                };
                let tag = scratch
                    .local_types
                    .get(index as usize)
                    .copied()
                    .unwrap_or(0);
                token(&mut normalized, kind, &[id, tag]);
            }
            Operator::GlobalGet { global_index } | Operator::GlobalSet { global_index } => {
                let kind = if matches!(op, Operator::GlobalGet { .. }) {
                    11
                } else {
                    12
                };
                let index = *global_index;
                let id = match scratch.global_ids.get_mut(index as usize) {
                    Some(slot) => {
                        if *slot == NONE {
                            *slot = next_global;
                            next_global += 1;
                            scratch.global_touched.push(index);
                        }
                        u64::from(*slot)
                    }
                    None => u64::from(index) | 1 << 40,
                };
                let tag = context.globals.get(index as usize).copied().unwrap_or(0);
                token(&mut normalized, kind, &[id, tag]);
            }
            Operator::Block { blockty } => token(&mut normalized, 13, &[context.block(*blockty)]),
            Operator::Loop { blockty } => token(&mut normalized, 14, &[context.block(*blockty)]),
            Operator::If { blockty } => token(&mut normalized, 15, &[context.block(*blockty)]),
            Operator::Try { blockty } => token(&mut normalized, 16, &[context.block(*blockty)]),
            Operator::TryTable { try_table } => {
                token(&mut normalized, 17, &[context.block(try_table.ty)]);
                normalized.update(format!("{:?}", try_table.catches).as_bytes());
            }
            Operator::I32Const { value } => {
                let value = u64::from(*value as u32);
                if context.address(value) {
                    token(&mut normalized, 18, &[]);
                    address(value);
                } else {
                    normalized.update([0]);
                    normalized.update(&context.bytes[offset..end]);
                }
            }
            Operator::I64Const { value } => {
                if context.address(*value as u64) {
                    token(&mut normalized, 19, &[]);
                    address(*value as u64);
                } else {
                    normalized.update([0]);
                    normalized.update(&context.bytes[offset..end]);
                }
            }
            _ => match memarg_of(&op).filter(|memarg| context.address(memarg.offset)) {
                Some(memarg) => {
                    token(
                        &mut normalized,
                        20,
                        &[
                            fnv(name.as_bytes()),
                            u64::from(memarg.align),
                            u64::from(memarg.memory),
                        ],
                    );
                    address(memarg.offset);
                }
                None => {
                    normalized.update([0]);
                    normalized.update(&context.bytes[offset..end]);
                }
            },
        }
        let control = match op {
            Operator::Block { .. } => Some(b'B'),
            Operator::Loop { .. } => Some(b'L'),
            Operator::If { .. } => Some(b'I'),
            Operator::Else => Some(b'E'),
            Operator::End => Some(b'e'),
            Operator::Br { .. } => Some(b'b'),
            Operator::BrIf { .. } => Some(b'c'),
            Operator::BrTable { .. } => Some(b't'),
            Operator::Return => Some(b'r'),
            Operator::Unreachable => Some(b'u'),
            Operator::Try { .. } | Operator::TryTable { .. } => Some(b'T'),
            Operator::Catch { .. } | Operator::CatchAll => Some(b'C'),
            Operator::Throw { .. } | Operator::ThrowRef | Operator::Rethrow { .. } => Some(b'h'),
            _ => None,
        };
        if let Some(mark) = control {
            scratch.skeleton.push(mark);
            match mark {
                b'B' | b'I' | b'T' => shape.blocks += 1,
                b'L' => shape.loops += 1,
                b'b' | b'c' | b't' | b'r' => shape.branches += 1,
                _ => {}
            }
        }
    }
    for index in scratch.local_touched.drain(..) {
        scratch.local_ids[index as usize] = NONE;
    }
    for index in scratch.global_touched.drain(..) {
        scratch.global_ids[index as usize] = NONE;
    }
    if stopped {
        return Ok(None);
    }
    reader.finish().map_err(bad)?;
    shape.skeleton = fnv(&scratch.skeleton);
    shape.calls = calls.len() as u32;
    let mut distinct = calls.clone();
    distinct.sort_unstable();
    distinct.dedup();
    shape.callees = distinct.len() as u32;
    let structure = structure_fingerprint(signature, &shape);
    Ok(Some(Print {
        body: body_hash,
        pure,
        normalized: first8(&normalized.finalize()),
        addresses: first8(&addresses.finalize()),
        structure,
        shape,
        calls,
        refs,
    }))
}

/// Operator name parts that refer to a table, element or data segment, tag or
/// GC type by index.
const INDEXED_PARTS: [&str; 11] = [
    "table",
    "elem",
    "data",
    "throw",
    "catch",
    "delegate",
    "struct",
    "array",
    "ref_",
    "br_on",
    "memory_init",
];

/// Whether `op` names something by an index that can renumber between two
/// builds, so equal bytes need not mean the same instruction.
fn names_by_index(op: &Operator<'_>, name: &str, context: &Context<'_>) -> bool {
    match op {
        Operator::Call { .. }
        | Operator::ReturnCall { .. }
        | Operator::RefFunc { .. }
        | Operator::CallIndirect { .. }
        | Operator::ReturnCallIndirect { .. }
        | Operator::CallRef { .. }
        | Operator::ReturnCallRef { .. }
        | Operator::GlobalGet { .. }
        | Operator::GlobalSet { .. }
        | Operator::TryTable { .. } => true,
        Operator::Block { blockty }
        | Operator::Loop { blockty }
        | Operator::If { blockty }
        | Operator::Try { blockty } => matches!(blockty, BlockType::FuncType(_)),
        Operator::I32Const { value } => context.address(u64::from(*value as u32)),
        Operator::I64Const { value } => context.address(*value as u64),
        _ => {
            memarg_of(op).is_some_and(|memarg| context.address(memarg.offset))
                || INDEXED_PARTS.iter().any(|part| name.contains(part))
        }
    }
}

fn bucket(count: u32) -> u8 {
    (32 - count.leading_zeros()) as u8
}

fn structure_fingerprint(signature: u64, shape: &Shape) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(signature.to_le_bytes());
    hasher.update(shape.skeleton.to_le_bytes());
    for count in shape.histogram {
        hasher.update([bucket(count)]);
    }
    hasher.update(shape.calls.to_le_bytes());
    hasher.update(shape.callees.to_le_bytes());
    first8(&hasher.finalize())
}
