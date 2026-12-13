//! The units an inspection is indexed by and their decoding. One decode both
//! counts a unit's rows while indexing and reproduces them, from the original
//! bytes, for a page, a byte lookup or a Find pass.
use super::{bad, operators::instruction};
use crate::error::{Error, Result};
use serde_json::{Value, json};
use wasmparser::{
    BinaryReader, CompositeInnerType, Data, Element, Export, FromReader, FunctionBody, Global,
    Import, MemoryType, Operator, RecGroup, SectionLimited, Table, TagType, TypeRef,
};

fn type_text(inner: &CompositeInnerType) -> String {
    match inner {
        CompositeInnerType::Func(function) => {
            let list = |values: &[wasmparser::ValType]| {
                values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "({}) -> ({})",
                list(function.params()),
                list(function.results())
            )
        }
        CompositeInnerType::Struct(value) => format!(
            "struct - {} fields (inspect original bytes for field layout)",
            value.fields.len()
        ),
        CompositeInnerType::Array(_) => "array (inspect original bytes for element layout)".into(),
        CompositeInnerType::Cont(_) => {
            "continuation (inspect original bytes for type details)".into()
        }
    }
}

/// The entry sections whose rows are one entry each.
#[derive(Clone, Copy)]
pub(super) enum Entries {
    Table,
    Memory,
    Global,
    Tag,
    Export,
    Data,
    Element,
}

/// A run of rows one decode reproduces on its own, from its byte range.
pub(super) enum Unit {
    /// A row known when indexing: a section header, the start function or a
    /// custom section.
    Single {
        kind: &'static str,
        start: usize,
        end: usize,
        function: Option<u32>,
        text: String,
    },
    Types {
        start: usize,
        end: usize,
        first_type: u64,
    },
    Imports {
        start: usize,
        end: usize,
        first_function: u32,
    },
    Declarations {
        start: usize,
        end: usize,
        first_function: u32,
    },
    Entries {
        kind: Entries,
        start: usize,
        end: usize,
    },
    Body {
        index: u32,
        ty: u32,
        start: usize,
        end: usize,
    },
}

/// One row's place in the original bytes, ahead of its text.
pub(super) struct Coord {
    pub(super) kind: &'static str,
    pub(super) start: usize,
    end: usize,
    function: Option<u32>,
    /// The direct callee of `call` and `return_call`, or the function
    /// `ref.func` names: structure, like `function`, so a read that omits row
    /// text still names it (and a researcher name joins to it).
    target: Option<u32>,
}

/// Receives each row of a unit in order. It formats the row's text only if it
/// calls `text`, and returns false to stop the unit.
type Emit<'e> = dyn FnMut(&Coord, &mut dyn FnMut() -> String) -> Result<bool> + 'e;

fn each<'a, T: FromReader<'a>>(
    bytes: &'a [u8],
    start: usize,
    end: usize,
    mut row: impl FnMut(usize, T) -> Result<bool>,
) -> Result<()> {
    let reader =
        SectionLimited::<T>::new(BinaryReader::new(&bytes[start..end], start)).map_err(bad)?;
    for entry in reader.into_iter_with_offsets() {
        let (offset, entry) = entry.map_err(bad)?;
        if !row(offset, entry)? {
            break;
        }
    }
    Ok(())
}

fn point(kind: &'static str, at: usize, function: Option<u32>) -> Coord {
    Coord {
        kind,
        start: at,
        end: at,
        function,
        target: None,
    }
}

