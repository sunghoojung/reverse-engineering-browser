//! The units an inspection is indexed by and their decoding. One decode both
//! counts a unit's rows while indexing and reproduces them, from the original
//! bytes, for a page, a byte lookup or a Find pass.
use super::{bad, operators::instruction};
use crate::{
    count_text::plural,
    error::{Error, Result},
    vm::{
        dispatch_shape::Meter,
        wasm_tables::{Entry, Placement, expression_entry},
    },
};
use serde_json::{Value, json};
use wasmparser::{
    BinaryReader, CompositeInnerType, Data, Element, ElementItems, Export, FromReader,
    FunctionBody, Global, Import, MemoryType, Operator, RecGroup, SectionLimited, Table, TagType,
    TypeRef,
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
            "struct - {} (inspect original bytes for field layout)",
            plural(value.fields.len(), "field", "fields")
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
    /// One element segment: a row for itself and one for each of its items.
    /// The table and placement depend on earlier sections, so indexing
    /// decides them.
    Element {
        start: usize,
        end: usize,
        segment: u32,
        table: Option<u32>,
        placement: Placement,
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
    element: Option<ElementRow>,
}

/// The structure of an element row, as numbers a read that omits row text
/// still returns.
#[derive(Clone, Copy)]
pub(super) struct ElementRow {
    segment: u32,
    table: Option<u32>,
    placement: Placement,
    /// The segment's item count on its own row.
    items: u32,
    /// The item's place in the segment on an item row.
    item: Option<(u32, Entry)>,
}
impl ElementRow {
    /// The evaluated offset, known for a constant one even when nothing is
    /// placed there.
    fn offset(self) -> Option<u32> {
        match self.placement {
            Placement::Placed(at) | Placement::OutOfRange(at) | Placement::Unreached(at) => {
                Some(at)
            }
            _ => None,
        }
    }
    /// The table slot an item is written to, only when the segment is placed.
    fn slot(self) -> Option<u64> {
        match (self.placement, self.item) {
            (Placement::Placed(at), Some((position, _))) => {
                Some(u64::from(at) + u64::from(position))
            }
            _ => None,
        }
    }
    fn mode(self) -> &'static str {
        match self.placement {
            Placement::Passive => "passive",
            Placement::Declared => "declared",
            _ => "active",
        }
    }
    fn text(self) -> String {
        let number =
            |value: Option<u64>| value.map_or_else(|| "not resolved".into(), |v| v.to_string());
        match self.item {
            None => {
                let place = match self.table {
                    Some(table) => format!(
                        "active, table {table}, offset {}",
                        number(self.offset().map(u64::from))
                    ),
                    None => self.mode().into(),
                };
                let why = match self.placement {
                    Placement::Relative(global) => format!(" (imported global {global})"),
                    Placement::OutOfRange(_) => " (past the table's declared minimum)".into(),
                    Placement::Unreached(_) => " (after a segment that traps)".into(),
                    _ => String::new(),
                };
                format!(
                    "element segment {}: {place}{why}, {}",
                    self.segment,
                    plural(self.items, "item", "items")
                )
            }
            Some((position, entry)) => {
                let slot = self
                    .table
                    .map(|_| format!(", slot {}", number(self.slot())))
                    .unwrap_or_default();
                let holds = match entry {
                    Entry::Function(function) => format!("func {function}"),
                    Entry::Null => "null".into(),
                    Entry::Unknown => "expression not resolved".into(),
                };
                format!("item {position}{slot}: {holds}")
            }
        }
    }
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
        element: None,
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
                element: None,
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
                            "{:?} - {} - hex {preview}{}",
                            entry.kind,
                            plural(entry.data.len(), "byte", "bytes"),
                            if entry.data.len() > 32 {
                                " [preview; Hex shows every byte]"
                            } else {
                                ""
                            }
                        )
                    })
                })?,
            }
        }
        Unit::Element {
            start,
            end,
            segment,
            table,
            placement,
        } => {
            let element =
                Element::from_reader(&mut BinaryReader::new(&bytes[*start..*end], *start))
                    .map_err(bad)?;
            let mut shape = ElementRow {
                segment: *segment,
                table: *table,
                placement: *placement,
                items: match &element.items {
                    ElementItems::Functions(items) => items.count(),
                    ElementItems::Expressions(_, items) => items.count(),
                },
                item: None,
            };
            let row = |kind, start, end, target, shape: ElementRow| Coord {
                kind,
                start,
                end,
                function: None,
                target,
                element: Some(shape),
            };
            let header = row("element", *start, *end, None, shape);
            if !emit(&header, &mut || shape.text())? {
                return Ok(());
            }
            let mut item = |position: usize, at: usize, to: usize, entry: Entry| {
                shape.item = Some((position as u32, entry));
                let coord = row("element_item", at, to, entry.function(), shape);
                emit(&coord, &mut || shape.text())
            };
            match element.items {
                ElementItems::Functions(items) => {
                    let mut items = items.into_iter_with_offsets().enumerate().peekable();
                    while let Some((position, next)) = items.next() {
                        let (at, function) = next.map_err(bad)?;
                        let to = match items.peek() {
                            Some((_, Ok((to, _)))) => *to,
                            _ => *end,
                        };
                        if !item(position, at, to, Entry::Function(function))? {
                            break;
                        }
                    }
                }
                ElementItems::Expressions(_, items) => {
                    let meter = Meter::new();
                    for (position, next) in items.into_iter_with_offsets().enumerate() {
                        let (at, expression) = next.map_err(bad)?;
                        let to = expression.get_binary_reader().range().end;
                        let entry = expression_entry(&expression, &meter).ok_or_else(|| {
                            Error::protocol("WASM element expression decoding failed")
                        })?;
                        if !item(position, at, to, entry)? {
                            break;
                        }
                    }
                }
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
                element: None,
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
                    element: None,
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
    if let Some(element) = coord.element {
        row["segment"] = json!(element.segment);
        row["table"] = json!(element.table);
        match element.item {
            None => {
                row["mode"] = json!(element.mode());
                row["placement"] = json!(element.placement.label());
                row["offset"] = json!(element.offset());
                row["items"] = json!(element.items);
                if let Placement::Relative(global) = element.placement {
                    row["offset_global"] = json!(global);
                }
            }
            Some((position, entry)) => {
                row["item"] = json!(position);
                row["slot"] = json!(element.slot());
                row["holds"] = json!(match entry {
                    Entry::Function(_) => "function",
                    Entry::Null => "null",
                    Entry::Unknown => "not_resolved",
                });
            }
        }
    }
    row
}
