//! One module's function tables: types, imports, exports, names, globals
//! and data segments, decoded once, with every body the budget allows
//! fingerprinted.
use super::{
    Budget, FINGERPRINTING, Func, INDEX_SECTIONS, Import, MAX_TYPE_TEXT, Module, PARSING, Shape,
    bad, bounded,
    fingerprint::{Context, Scratch, fingerprint},
    fnv,
};
use crate::{
    count_text::plural,
    error::{Error, Result},
};
use std::collections::HashMap;
use wasmparser::{
    CompositeInnerType, DataKind, Encoding, ExternalKind, KnownCustom, Name, Operator, Parser,
    Payload, TypeRef, ValType,
};

fn type_text(params: &[ValType], results: &[ValType]) -> String {
    let list = |values: &[ValType]| {
        values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("({}) -> ({})", list(params), list(results))
}

fn clip(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(" [type limited]");
    }
    text
}

fn global_tag(content: ValType, mutable: bool) -> u64 {
    fnv(format!("{content} {mutable}").as_bytes())
}

/// Decodes one module's function tables and fingerprints every body the
/// budget allows.
pub(super) fn analyze(
    bytes: &[u8],
    label: &str,
    budget: &mut Budget<'_>,
    omissions: &mut Vec<String>,
) -> Result<Module> {
    if bytes.is_empty() {
        return Err(Error::protocol(format!("WASM module {label} is empty")));
    }
    let mut type_text_list = Vec::new();
    let mut signatures = Vec::new();
    let mut params = Vec::new();
    let mut func_types = Vec::new();
    let mut imports = Vec::new();
    let mut globals = Vec::new();
    let mut exports = HashMap::<u32, String>::new();
    let mut names = HashMap::<u32, String>::new();
    let mut bodies = Vec::new();
    let mut segments = Vec::new();
    let mut declared = 0u32;
    let mut imported = 0u32;
    // Every section entry counts toward the next budget check, so a module
    // of millions of imports, exports, names or segments stops soon after
    // its request is cancelled.
    let mut entries = 0u64;
    let mut parsing_stopped = false;
    macro_rules! poll {
        ($label:lifetime) => {
            entries += 1;
            if entries.is_multiple_of(4096) && budget.late(PARSING) {
                parsing_stopped = true;
                break $label;
            }
        };
    }
    let mut index_sections = Vec::new();
    'module: for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(bad)?;
        if let Some((id, range)) = payload.as_section()
            && INDEX_SECTIONS.contains(&id)
        {
            index_sections.push((id, range));
        }
        match payload {
            Payload::Version {
                num: 1,
                encoding: Encoding::Module,
                ..
            } => {}
            Payload::Version { .. } => {
                return Err(Error::protocol(
                    "Only WASM core module version 1 is supported",
                ));
            }
            Payload::TypeSection(reader) => {
                for group in reader {
                    poll!('module);
                    let group = group.map_err(bad)?;
                    for ty in group.types() {
                        match &ty.composite_type.inner {
                            CompositeInnerType::Func(function) => {
                                let text = type_text(function.params(), function.results());
                                signatures.push(fnv(text.as_bytes()));
                                type_text_list.push(clip(text, MAX_TYPE_TEXT));
                                params.push(function.params().to_vec());
                            }
                            _ => {
                                signatures.push(fnv(b"non-function type"));
                                type_text_list.push("non-function type".into());
                                params.push(Vec::new());
                            }
                        }
                    }
                }
            }
            Payload::ImportSection(reader) => {
                for entry in reader.into_iter_with_offsets() {
                    poll!('module);
                    let (offset, import) = entry.map_err(bad)?;
                    match import.ty {
                        TypeRef::Func(ty) => {
                            func_types.push(ty);
                            imported += 1;
                            imports.push((offset, bounded(import.module), bounded(import.name)));
                        }
                        TypeRef::Global(global) => {
                            globals.push(global_tag(global.content_type, global.mutable))
                        }
                        _ => {}
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                declared = reader.count();
                for ty in reader {
                    poll!('module);
                    func_types.push(ty.map_err(bad)?);
                }
            }
            Payload::GlobalSection(reader) => {
                for global in reader {
                    poll!('module);
                    let global = global.map_err(bad)?;
                    globals.push(global_tag(global.ty.content_type, global.ty.mutable));
                }
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    poll!('module);
                    let export = export.map_err(bad)?;
                    if export.kind == ExternalKind::Func {
                        exports
                            .entry(export.index)
                            .or_insert_with(|| bounded(export.name));
                    }
                }
            }
            Payload::CodeSectionStart { count, .. } => {
                if count != declared {
                    return Err(Error::protocol("WASM function and code counts disagree"));
                }
            }
            Payload::CodeSectionEntry(body) => {
                poll!('module);
                bodies.push(body);
            }
            Payload::DataSection(reader) => {
                for data in reader {
                    poll!('module);
                    let data = data.map_err(bad)?;
                    if let DataKind::Active {
                        memory_index: 0,
                        offset_expr,
                    } = data.kind
                    {
                        let start = match offset_expr.get_operators_reader().read() {
                            Ok(Operator::I32Const { value }) => Some(u64::from(value as u32)),
                            Ok(Operator::I64Const { value }) => Some(value as u64),
                            _ => None,
                        };
                        if let Some(start) = start {
                            segments.push((start, start.saturating_add(data.data.len() as u64)));
                        }
                    }
                }
            }
            Payload::CustomSection(reader) => {
                if let KnownCustom::Name(section) = reader.as_known() {
                    for subsection in section {
                        // A name section is advisory; a malformed one never
                        // fails a comparison built from the code section.
                        if let Ok(Name::Function(map)) = subsection {
                            for naming in map.into_iter().flatten() {
                                poll!('module);
                                names
                                    .entry(naming.index)
                                    .or_insert_with(|| bounded(naming.name));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if !parsing_stopped && bodies.len() as u32 != declared {
        return Err(Error::protocol("WASM function bodies are missing"));
    }
    segments.sort_unstable();
    let span = segments.iter().fold(None, |span, (start, end)| {
        Some(span.map_or((*start, *end), |(low, high): (u64, u64)| {
            (low.min(*start), high.max(*end))
        }))
    });
    let context = Context {
        bytes,
        func_types: &func_types,
        signatures: &signatures,
        params: &params,
        globals: &globals,
        span,
        segments: &segments,
    };
    let total = imported as usize + declared as usize;
    let mut truncated = parsing_stopped;
    let mut funcs = Vec::with_capacity(total);
    let mut same_signature = HashMap::<(String, String, u64), u32>::new();
    let mut same_name = HashMap::<(String, String), u32>::new();
    for (index, (offset, module, field)) in imports.into_iter().enumerate() {
        let ty = func_types[index];
        let signature = context.signature_of_type(ty);
        let by_signature = same_signature
            .entry((module.clone(), field.clone(), signature))
            .or_default();
        let by_name = same_name
            .entry((module.clone(), field.clone()))
            .or_default();
        let import = Import {
            module,
            name: field,
            same_signature: *by_signature,
            same_name: *by_name,
        };
        *by_signature += 1;
        *by_name += 1;
        funcs.push(Func {
            index: index as u32,
            import: Some(import),
            start: offset,
            end: offset,
            ty,
            signature,
            export: exports.remove(&(index as u32)),
            section_name: names.remove(&(index as u32)),
            body: [0; 16],
            pure: false,
            normalized: 0,
            addresses: 0,
            structure: 0,
            shape: Shape::default(),
            calls: Vec::new(),
            refs: Vec::new(),
            callees: Vec::new(),
        });
    }
    let mut scratch = Scratch::default();
    for (position, body) in bodies.iter().enumerate() {
        if budget.late(FINGERPRINTING) {
            truncated = true;
            break;
        }
        let index = imported + position as u32;
        let ty = func_types[index as usize];
        let Some(print) = fingerprint(body, ty, &context, &mut scratch, budget)? else {
            truncated = true;
            break;
        };
        let range = body.range();
        let mut callees = print.calls.clone();
        callees.sort_unstable();
        callees.dedup();
        funcs.push(Func {
            index,
            import: None,
            start: range.start,
            end: range.end,
            ty,
            signature: context.signature_of_type(ty),
            export: exports.remove(&index),
            section_name: names.remove(&index),
            body: print.body,
            pure: print.pure,
            normalized: print.normalized,
            addresses: print.addresses,
            structure: print.structure,
            shape: print.shape,
            calls: print.calls,
            refs: print.refs,
            callees,
        });
    }
    if parsing_stopped {
        omissions.push(format!(
            "Module {label}: parsing stopped before the end of the module, so its function count is unknown; {} fingerprinted.",
            plural(funcs.len(), "function was", "functions were")
        ));
    } else if truncated {
        omissions.push(format!(
            "Module {label}: {} of its {} fingerprinted; the others were not compared.",
            funcs.len(),
            plural(total, "function was", "functions were")
        ));
    }
    let mut callers = vec![Vec::new(); funcs.len()];
    for func in &funcs {
        for target in &func.callees {
            if let Some(list) = callers.get_mut(*target as usize) {
                list.push(func.index);
            }
        }
    }
    Ok(Module {
        imported,
        defined: declared,
        funcs,
        callers,
        type_text: type_text_list,
        truncated,
        index_sections,
    })
}
