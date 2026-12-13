//! Values between the contract and the interpreter: request literals parsed
//! in only the contract spellings, results written as short round-trip
//! literals, and type checks of a value list against a signature.
use super::{MAX_LITERAL, request::Typed};
use crate::error::{Error, Result};
use wasmi::{F32, F64, Nullable, V128, Val, ValType};

/// A request value as an interpreter value. Integers accept the signed and
/// unsigned decimal ranges of their width. Floats accept decimal text, `inf`,
/// `-inf`, or `nan:0x...` with an exact bit pattern. A `v128` is one
/// hexadecimal integer with lane 0 in the low bits. References accept only
/// `null`: a request cannot name a host object.
pub(super) fn value(typed: &Typed) -> Result<Val> {
    let text = typed.value.as_str();
    let bad = || {
        Error::bad(format!(
            "Value is not a valid {} literal",
            typed.ty.chars().take(16).collect::<String>()
        ))
    };
    if text.len() > MAX_LITERAL {
        return Err(Error::bad("A value literal is at most 64 characters"));
    }
    let float_bits = |text: &str| text.strip_prefix("nan:0x").map(|bits| bits.to_owned());
    // Exactly the contract's spellings: Rust's parsers also take a leading
    // `+` and extra leading zeros, which would make two literals of one value.
    let hex_digits = |digits: &str, exact: Option<usize>| {
        !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_hexdigit())
            && exact.is_none_or(|length| digits.len() == length)
    };
    let integer = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'))
    };
    if matches!(typed.ty.as_str(), "i32" | "i64") && !integer(text) {
        return Err(bad());
    }
    Ok(match typed.ty.as_str() {
        "i32" => {
            let wide: i64 = text.parse().map_err(|_| bad())?;
            if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&wide) {
                return Err(bad());
            }
            Val::I32(wide as u32 as i32)
        }
        "i64" => {
            let wide: i128 = text.parse().map_err(|_| bad())?;
            if !(i128::from(i64::MIN)..=i128::from(u64::MAX)).contains(&wide) {
                return Err(bad());
            }
            Val::I64(wide as u64 as i64)
        }
        "f32" => match float_bits(text) {
            Some(bits) => {
                if !hex_digits(&bits, Some(8)) {
                    return Err(bad());
                }
                let bits = u32::from_str_radix(&bits, 16).map_err(|_| bad())?;
                if !f32::from_bits(bits).is_nan() {
                    return Err(bad());
                }
                Val::F32(F32::from_bits(bits))
            }
            None => Val::F32(F32::from(float::<f32>(text).ok_or_else(bad)?)),
        },
        "f64" => match float_bits(text) {
            Some(bits) => {
                if !hex_digits(&bits, Some(16)) {
                    return Err(bad());
                }
                let bits = u64::from_str_radix(&bits, 16).map_err(|_| bad())?;
                if !f64::from_bits(bits).is_nan() {
                    return Err(bad());
                }
                Val::F64(F64::from_bits(bits))
            }
            None => Val::F64(F64::from(float::<f64>(text).ok_or_else(bad)?)),
        },
        "v128" => {
            let digits = text.strip_prefix("0x").unwrap_or(text);
            if !hex_digits(digits, None) || digits.len() > 32 {
                return Err(bad());
            }
            Val::V128(V128::from(
                u128::from_str_radix(digits, 16).map_err(|_| bad())?,
            ))
        }
        "funcref" if text == "null" => Val::FuncRef(Nullable::Null),
        "externref" if text == "null" => Val::ExternRef(Nullable::Null),
        _ => return Err(bad()),
    })
}

/// The contract's float spellings only: `inf`, `-inf`, or an optionally
/// negative decimal with an optional fraction and exponent. A finite literal
/// that rounds to infinity is refused rather than silently changed.
fn float<T: std::str::FromStr + Into<f64> + Copy>(text: &str) -> Option<T> {
    if text == "inf" || text == "-inf" {
        return text.parse().ok();
    }
    let body = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty()
        || !digits(whole)
        || !digits(fraction)
        || exponent.is_some_and(|e| {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            e.is_empty() || !digits(e)
        })
    {
        return None;
    }
    let parsed: T = text.parse().ok()?;
    parsed.into().is_finite().then_some(parsed)
}

pub(super) fn type_name(ty: &ValType) -> &'static str {
    match ty {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
        ValType::V128 => "v128",
        ValType::FuncRef => "funcref",
        ValType::ExternRef => "externref",
    }
}

/// Debug is the shortest form that round-trips, with an exponent for large
/// and small magnitudes, so `1e300` stays five characters.
fn float_text<T: std::fmt::Debug>(value: T, nan: bool, bits: String) -> String {
    if nan {
        format!("nan:0x{bits}")
    } else {
        format!("{value:?}")
    }
}

/// The inverse of `value`: the same literal forms, so a result can be pasted
/// back as an argument or an expectation.
pub(super) fn encode(val: &Val) -> Typed {
    let (ty, value) = match val {
        Val::I32(v) => ("i32", v.to_string()),
        Val::I64(v) => ("i64", v.to_string()),
        Val::F32(v) => {
            let f = f32::from(*v);
            (
                "f32",
                float_text(f, f.is_nan(), format!("{:08x}", v.to_bits())),
            )
        }
        Val::F64(v) => {
            let f = f64::from(*v);
            (
                "f64",
                float_text(f, f.is_nan(), format!("{:016x}", v.to_bits())),
            )
        }
        Val::V128(v) => ("v128", format!("0x{:032x}", v.as_u128())),
        Val::FuncRef(r) => ("funcref", reference(r.is_null())),
        Val::ExternRef(r) => ("externref", reference(r.is_null())),
    };
    Typed {
        ty: ty.into(),
        value,
    }
}

fn reference(null: bool) -> String {
    if null {
        "null".into()
    } else {
        "non-null".into()
    }
}

/// Exact equality, by bit pattern for floats.
pub(super) fn same(left: &Typed, right: &Typed) -> bool {
    match (value(left), value(right)) {
        (Ok(a), Ok(b)) => encode(&a) == encode(&b),
        _ => left == right,
    }
}

fn val_type(val: &Val) -> ValType {
    match val {
        Val::I32(_) => ValType::I32,
        Val::I64(_) => ValType::I64,
        Val::F32(_) => ValType::F32,
        Val::F64(_) => ValType::F64,
        Val::V128(_) => ValType::V128,
        Val::FuncRef(_) => ValType::FuncRef,
        Val::ExternRef(_) => ValType::ExternRef,
    }
}

pub(super) fn zero(ty: &ValType) -> Val {
    match ty {
        ValType::I32 => Val::I32(0),
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(F32::from_bits(0)),
        ValType::F64 => Val::F64(F64::from_bits(0)),
        ValType::V128 => Val::V128(V128::from(0u128)),
        ValType::FuncRef => Val::FuncRef(Nullable::Null),
        ValType::ExternRef => Val::ExternRef(Nullable::Null),
    }
}

pub(super) fn signature(types: &[ValType]) -> Vec<&'static str> {
    types.iter().map(type_name).collect()
}

pub(super) fn values_match(values: &[Val], types: &[ValType], label: &str) -> Result<()> {
    if values.len() != types.len() || values.iter().zip(types).any(|(v, t)| val_type(v) != *t) {
        return Err(Error::bad(format!(
            "{label} must be ({}) but the request gives ({})",
            signature(types).join(", "),
            values
                .iter()
                .map(|v| type_name(&val_type(v)))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(())
}
