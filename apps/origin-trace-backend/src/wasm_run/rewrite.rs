//! The module before compilation: one scan for the facts a run needs and the
//! bounds it enforces, then the rewrite that drops the start section, adds
//! private exports and, for an observed run, the hook before each named
//! instruction, copying every other section verbatim.
use super::{
    MAX_CONST_OPERATORS, MAX_ELEMENT_ITEMS,
    observe::{HOOK_TABLE, HOOK_TYPE, Hooked, parameters},
};
use crate::error::{Error, Result};
use std::ops::Range;
use wasmparser::{ExternalKind, Parser, Payload, TypeRef};

pub(super) fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM run module is malformed: {error}"))
}

/// The facts of the original module a run needs, read with the same
/// `wasmparser` the inspection routes use. Section spans include the section
/// ID and size prefix, so the rewrite can copy sections verbatim.
#[derive(Default)]
pub(super) struct Scan {
    pub(super) imported_functions: u32,
    defined_functions: u32,
    pub(super) memories: u32,
    pub(super) tables: u32,
    element_items: u64,
    pub(super) exports: Vec<(String, ExternalKind, u32)>,
    pub(super) start: Option<u32>,
    pub(super) bodies: Vec<Range<usize>>,
    /// Function types, and for each defined function how many parameters.
    pub(super) types: u32,
    pub(super) parameters: Vec<u32>,
    /// Tables whose elements are numbered with 64 bits.
    pub(super) wide_tables: Vec<u32>,
    sections: Vec<(u8, Range<usize>, Range<usize>)>,
}

/// Refuses a constant expression longer than MAX_CONST_OPERATORS before the
/// interpreter sees it.
fn constant(expr: &wasmparser::ConstExpr<'_>, label: &str) -> Result<()> {
    let mut reader = expr.get_operators_reader();
    let mut operators = 0usize;
    while !reader.eof() {
        reader.read().map_err(bad)?;
        operators += 1;
        if operators > MAX_CONST_OPERATORS {
            return Err(Error::protocol(format!(
                "WASM run module has a {label} constant expression over {MAX_CONST_OPERATORS} operators, which the interpreter would evaluate recursively; nothing ran"
            )));
        }
    }
    Ok(())
}

pub(super) fn scan(bytes: &[u8]) -> Result<Scan> {
    if bytes.is_empty() {
        return Err(Error::protocol("WASM run module is empty"));
    }
    let mut facts = Scan::default();
    let mut previous_end = 8usize;
    let mut ended = false;
    let mut takes = Vec::new();
    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(bad)?;
        if let Some((id, range)) = payload.as_section() {
            facts
                .sections
                .push((id, previous_end..range.end, range.clone()));
            previous_end = range.end;
        }
        match payload {
            Payload::Version { encoding, .. } => {
                if encoding != wasmparser::Encoding::Module {
                    return Err(Error::protocol(
                        "WASM run module is a component, not a core module",
                    ));
                }
            }
            Payload::TypeSection(reader) => {
                for group in reader {
                    takes.extend(group.map_err(bad)?.types().map(parameters));
                }
                facts.types = takes.len() as u32;
            }
            Payload::ImportSection(reader) => {
                for import in reader {
                    match import.map_err(bad)?.ty {
                        TypeRef::Func(_) => facts.imported_functions += 1,
                        TypeRef::Memory(_) => facts.memories += 1,
                        TypeRef::Table(table) => {
                            if table.table64 {
                                facts.wide_tables.push(facts.tables);
                            }
                            facts.tables += 1;
                        }
                        _ => {}
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                facts.defined_functions = reader.count();
                for ty in reader {
                    let ty = ty.map_err(bad)? as usize;
                    // An index past the types is refused when the module is validated.
                    facts
                        .parameters
                        .push(takes.get(ty).copied().unwrap_or_default());
                }
            }
            Payload::MemorySection(reader) => facts.memories += reader.count(),
            Payload::TableSection(reader) => {
                for table in reader {
                    let table = table.map_err(bad)?;
                    if table.ty.table64 {
                        facts.wide_tables.push(facts.tables);
                    }
                    facts.tables += 1;
                    if let wasmparser::TableInit::Expr(expr) = table.init {
                        constant(&expr, "table initializer")?;
                    }
                }
            }
            Payload::GlobalSection(reader) => {
                for global in reader {
                    constant(&global.map_err(bad)?.init_expr, "global initializer")?;
                }
            }
            Payload::ElementSection(reader) => {
                for element in reader {
                    let element = element.map_err(bad)?;
                    if let wasmparser::ElementKind::Active { offset_expr, .. } = &element.kind {
                        constant(offset_expr, "element offset")?;
                    }
                    facts.element_items += u64::from(match &element.items {
                        wasmparser::ElementItems::Functions(items) => items.count(),
                        wasmparser::ElementItems::Expressions(_, items) => items.count(),
                    });
                    if facts.element_items > MAX_ELEMENT_ITEMS {
                        return Err(Error::protocol(format!(
                            "WASM run module has over {MAX_ELEMENT_ITEMS} element segment items, which instantiation would materialize without a deadline; nothing ran"
                        )));
                    }
                    if let wasmparser::ElementItems::Expressions(_, items) = element.items {
                        for item in items {
                            constant(&item.map_err(bad)?, "element item")?;
                        }
                    }
                }
            }
            Payload::DataSection(reader) => {
                for data in reader {
                    if let wasmparser::DataKind::Active { offset_expr, .. } =
                        &data.map_err(bad)?.kind
                    {
                        constant(offset_expr, "data offset")?;
                    }
                }
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export.map_err(bad)?;
                    facts
                        .exports
                        .push((export.name.to_owned(), export.kind, export.index));
                }
            }
            Payload::StartSection { func, .. } => facts.start = Some(func),
            Payload::CodeSectionEntry(body) => facts.bodies.push(body.range()),
            Payload::End(_) => ended = true,
            _ => {}
        }
    }
    if !ended {
        return Err(Error::protocol("WASM run module ended early"));
    }
    if facts.bodies.len() != facts.defined_functions as usize {
        return Err(Error::protocol(
            "WASM run module function and code counts disagree",
        ));
    }
    Ok(facts)
}

