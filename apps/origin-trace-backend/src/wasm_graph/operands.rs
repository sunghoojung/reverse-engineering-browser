//! The operand text of one basic-block row: an instruction's decoded fields
//! without their names, short enough for a card.
use crate::count_text::plural;
use std::fmt::Write as _;
use wasmparser::Operator;

/// Operands for a basic-block row: the same decoded fields as the linear
/// listing with the field names removed, so a row fits on a card.
pub(crate) fn operands(op: &Operator<'_>) -> String {
    match op {
        Operator::LocalGet { local_index }
        | Operator::LocalSet { local_index }
        | Operator::LocalTee { local_index } => local_index.to_string(),
        Operator::GlobalGet { global_index } | Operator::GlobalSet { global_index } => {
            global_index.to_string()
        }
        Operator::Call { function_index }
        | Operator::ReturnCall { function_index }
        | Operator::RefFunc { function_index } => function_index.to_string(),
        Operator::CallIndirect {
            type_index,
            table_index,
        }
        | Operator::ReturnCallIndirect {
            type_index,
            table_index,
        } => {
            format!("type {type_index}, table {table_index}")
        }
        Operator::I32Const { value } => value.to_string(),
        Operator::I64Const { value } => value.to_string(),
        Operator::F32Const { value } => {
            let value = f32::from_bits(value.bits());
            float_text(value.to_string(), || format!("{value:e}"))
        }
        Operator::F64Const { value } => {
            let value = f64::from_bits(value.bits());
            float_text(value.to_string(), || format!("{value:e}"))
        }
        Operator::Br { relative_depth } | Operator::BrIf { relative_depth } => {
            relative_depth.to_string()
        }
        Operator::BrTable { targets } => {
            format!(
                "[{}] default {}",
                plural(targets.len(), "target", "targets"),
                targets.default()
            )
        }
        Operator::Block { blockty }
        | Operator::Loop { blockty }
        | Operator::If { blockty }
        | Operator::Try { blockty } => block_type(blockty),
        // Clauses read as in the text format: `(catch tag label)`.
        Operator::TryTable { try_table } => {
            let mut text = block_type(&try_table.ty);
            for catch in &try_table.catches {
                if !text.is_empty() {
                    text.push(' ');
                }
                let _ = match catch {
                    wasmparser::Catch::One { tag, label } => write!(text, "(catch {tag} {label})"),
                    wasmparser::Catch::OneRef { tag, label } => {
                        write!(text, "(catch_ref {tag} {label})")
                    }
                    wasmparser::Catch::All { label } => write!(text, "(catch_all {label})"),
                    wasmparser::Catch::AllRef { label } => write!(text, "(catch_all_ref {label})"),
                };
            }
            text
        }
        Operator::Catch { tag_index } | Operator::Throw { tag_index } => tag_index.to_string(),
        Operator::Rethrow { relative_depth } | Operator::Delegate { relative_depth } => {
            relative_depth.to_string()
        }
        Operator::End
        | Operator::Else
        | Operator::Return
        | Operator::Unreachable
        | Operator::CatchAll
        | Operator::ThrowRef
        | Operator::Nop => String::new(),
        other => {
            let debug = format!("{other:?}");
            let body = debug
                .find(" { ")
                .map_or("", |index| &debug[index + 3..])
                .trim_end_matches(" }");
            if let Some(pos) = body.find("MemArg {") {
                let inner = &body[pos..];
                let field = |name: &str| -> Option<&str> {
                    inner.find(name).map(|index| {
                        let rest = &inner[index + name.len()..];
                        rest.split(|c: char| !c.is_ascii_digit())
                            .next()
                            .unwrap_or("")
                    })
                };
                format!(
                    "offset={} align={}",
                    field("offset: ").unwrap_or("0"),
                    field("align: ").unwrap_or("0")
                )
            } else {
                body.to_owned()
            }
        }
    }
}

fn block_type(blockty: &wasmparser::BlockType) -> String {
    match blockty {
        wasmparser::BlockType::Empty => String::new(),
        wasmparser::BlockType::Type(ty) => ty.to_string(),
        wasmparser::BlockType::FuncType(index) => format!("type {index}"),
    }
}

/// A float's plain decimal form, or its shortest round-trip exponent form
/// when the decimal one is long: `1e-308` prints as hundreds of zeros that
/// would hide the value on a card.
fn float_text(decimal: String, exponent: impl FnOnce() -> String) -> String {
    if decimal.len() > MAX_FLOAT_DECIMAL {
        exponent()
    } else {
        decimal
    }
}

/// Longest plain decimal a float operand keeps; `f64::MAX` takes 309 digits.
const MAX_FLOAT_DECIMAL: usize = 24;

pub(super) fn block_run_text(operand: &str, count: u32) -> String {
    let mut text = String::from("block");
    if count > 1 {
        let _ = write!(text, " x{count}");
    }
    if !operand.is_empty() {
        text.push(' ');
        text.push_str(operand);
    }
    text
}
