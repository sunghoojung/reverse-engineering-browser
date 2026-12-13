//! One read of the module: every import, export, data segment, custom section
//! and function body kept as a record that borrows its bytes, with what could
//! not be read counted as omissions.
use super::{Omissions, WHAT, bad};
use crate::error::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use wasmparser::{
    DataKind, Encoding as BinaryEncoding, ExternalKind, KnownCustom, Name, Operator, Parser,
    Payload, TypeRef,
};

pub(super) struct Import<'a> {
    pub(super) module: &'a str,
    pub(super) name: &'a str,
    pub(super) offset: usize,
    pub(super) function: Option<u32>,
}

pub(super) struct Export<'a> {
    pub(super) name: &'a str,
    pub(super) kind: ExternalKind,
    pub(super) index: u32,
    pub(super) offset: usize,
}

pub(super) struct Segment<'a> {
    pub(super) index: u32,
    pub(super) data: &'a [u8],
    pub(super) data_offset: usize,
    pub(super) address: Option<u64>,
}

pub(super) struct Custom<'a> {
    pub(super) name: &'a str,
    pub(super) data: &'a [u8],
    pub(super) data_offset: usize,
    pub(super) end: usize,
    pub(super) known: Option<KnownCustom<'a>>,
}

pub(super) struct Module<'a> {
    pub(super) imports: Vec<Import<'a>>,
    pub(super) exports: Vec<Export<'a>>,
    pub(super) names: Vec<(u32, &'a str, usize)>,
    pub(super) module_name: Option<(&'a str, usize)>,
    pub(super) name_section: Option<usize>,
    pub(super) customs: Vec<Custom<'a>>,
    pub(super) defined_functions: usize,
    pub(super) imported_functions: u32,
    pub(super) segments: Vec<Segment<'a>>,
    pub(super) omissions: Omissions,
}

/// Every record of the module is kept: a record borrows its text from the
/// module bytes, so millions of names cost a few words each.
pub(super) fn read_module<'a>(bytes: &'a [u8], cancelled: &AtomicBool) -> Result<Module<'a>> {
    if bytes.is_empty() {
        return Err(Error::protocol("The WASM module is empty"));
    }
    let mut module = Module {
        imports: Vec::new(),
        exports: Vec::new(),
        names: Vec::new(),
        module_name: None,
        name_section: None,
        customs: Vec::new(),
        defined_functions: 0,
        imported_functions: 0,
        segments: Vec::new(),
        omissions: Omissions::default(),
    };
    let mut ended = false;
    let mut read = 0usize;
    // Polled every 4096 records of any kind, so a million tiny records stop
    // soon after the request is cancelled.
    let mut expired = || {
        read += 1;
        read.is_multiple_of(4096) && cancelled.load(Ordering::Relaxed)
    };
    for payload in Parser::new(0).parse_all(bytes) {
        match payload.map_err(bad)? {
            Payload::Version {
                num: 1,
                encoding: BinaryEncoding::Module,
                ..
            } => {}
            Payload::Version { .. } => {
                return Err(Error::protocol(
                    "Only WASM core module version 1 is supported",
                ));
            }
            Payload::ImportSection(reader) => {
                for entry in reader.into_iter_with_offsets() {
                    if expired() {
                        return Err(Error::cancelled(WHAT));
                    }
                    let (offset, import) = entry.map_err(bad)?;
                    let function = if matches!(import.ty, TypeRef::Func(_)) {
                        let index = module.imported_functions;
                        module.imported_functions += 1;
                        Some(index)
                    } else {
                        None
                    };
                    let item = Import {
                        module: import.module,
                        name: import.name,
                        offset,
                        function,
                    };
                    module.imports.push(item);
                }
            }
            Payload::ExportSection(reader) => {
                for entry in reader.into_iter_with_offsets() {
                    if expired() {
                        return Err(Error::cancelled(WHAT));
                    }
                    let (offset, export) = entry.map_err(bad)?;
                    let item = Export {
                        name: export.name,
                        kind: export.kind,
                        index: export.index,
                        offset,
                    };
                    module.exports.push(item);
                }
            }
            // Bodies are read again by the immediate scan, so none is kept.
            Payload::CodeSectionEntry(_) => {
                module.defined_functions += 1;
                if expired() {
                    return Err(Error::cancelled(WHAT));
                }
            }
            Payload::DataSection(reader) => {
                for entry in reader.into_iter() {
                    if expired() {
                        return Err(Error::cancelled(WHAT));
                    }
                    let entry = entry.map_err(bad)?;
                    let address = match &entry.kind {
                        DataKind::Active { offset_expr, .. } => {
                            match offset_expr.get_operators_reader().read() {
                                Ok(Operator::I32Const { value }) => Some(u64::from(value as u32)),
                                Ok(Operator::I64Const { value }) => Some(value as u64),
                                _ => None,
                            }
                        }
                        DataKind::Passive => None,
                    };
                    let item = Segment {
                        index: module.segments.len() as u32,
                        data: entry.data,
                        data_offset: entry.range.end - entry.data.len(),
                        address,
                    };
                    module.segments.push(item);
                }
            }
            Payload::CustomSection(reader) => {
                let known = reader.as_known();
                if let KnownCustom::Name(section) = &known {
                    module.name_section = Some(reader.data_offset());
                    for subsection in section.clone() {
                        match subsection {
                            Ok(Name::Module { name, name_range }) => {
                                module.module_name = Some((name, name_range.start));
                            }
                            Ok(Name::Function(map)) => {
                                for naming in map.into_iter_with_offsets() {
                                    if expired() {
                                        return Err(Error::cancelled(WHAT));
                                    }
                                    match naming {
                                        Ok((offset, naming)) => {
                                            let item = (naming.index, naming.name, offset);
                                            module.names.push(item);
                                        }
                                        Err(_) => {
                                            module.omissions.push(
                                                "The name section's function names are malformed; later names were not read.",
                                            );
                                            break;
                                        }
                                    }
                                }
                            }
                            Ok(_) => {}
                            // The name section is advisory: a malformed one
                            // never fails a report built from the rest.
                            Err(_) => {
                                module.omissions.push(
                                    "The name section is malformed; later subsections were not read.",
                                );
                                break;
                            }
                        }
                    }
                }
                if expired() {
                    return Err(Error::cancelled(WHAT));
                }
                let item = Custom {
                    name: reader.name(),
                    data: reader.data(),
                    data_offset: reader.data_offset(),
                    end: reader.range().end,
                    known: match known {
                        KnownCustom::Producers(_) => Some(known),
                        _ => None,
                    },
                };
                module.customs.push(item);
            }
            Payload::End(_) => ended = true,
            _ => {}
        }
    }
    if !ended {
        module
            .omissions
            .push("Module traversal stopped before its end.");
    }
    Ok(module)
}