/// Reproduces a unit's rows in order from the original bytes. Metadata
/// entries without a complete item range use a point coordinate.
pub(super) fn decode(bytes: &[u8], unit: &Unit, emit: &mut Emit) -> Result<()> {
    match unit {
        Unit::Single {
            kind,
            start,
            end,
            function,
            text,
        } => {
            let coord = Coord {
                kind,
                start: *start,
                end: *end,
                function: *function,
                target: None,
            };
            emit(&coord, &mut || text.clone())?;
        }
        Unit::Types {
            start,
            end,
            first_type,
        } => {
            let mut index = *first_type;
            each::<RecGroup>(bytes, *start, *end, |offset, group| {
                // Recursive type groups share the group's start.
                for ty in group.types() {
                    let at = index;
                    index += 1;
                    let inner = &ty.composite_type.inner;
                    if !emit(&point("type", offset, None), &mut || {
                        format!("type {at}: {}", type_text(inner))
                    })? {
                        return Ok(false);
                    }
                }
                Ok(true)
            })?;
        }
        Unit::Imports {
            start,
            end,
            first_function,
        } => {
            let mut next = *first_function;
            each::<Import>(bytes, *start, *end, |offset, entry| {
                let function = if matches!(entry.ty, TypeRef::Func(_)) {
                    let index = next;
                    next = next
                        .checked_add(1)
                        .ok_or_else(|| Error::protocol("WASM function index overflow"))?;
                    Some(index)
                } else {
                    None
                };
                emit(&point("import", offset, function), &mut || {
                    format!("{:?} :: {:?} - {:?}", entry.module, entry.name, entry.ty)
                })
            })?;
        }
        Unit::Declarations {
            start,
            end,
            first_function,
        } => {
            let mut index = *first_function;
            each::<u32>(bytes, *start, *end, |offset, ty| {
                let at = index;
                index = index
                    .checked_add(1)
                    .ok_or_else(|| Error::protocol("WASM function index overflow"))?;
                // The declared type of every function is static data in this
                // section, so an export's type is reachable without decoding
                // any function body.
                emit(&point("declaration", offset, Some(at)), &mut || {
                    format!("func {at} declares type {ty}")
                })
            })?;
        }
        Unit::Entries { kind, start, end } => {
            let (start, end) = (*start, *end);
            match kind {
                Entries::Table => each::<Table>(bytes, start, end, |offset, entry| {
                    emit(&point("table", offset, None), &mut || format!("{entry:?}"))
                })?,
                Entries::Memory => each::<MemoryType>(bytes, start, end, |offset, entry| {
                    emit(&point("memory", offset, None), &mut || format!("{entry:?}"))
                })?,
                Entries::Global => each::<Global>(bytes, start, end, |offset, entry| {
                    emit(&point("global", offset, None), &mut || format!("{entry:?}"))
                })?,
                Entries::Tag => each::<TagType>(bytes, start, end, |offset, entry| {
                    emit(&point("tag", offset, None), &mut || format!("{entry:?}"))
                })?,
                Entries::Export => each::<Export>(bytes, start, end, |offset, entry| {
                    emit(&point("export", offset, None), &mut || {
                        format!("{:?} - {:?} {}", entry.name, entry.kind, entry.index)
                    })
                })?,
                // A segment's bytes are shown by Hex at its exact range, so
                // the row names its kind and size with a short preview.
                Entries::Data => each::<Data>(bytes, start, end, |offset, entry| {
                    let coord = Coord {
                        end: entry.range.end,
                        ..point("data", offset, None)
                    };
                    emit(&coord, &mut || {
                        let preview = hex::encode(&entry.data[..entry.data.len().min(32)]);
                        format!(
                            "{:?} - {} bytes - hex {preview}{}",
                            entry.kind,
                            entry.data.len(),
                            if entry.data.len() > 32 {
                                " [preview; Hex shows every byte]"
                            } else {
                                ""
                            }
                        )
                    })
                })?,
                Entries::Element => each::<Element>(bytes, start, end, |offset, entry| {
                    let coord = Coord {
                        end: entry.range.end,
                        ..point("element", offset, None)
                    };
                    emit(&coord, &mut || {
                        "element segment (references retained in original bytes)".into()
                    })
                })?,
            }
        }
        Unit::Body {
            index,
            ty,
            start,
            end,
        } => {
            let index = *index;
            let body = FunctionBody::new(BinaryReader::new(&bytes[*start..*end], *start));
            let header = Coord {
                kind: "function",
                start: *start,
                end: *end,
                function: Some(index),
                target: None,
            };
            if !emit(&header, &mut || format!("func {index} (type {ty})"))? {
                return Ok(());
            }
            let mut locals = body.get_locals_reader().map_err(bad)?;
            for _ in 0..locals.get_count() {
                let offset = locals.original_position();
                let (count, ty) = locals.read().map_err(bad)?;
                let coord = Coord {
                    end: locals.original_position(),
                    ..point("local", offset, Some(index))
                };
                if !emit(&coord, &mut || format!("local group: {count} x {ty:?}"))? {
                    return Ok(());
                }
            }
            let mut reader = body.get_operators_reader().map_err(bad)?;
            while !reader.eof() {
                let (op, offset) = reader.read_with_offset().map_err(bad)?;
                let target = match op {
                    Operator::Call { function_index }
                    | Operator::ReturnCall { function_index }
                    | Operator::RefFunc { function_index } => Some(function_index),
                    _ => None,
                };
                let coord = Coord {
                    kind: "instruction",
                    start: offset,
                    end: reader.original_position(),
                    function: Some(index),
                    target,
                };
                if !emit(&coord, &mut || instruction(&op))? {
                    return Ok(());
                }
            }
            reader.finish().map_err(bad)?;
        }
    }
    Ok(())
}

pub(super) fn row(coord: &Coord, text: String) -> Value {
    let mut row = json!({"kind":coord.kind,"byte_offset":coord.start,"byte_end":coord.end,
        "function_index":coord.function,"text":text});
    if let Some(target) = coord.target {
        row["target_function_index"] = json!(target);
    }
    row
}
