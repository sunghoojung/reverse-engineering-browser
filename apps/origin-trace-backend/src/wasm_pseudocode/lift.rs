//! One module pass for one function, collecting its body, types and names and
//! validating the module, then the lift of that body instruction by
//! instruction under the request's cancellation.
use super::{
    Budget, Lift, Lifter, LineKind, Names, WORK_CHECK, bad,
    text::{bounded, clip, display_name},
};
use crate::{
    error::{Error, Result},
    wasm_stack::ModuleTypes,
};
use std::{
    fmt::Write as _,
    sync::atomic::{AtomicBool, Ordering},
};
use wasmparser::{
    ExternalKind, FuncValidatorAllocations, FunctionBody, KnownCustom, Name, Parser, Payload,
    TypeRef, ValidPayload, Validator, WasmFeatures,
};

/// A validator message can quote captured text, such as a duplicate export
/// name of any length, so it is cut on a character boundary and marked.
const MAX_VALIDATOR_MESSAGE: usize = 512;
fn validator_message(error: &wasmparser::BinaryReaderError) -> String {
    let mut text = error.to_string();
    clip(&mut text, MAX_VALIDATOR_MESSAGE);
    text
}

/// What one module pass collects for one function.
pub(super) struct Scan<'a> {
    pub(super) module: ModuleTypes,
    pub(super) names: Names,
    pub(super) body: Option<FunctionBody<'a>>,
    pub(super) type_index: Option<u32>,
}

pub(super) fn scan(bytes: &[u8], function: u32) -> Result<Scan<'_>> {
    let mut result = Scan {
        module: ModuleTypes::default(),
        names: Names::default(),
        body: None,
        type_index: None,
    };
    let mut defined = 0u32;
    // The lift reads declared stack effects and assumes the body type
    // checks; a body that does not would read as plausible junk (a branch
    // with no value, a read of a temporary never assigned). So the module's
    // sections and the one function are validated first, and an invalid one
    // gets a named error instead of a listing. Other bodies are not decoded.
    let mut validator = Validator::new_with_features(WasmFeatures::all());
    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(bad)?;
        match validator.payload(&payload).map_err(|error| {
            Error::protocol(format!(
                "WASM module does not validate: {}",
                validator_message(&error)
            ))
        })? {
            ValidPayload::Func(body_validator, body) if body_validator.index == function => {
                body_validator
                    .into_validator(FuncValidatorAllocations::default())
                    .validate(&body)
                    .map_err(|error| {
                        Error::protocol(format!(
                            "WASM function {function} does not validate: {}",
                            validator_message(&error)
                        ))
                    })?;
            }
            _ => {}
        }
        match payload {
            Payload::TypeSection(reader) => {
                for group in reader {
                    result.module.add_rec_group(group.map_err(bad)?);
                }
            }
            Payload::ImportSection(reader) => {
                for import in reader {
                    let import = import.map_err(bad)?;
                    match import.ty {
                        TypeRef::Func(ty) => {
                            let index = result.module.imported_functions();
                            result.module.add_imported_function(ty);
                            result.names.imports.insert(
                                index,
                                format!("{}.{}", bounded(import.module), bounded(import.name)),
                            );
                        }
                        TypeRef::Tag(tag) => result.module.add_tag(tag.func_type_idx),
                        _ => {}
                    }
                }
            }
            Payload::FunctionSection(reader) => {
                for ty in reader {
                    result.module.add_function(ty.map_err(bad)?);
                }
            }
            Payload::TagSection(reader) => {
                for tag in reader {
                    result.module.add_tag(tag.map_err(bad)?.func_type_idx);
                }
            }
            Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export.map_err(bad)?;
                    if export.kind == ExternalKind::Func {
                        result
                            .names
                            .exports
                            .entry(export.index)
                            .or_insert_with(|| bounded(export.name));
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let index = result.module.imported_functions() + defined;
                defined += 1;
                if index == function {
                    result.type_index =
                        Some(result.module.function_type_index(index).ok_or_else(|| {
                            Error::protocol("WASM function declaration is unavailable")
                        })?);
                    result.body = Some(body);
                }
            }
            Payload::CustomSection(reader) => {
                if let KnownCustom::Name(section) = reader.as_known() {
                    for subsection in section {
                        // A name section is advisory; a malformed one never
                        // fails a lift built from the code section.
                        if let Ok(Name::Function(map)) = subsection {
                            for naming in map.into_iter().flatten() {
                                result
                                    .names
                                    .section
                                    .insert(naming.index, bounded(naming.name));
                            }
                        }
                    }
                }
            }
            Payload::End(_) => break,
            _ => {}
        }
    }
    Ok(result)
}

