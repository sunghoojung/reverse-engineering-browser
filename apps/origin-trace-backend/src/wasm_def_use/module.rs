//! The module context a body is simulated against: types, function
//! declarations, tags, function imports, exports, element references and
//! every code body, read once from the module bytes.
use super::bad;
use crate::error::{Error, Result};
use crate::wasm_stack::ModuleTypes;
use std::collections::HashSet;
use wasmparser::{ElementItems, ExternalKind, FunctionBody, Operator, Parser, Payload, TypeRef};

const MAX_IMPORT_NAME_BYTES: usize = 128;

/// The module context one body is simulated against.
pub struct Module<'a> {
    /// Types, function declarations and tags, which stack effects read.
    pub types: ModuleTypes,
    pub imported_functions: u32,
    /// Module and field names of imported functions, bounded inert text.
    pub imports: Vec<(String, String)>,
    pub bodies: Vec<FunctionBody<'a>>,
    pub exported: HashSet<u32>,
    pub element_functions: HashSet<u32>,
    pub start: Option<u32>,
}

fn bounded(name: &str) -> String {
    let mut text = String::new();
    for character in name.chars().flat_map(char::escape_debug) {
        if text.len() + character.len_utf8() > MAX_IMPORT_NAME_BYTES {
            text.push_str("...");
            break;
        }
        text.push(character);
    }
    text
}

impl<'a> Module<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        let mut module = Module {
            types: ModuleTypes::default(),
            imported_functions: 0,
            imports: Vec::new(),
            bodies: Vec::new(),
            exported: HashSet::new(),
            element_functions: HashSet::new(),
            start: None,
        };
        let mut ended = false;
        for payload in Parser::new(0).parse_all(bytes) {
            match payload.map_err(bad)? {
                Payload::TypeSection(reader) => {
                    for group in reader {
                        module.types.add_rec_group(group.map_err(bad)?);
                    }
                }
                Payload::ImportSection(reader) => {
                    for import in reader {
                        let import = import.map_err(bad)?;
                        match import.ty {
                            TypeRef::Func(ty) => {
                                module.types.add_imported_function(ty);
                                module.imported_functions += 1;
                                module
                                    .imports
                                    .push((bounded(import.module), bounded(import.name)));
                            }
                            TypeRef::Tag(tag) => module.types.add_tag(tag.func_type_idx),
                            _ => {}
                        }
                    }
                }
                Payload::FunctionSection(reader) => {
                    for ty in reader {
                        module.types.add_function(ty.map_err(bad)?);
                    }
                }
                Payload::TagSection(reader) => {
                    for tag in reader {
                        module.types.add_tag(tag.map_err(bad)?.func_type_idx);
                    }
                }
                Payload::ExportSection(reader) => {
                    for export in reader {
                        let export = export.map_err(bad)?;
                        if export.kind == ExternalKind::Func {
                            module.exported.insert(export.index);
                        }
                    }
                }
                Payload::StartSection { func, .. } => module.start = Some(func),
                Payload::ElementSection(reader) => {
                    for element in reader {
                        match element.map_err(bad)?.items {
                            ElementItems::Functions(functions) => {
                                for function in functions {
                                    module.element_functions.insert(function.map_err(bad)?);
                                }
                            }
                            ElementItems::Expressions(_, expressions) => {
                                for expression in expressions {
                                    for op in expression.map_err(bad)?.get_operators_reader() {
                                        if let Operator::RefFunc { function_index } =
                                            op.map_err(bad)?
                                        {
                                            module.element_functions.insert(function_index);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Payload::CodeSectionEntry(body) => module.bodies.push(body),
                Payload::End(_) => ended = true,
                _ => {}
            }
        }
        if !ended {
            return Err(Error::protocol("WASM module ended before its last section"));
        }
        if module.bodies.len() as u64 + module.imported_functions as u64
            != module.types.function_count()
        {
            return Err(Error::protocol(
                "WASM function and code section counts differ",
            ));
        }
        Ok(module)
    }
}
