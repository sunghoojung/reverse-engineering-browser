//! What custom sections declare: producers and target features read up to
//! module-wide limits, the toolchains a producer supports, and source map and
//! external debug info references.
use super::{
    Conclusions, Confidence, Evidence, LABEL_TEXT_BYTES, MAX_FEATURES, MAX_PRODUCERS, Omissions,
    URL_BYTES, WHAT, bounded, module::Custom,
};
use crate::error::{Result, check_cancelled};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;
use wasmparser::{BinaryReader, KnownCustom};

/// Producers names the toolchain declared, mapped to the conclusions they
/// support. A name this table does not know stays in the producers list.
fn producer_toolchain(field: &str, name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    match field {
        "language" => match name.as_str() {
            "rust" => Some("rust"),
            "assemblyscript" => Some("assemblyscript"),
            "go" => Some("go"),
            "tinygo" => Some("tinygo"),
            "zig" => Some("zig"),
            "swift" => Some("swift"),
            "kotlin" => Some("kotlin"),
            "dart" => Some("dart"),
            text if text == "c"
                || text.starts_with("c++")
                || text.starts_with("c8")
                || text.starts_with("c9")
                || text.starts_with("c1")
                || text.starts_with("c2") =>
            {
                Some("c_cpp")
            }
            _ => None,
        },
        "processed-by" => match name.as_str() {
            "rustc" => Some("rust"),
            "clang" => Some("clang"),
            "wasm-bindgen" => Some("wasm_bindgen"),
            "wasm-opt" | "binaryen" => Some("binaryen"),
            "emscripten" => Some("emscripten"),
            "tinygo" => Some("tinygo"),
            "lld" | "wasm-ld" => Some("llvm_wasm_ld"),
            "swiftc" => Some("swift"),
            "dart2wasm" => Some("dart"),
            "kotlin" => Some("kotlin"),
            "assemblyscript" => Some("assemblyscript"),
            "go" => Some("go"),
            text if text.starts_with("wit-component") || text.starts_with("wit-bindgen") => {
                Some("component_model")
            }
            _ => None,
        },
        "sdk" => (name == "emscripten").then_some("emscripten"),
        _ => None,
    }
}

pub(super) fn custom_conclusions(custom: &Custom<'_>, conclusions: &mut Conclusions) {
    use Confidence::{High, Medium};
    let shown = bounded(custom.name, LABEL_TEXT_BYTES);
    let detail = format!("custom section {shown}");
    let id = match custom.name {
        "target_features" => Some(("llvm_wasm_ld", Medium)),
        "linking" => Some(("llvm_object", High)),
        name if name.starts_with("reloc.") => Some(("llvm_object", High)),
        "dylink" | "dylink.0" => Some(("llvm_wasm_ld", Medium)),
        "emscripten_metadata" => Some(("emscripten", High)),
        "go:buildid" | "go.buildid" => Some(("go", High)),
        "__wasm_bindgen_unstable" => Some(("wasm_bindgen", High)),
        name if name.starts_with("component-type") => Some(("component_model", High)),
        _ => None,
    };
    if let Some((id, confidence)) = id {
        conclusions.add(
            id,
            confidence,
            Evidence {
                source: "custom_section",
                byte_offset: custom.data_offset,
                detail,
                function_index: None,
            },
        );
    }
}

/// A length-prefixed string custom section (`sourceMappingURL`,
/// `external_debug_info`).
pub(super) fn custom_string(custom: &Custom<'_>) -> Option<String> {
    let mut reader = BinaryReader::new(custom.data, custom.data_offset);
    reader
        .read_unlimited_string()
        .ok()
        .map(|text| bounded(text, URL_BYTES))
}

/// Rows the producers and target_features sections contribute, kept up to
/// module-wide limits however many sections declare them. Past its limit a
/// target_features section is not read at all; producers are still read,
/// because a later entry can still name the toolchain.
#[derive(Default)]
pub(super) struct Declared {
    pub(super) producers: Vec<Value>,
    pub(super) features: Vec<Value>,
    pub(super) producers_cut: bool,
    pub(super) features_cut: bool,
    /// Producer values read, polled for cancellation.
    values_read: usize,
}

pub(super) fn target_features(
    custom: &Custom<'_>,
    declared: &mut Declared,
    omissions: &mut Omissions,
) {
    if declared.features.len() >= MAX_FEATURES {
        declared.features_cut = true;
        return;
    }
    let mut reader = BinaryReader::new(custom.data, custom.data_offset);
    let Ok(count) = reader.read_var_u32() else {
        omissions.push("A target_features section is malformed; it was not read.");
        return;
    };
    for _ in 0..count {
        if declared.features.len() >= MAX_FEATURES {
            declared.features_cut = true;
            return;
        }
        let offset = reader.original_position();
        let (Ok(prefix), Ok(name)) = (reader.read_u8(), reader.read_string()) else {
            omissions
                .push("A target_features section is malformed; its later features were not read.");
            return;
        };
        declared.features.push(json!({"prefix":(prefix as char).to_string(),"name":bounded(name, LABEL_TEXT_BYTES),"byte_offset":offset}));
    }
}

/// Reads one producers section.
pub(super) fn producers(
    custom: &Custom<'_>,
    conclusions: &mut Conclusions,
    declared: &mut Declared,
    omissions: &mut Omissions,
    cancelled: &AtomicBool,
) -> Result<()> {
    let Some(KnownCustom::Producers(reader)) = &custom.known else {
        return Ok(());
    };
    for field in reader.clone().into_iter_with_offsets() {
        let Ok((_, field)) = field else {
            omissions.push("A producers section is malformed; its later fields were not read.");
            return Ok(());
        };
        for value in field.values.into_iter_with_offsets() {
            declared.values_read += 1;
            if declared.values_read.is_multiple_of(4096) {
                check_cancelled(cancelled, WHAT)?;
            }
            let Ok((offset, value)) = value else {
                omissions.push("A producers section is malformed; its later values were not read.");
                return Ok(());
            };
            let name = bounded(value.name, LABEL_TEXT_BYTES);
            let version = bounded(value.version, LABEL_TEXT_BYTES);
            if let Some(id) = producer_toolchain(field.name, value.name) {
                conclusions.add(
                    id,
                    Confidence::High,
                    Evidence {
                        source: "producers",
                        byte_offset: offset,
                        detail: format!(
                            "{}: {name}{}",
                            bounded(field.name, 32),
                            if version.is_empty() {
                                String::new()
                            } else {
                                format!(" {version}")
                            }
                        ),
                        function_index: None,
                    },
                );
            }
            if declared.producers.len() < MAX_PRODUCERS {
                declared.producers.push(json!({"field":bounded(field.name, 32),"name":name,"version":version,"byte_offset":offset}));
            } else {
                declared.producers_cut = true;
            }
        }
    }
    Ok(())
}