pub(super) fn leb(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Reads an unsigned LEB128 and its encoded length, which may be padded.
fn read_leb(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (index, byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((value, index + 1));
        }
    }
    None
}

/// Canonical section order; custom sections (ID 0) may appear anywhere.
fn rank(id: u8) -> u8 {
    match id {
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 5,
        13 => 6,
        6 => 7,
        7 => 8,
        8 => 9,
        9 => 10,
        12 => 11,
        10 => 12,
        11 => 13,
        _ => 0,
    }
}

pub(super) struct Aliases {
    pub(super) target: String,
    pub(super) start: Option<String>,
    pub(super) memory: Option<String>,
    /// The table that holds the hook of an observed run.
    pub(super) hook: Option<String>,
}

fn alias(base: &str, taken: &[(String, ExternalKind, u32)], chosen: &[String]) -> String {
    let mut name = base.to_owned();
    while taken.iter().any(|(n, _, _)| *n == name) || chosen.contains(&name) {
        name.push('~');
    }
    name
}

/// The execution copy: the start section dropped, and private export names
/// for the target, the start function (only when the request runs it) and
/// memory 0. An observed run also gets the hook's type and table after the
/// module's own, and the code section that calls it. Every other byte is
/// copied from the original.
pub(super) fn rewrite(
    bytes: &[u8],
    facts: &Scan,
    target: u32,
    run_start: bool,
    hooked: Option<&Hooked>,
) -> Result<(Vec<u8>, Aliases)> {
    let mut chosen = Vec::new();
    let mut entries: Vec<(String, u8, u32)> = Vec::new();
    let mut add = |base: &str, kind: u8, index: u32| {
        let name = alias(base, &facts.exports, &chosen);
        chosen.push(name.clone());
        entries.push((name.clone(), kind, index));
        name
    };
    let aliases = Aliases {
        target: add("\u{1}reb.run.target", 0, target),
        start: facts
            .start
            .filter(|_| run_start)
            .map(|index| add("\u{1}reb.run.start", 0, index)),
        memory: (facts.memories > 0).then(|| add("\u{1}reb.run.memory", 2, 0)),
        hook: hooked.map(|_| add("\u{1}reb.run.hook", 1, facts.tables)),
    };
    let mut exports = Vec::new();
    for (name, kind, index) in &entries {
        leb(name.len() as u64, &mut exports);
        exports.extend_from_slice(name.as_bytes());
        exports.push(*kind);
        leb(u64::from(*index), &mut exports);
    }
    // Entries to add at the end of a section, in the order of the sections.
    let mut pending = vec![(7u8, entries.len() as u64, exports)];
    if hooked.is_some() {
        pending.insert(0, (4, 1, HOOK_TABLE.to_vec()));
        pending.insert(0, (1, 1, HOOK_TYPE.to_vec()));
    }
    let section = |id: u8, payload: &[u8], out: &mut Vec<u8>| {
        out.push(id);
        leb(payload.len() as u64, out);
        out.extend_from_slice(payload);
    };
    let fresh = |(id, count, added): (u8, u64, Vec<u8>), out: &mut Vec<u8>| {
        let mut payload = Vec::new();
        leb(count, &mut payload);
        payload.extend_from_slice(&added);
        section(id, &payload, out);
    };
    let mut out = bytes[..8].to_vec();
    for (id, span, payload) in &facts.sections {
        if *id == 8 {
            continue;
        }
        while pending
            .first()
            .is_some_and(|(first, _, _)| rank(*id) > rank(*first))
        {
            fresh(pending.remove(0), &mut out);
        }
        if let Some((_, more, added)) = pending.first().filter(|(first, _, _)| first == id) {
            let raw = &bytes[payload.clone()];
            let (count, width) = read_leb(raw)
                .ok_or_else(|| Error::protocol("WASM run module section count is malformed"))?;
            let mut rewritten = Vec::new();
            leb(count + more, &mut rewritten);
            rewritten.extend_from_slice(&raw[width..]);
            rewritten.extend_from_slice(added);
            section(*id, &rewritten, &mut out);
            pending.remove(0);
            continue;
        }
        match hooked {
            Some(hooked) if *id == 10 => section(10, &hooked.code, &mut out),
            _ => out.extend_from_slice(&bytes[span.clone()]),
        }
    }
    for added in pending {
        fresh(added, &mut out);
    }
    Ok((out, aliases))
}