pub(super) fn lift(
    scan: &Scan<'_>,
    body: &FunctionBody<'_>,
    type_index: u32,
    function: u32,
    cancelled: &AtomicBool,
    budget: Budget,
) -> Result<(Lift, u32)> {
    let signature = scan.module.func_type(type_index);
    let params = signature.map_or(0, |ty| ty.params().len() as u32);
    let mut lifter = Lifter::new(&scan.module, &scan.names, type_index, params);
    lifter.budget = budget;
    let range = body.range();
    // The header and local declarations are bytes, not instructions.
    let (name, _) = display_name(&scan.names, function);
    let mut header = format!("func {name}(");
    if let Some(ty) = signature {
        let list: Vec<String> = ty
            .params()
            .iter()
            .enumerate()
            .map(|(i, t)| format!("p{i}: {t}"))
            .collect();
        header.push_str(&list.join(", "));
        header.push(')');
        match ty.results() {
            [] => {}
            [one] => {
                let _ = write!(header, " -> {one}");
            }
            many => {
                let list: Vec<String> = many.iter().map(ToString::to_string).collect();
                let _ = write!(header, " -> ({})", list.join(", "));
            }
        }
    } else {
        header.push_str("?)");
    }
    header.push_str(" {");
    let mut locals = body.get_locals_reader().map_err(bad)?;
    let line = lifter.push_line(LineKind::Header, header, Vec::new(), &[]);
    lifter.lines[line].depth = 0;
    lifter.lines[line].span = Some((range.start as u32, locals.original_position() as u32));
    let mut next_local = u64::from(params);
    let mut local_total = 0u64;
    for _ in 0..locals.get_count() {
        let start = locals.original_position() as u32;
        let (count, ty) = locals.read().map_err(bad)?;
        let end = locals.original_position() as u32;
        local_total += u64::from(count);
        if count == 0 {
            continue;
        }
        let first = next_local;
        next_local += u64::from(count);
        let text = match count {
            1 => format!("var l{first}: {ty}"),
            2..=4 => {
                let names: Vec<String> = (first..next_local).map(|i| format!("l{i}")).collect();
                format!("var {}: {ty}", names.join(", "))
            }
            _ => format!("var l{first}..l{}: {ty} ({count} locals)", next_local - 1),
        };
        let line = lifter.push_line(LineKind::Header, text, Vec::new(), &[]);
        lifter.lines[line].span = Some((start, end));
    }
    let mut reader = body.get_operators_reader().map_err(bad)?;
    let mut stopped = None;
    let mut message = None;
    let mut next_check = WORK_CHECK;
    while !reader.eof() {
        if lifter.starts.len() >= budget.instructions {
            stopped = Some("instructions");
            message = Some(format!(
                "Instruction limit of {} reached at byte {}; later instructions are not lifted.",
                budget.instructions,
                reader.original_position()
            ));
            break;
        }
        if lifter.over_budget() {
            stopped = Some("lines");
            message = Some(format!(
                "Line budget reached at byte {}; later instructions are not lifted.",
                reader.original_position()
            ));
            break;
        }
        let checkpoint = lifter.starts.len() & 1023 == 0 || lifter.work >= next_check;
        if checkpoint {
            next_check = lifter.work + WORK_CHECK;
        }
        // No deadline: a large function lifts for as long as it takes, and
        // the request that asked for it stops it by going away.
        if checkpoint
            && (cancelled.load(Ordering::Relaxed)
                || budget.work.is_some_and(|work| lifter.work > work))
        {
            stopped = Some("cancelled");
            break;
        }
        let (op, offset) = reader.read_with_offset().map_err(bad)?;
        let index = lifter.starts.len() as u32;
        lifter.starts.push(offset as u32);
        lifter.ends.push(reader.original_position() as u32);
        lifter.step(&op, index)?;
        if lifter.halted {
            stopped = Some("lines");
            message = Some(format!(
                "Line budget reached inside the instruction at byte {offset}; it and later instructions are not completely lifted."
            ));
            break;
        }
    }
    if stopped.is_none() {
        reader.finish().map_err(bad)?;
        if !lifter.ended {
            return Err(Error::protocol(
                "WASM function control structure is unterminated",
            ));
        }
    }
    let count = lifter.starts.len();
    let mut result = lifter.finish(stopped, count);
    if let Some(message) = message {
        result.omissions.insert(0, message);
    }
    Ok((result, u32::try_from(local_total).unwrap_or(u32::MAX)))
}
