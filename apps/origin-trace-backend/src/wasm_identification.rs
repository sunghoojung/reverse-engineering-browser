//! Static library identification for one captured module: which toolchain
//! and runtime built it, which functions are well-known glue, runtime or libc
//! code, and where known cryptographic and encoding constants sit.
//!
//! Every conclusion lists the exact bytes it rests on (a section, an import,
//! an export, a name or a constant, each with its module byte offset) and a
//! confidence. Nothing is concluded from absence: a module without a
//! producers section is not "not Rust", it is unlabeled. Suggestions are
//! analyzer output kept apart from captured names and from analyst names, and
//! the module is never executed. Raw evidence is not changed.
mod custom;
mod labels;
mod matches;
mod module;
mod scan;
mod symbols;
#[cfg(test)]
mod tests;

use crate::{
    count_text::plural,
    error::{Error, Result, check_cancelled},
    wasm_constants, wasm_graph,
};
use custom::{Declared, custom_conclusions, custom_string, producers, target_features};
use labels::Labeler;
use matches::{Candidates, cluster, merge_segments, suppress_data};
use module::read_module;
use scan::scan_functions;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use wasmparser::ExternalKind;

/// What a cancelled request names.
const WHAT: &str = "WASM identification";
/// Whole reports kept by module SHA-256, so paging the suggestions of one
/// module identifies it once.
const CACHED_REPORTS: usize = 4;
const MAX_CONCLUSIONS: usize = 32;
const MAX_EVIDENCE: usize = 8;
const MAX_PRODUCERS: usize = 16;
const MAX_FEATURES: usize = 32;
const MAX_CUSTOM_SECTIONS: usize = 32;
/// The longest list a page carries: producers, features and custom sections.
const MAX_LISTED: usize = 32;
const MAX_SUGGESTIONS_PER_FUNCTION: usize = 4;
pub const SUGGESTION_PAGE: usize = 1024;
const MAX_MATCHES: usize = 64;
const MAX_REFERENCES: usize = 4;
const MAX_SITES: usize = 4;
const MAX_MATCH_SEGMENTS: usize = 8;
/// Bytes of a data match returned as `hex`. They are captured content, which
/// `reb-api mcp` withholds without `--allow-content`; the match identity is the
/// offsets and counts.
const MATCH_PREVIEW_BYTES: usize = 64;
/// One page of the report, pretty-printed, stays inside the 131,072-byte MCP
/// inline limit with room for the artifact identity. Everything but the
/// suggestions is held to `FIXED_BYTES`, trimmed further when it would not
/// fit, and suggestion rows fill the rest.
const PAGE_BYTES: usize = 126_000;
const FIXED_BYTES: usize = 96_000;
/// Captured text inside a label stays short enough that a read-only result,
/// which omits strings over 160 characters, keeps the whole label.
const LABEL_TEXT_BYTES: usize = 96;
const URL_BYTES: usize = 512;

fn bad(error: wasmparser::BinaryReaderError) -> Error {
    Error::protocol(format!("WASM decoding failed: {error}"))
}

/// Escaped, single-line, bounded text of at most `limit` bytes.
fn bounded(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for character in text.chars().flat_map(char::escape_debug) {
        if out.len() + character.len_utf8() > limit {
            out.push_str("...");
            break;
        }
        out.push(character);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Confidence {
    Low,
    Medium,
    High,
}

impl Confidence {
    fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

struct Toolchain {
    id: &'static str,
    label: &'static str,
    kind: &'static str,
}

#[rustfmt::skip]
const TOOLCHAINS: [Toolchain; 20] = [
    Toolchain { id: "rust", label: "Rust", kind: "language" },
    Toolchain { id: "c_cpp", label: "C or C++", kind: "language" },
    Toolchain { id: "clang", label: "clang (LLVM)", kind: "compiler" },
    Toolchain { id: "llvm_wasm_ld", label: "LLVM wasm-ld", kind: "linker" },
    Toolchain { id: "llvm_object", label: "Unlinked LLVM object file", kind: "linker" },
    Toolchain { id: "emscripten", label: "Emscripten", kind: "runtime" },
    Toolchain { id: "wasm_bindgen", label: "wasm-bindgen", kind: "bindings" },
    Toolchain { id: "wasi", label: "WASI preview 1", kind: "system_interface" },
    Toolchain { id: "wasi_libc", label: "wasi-libc", kind: "runtime" },
    Toolchain { id: "go", label: "Go (js/wasm ABI, gc or TinyGo)", kind: "language" },
    Toolchain { id: "tinygo", label: "TinyGo", kind: "compiler" },
    Toolchain { id: "assemblyscript", label: "AssemblyScript", kind: "language" },
    Toolchain { id: "dotnet", label: ".NET (Mono WebAssembly runtime)", kind: "runtime" },
    Toolchain { id: "kotlin", label: "Kotlin/Wasm", kind: "language" },
    Toolchain { id: "dart", label: "Dart (dart2wasm)", kind: "language" },
    Toolchain { id: "swift", label: "Swift (SwiftWasm)", kind: "language" },
    Toolchain { id: "zig", label: "Zig", kind: "language" },
    Toolchain { id: "binaryen", label: "Binaryen (wasm-opt)", kind: "optimizer" },
    Toolchain { id: "asyncify", label: "Binaryen Asyncify", kind: "runtime" },
    Toolchain { id: "component_model", label: "WebAssembly component tooling (wit-bindgen, wit-component)", kind: "bindings" },
];

/// One piece of evidence: what was read and where.
#[derive(Clone)]
struct Evidence {
    source: &'static str,
    byte_offset: usize,
    detail: String,
    function_index: Option<u32>,
}

impl Evidence {
    fn json(&self) -> Value {
        json!({"record":self.source,"byte_offset":self.byte_offset,"detail":self.detail,
            "function_index":self.function_index})
    }
}

/// One toolchain's strongest confidence, the evidence kept with its own
/// strength, and the count of every piece of evidence seen.
type Conclusion = (Confidence, Vec<(Confidence, Evidence)>, usize);

#[derive(Default)]
struct Conclusions {
    by_id: BTreeMap<&'static str, Conclusion>,
}

impl Conclusions {
    fn add(&mut self, id: &'static str, confidence: Confidence, evidence: Evidence) {
        let entry = self
            .by_id
            .entry(id)
            .or_insert_with(|| (confidence, Vec::new(), 0));
        entry.0 = entry.0.max(confidence);
        entry.2 += 1;
        // Strong evidence displaces weak evidence once the list is full, so
        // a capped list never hides the reason for the confidence it reports.
        if entry.1.len() < MAX_EVIDENCE {
            entry.1.push((confidence, evidence));
        } else if let Some(weakest) = entry
            .1
            .iter()
            .enumerate()
            .filter(|(_, (kept, _))| *kept < confidence)
            .min_by_key(|(_, (kept, _))| *kept)
            .map(|(index, _)| index)
        {
            entry.1[weakest] = (confidence, evidence);
        }
    }
}

/// A suggested label for one function.
struct Suggestion {
    function: u32,
    label: String,
    category: &'static str,
    library: &'static str,
    confidence: Confidence,
    source: &'static str,
    byte_offset: usize,
}

/// Omissions in first-seen order, each once with how often it happened, so a
/// module of 65,536 malformed sections yields one line, not 65,536.
#[derive(Clone, Default)]
struct Omissions(Vec<(String, usize)>);

impl Omissions {
    fn push(&mut self, text: impl Into<String>) {
        let text = text.into();
        match self.0.iter_mut().find(|(known, _)| *known == text) {
            Some((_, count)) => *count += 1,
            None => self.0.push((text, 1)),
        }
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn render(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(text, count)| match count {
                1 => text.clone(),
                count => format!("{text} ({count} times)"),
            })
            .collect()
    }
}

/// One page of the identification report for one stored artifact. A
/// module of any size is identified whole, with no deadline: the work stops
/// only when `cancelled` is set, because the request went away. The whole
/// report is kept by the module's SHA-256, so later pages only cut rows.
pub fn load(
    root: &Path,
    id: &str,
    offset: usize,
    limit: usize,
    cancelled: &AtomicBool,
) -> Result<Value> {
    static REPORTS: Mutex<Vec<(String, Arc<Report>)>> = Mutex::new(Vec::new());
    let artifact = wasm_graph::artifact(root, id)?;
    let key = artifact.sha256.as_str().unwrap_or_default().to_owned();
    let cached = REPORTS.lock().ok().and_then(|reports| {
        reports
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, report)| report.clone())
    });
    let report = match cached {
        Some(report) => report,
        None => {
            let report = Arc::new(Report::build(&artifact.bytes, cancelled)?);
            if let Ok(mut reports) = REPORTS.lock() {
                reports.retain(|(k, _)| *k != key);
                reports.push((key, report.clone()));
                if reports.len() > CACHED_REPORTS {
                    reports.remove(0);
                }
            }
            report
        }
    };
    let mut document = report.page(offset, limit)?;
    document["artifact_id"] = artifact.artifact_id;
    document["sha256"] = artifact.sha256;
    Ok(document)
}

/// The size reb-api mcp checks: it inlines a result only when both its
/// compact and its pretty-printed text fit the limit, and pretty is never
/// the smaller.
fn serialized(value: &Value) -> usize {
    serde_json::to_string_pretty(value).map_or(usize::MAX, |text| text.len())
}

/// Builds the report. `offset` and `limit` page the suggestion rows only;
/// every other part is whole on every page, held to `FIXED_BYTES`.
pub fn identify(bytes: &[u8], offset: usize, limit: usize) -> Result<Value> {
    Report::build(bytes, &AtomicBool::new(false))?.page(offset, limit)
}

/// A whole report: the part every page repeats, laid out once, and every
/// suggestion, which pages cut into rows.
struct Report {
    document: Value,
    document_bytes: usize,
    suggestions: Vec<Suggestion>,
}

impl Report {
    /// Reading, labeling, both scans and the merge all poll `cancelled`.
    fn build(bytes: &[u8], cancelled: &AtomicBool) -> Result<Self> {
        identify_whole(bytes, cancelled)
    }

    /// Suggestion rows fill what the page budget leaves; at least one row is
    /// returned so paging always advances. A row pretty-prints as nine lines
    /// three levels deep, six spaces more indented than on its own, plus its
    /// separator.
    fn page(&self, offset: usize, limit: usize) -> Result<Value> {
        let suggestions = &self.suggestions;
        if offset > suggestions.len() {
            return Err(Error::bad("row_offset exceeds the suggestion count"));
        }
        let mut document = self.document.clone();
        let mut room = PAGE_BYTES.saturating_sub(self.document_bytes);
        let mut window = Vec::new();
        for entry in suggestions.iter().skip(offset).take(limit) {
            let row = json!([
                entry.function,
                entry.label,
                entry.category,
                entry.library,
                entry.confidence.name(),
                entry.source,
                entry.byte_offset
            ]);
            let size = serialized(&row) + 9 * 6 + 2;
            if !window.is_empty() && size > room {
                break;
            }
            room = room.saturating_sub(size);
            window.push(row);
        }
        let place = |document: &mut Value, window: &[Value]| {
            let next = offset + window.len();
            document["functions"]["suggestion_window"] = json!({"offset":offset,"rows":window.len(),
                "total_rows":suggestions.len(),"next_offset":if next < suggestions.len() {json!(next)} else {Value::Null}});
            document["functions"]["suggestions"] = Value::Array(window.to_vec());
        };
        place(&mut document, &window);
        // The estimate is checked against the page itself: rows come off the
        // end until it fits, always leaving one.
        while window.len() > 1 && serialized(&document) > PAGE_BYTES {
            let cut = (window.len() / 16).max(1);
            window.truncate(window.len() - cut);
            place(&mut document, &window);
        }
        Ok(document)
    }
}

fn identify_whole(bytes: &[u8], cancelled: &AtomicBool) -> Result<Report> {
    let module = read_module(bytes, cancelled)?;
    let mut omissions = module.omissions.clone();
    let mut conclusions = Conclusions::default();

    let mut declared = Declared::default();
    let mut source_map = Value::Null;
    let mut debug_info = Value::Null;
    let mut custom_rows = Vec::new();
    for custom in &module.customs {
        check_cancelled(cancelled, WHAT)?;
        custom_conclusions(custom, &mut conclusions);
        match custom.name {
            "producers" => producers(
                custom,
                &mut conclusions,
                &mut declared,
                &mut omissions,
                cancelled,
            )?,
            "target_features" => target_features(custom, &mut declared, &mut omissions),
            "sourceMappingURL" => {
                source_map = json!({"url":custom_string(custom),"byte_offset":custom.data_offset});
            }
            "external_debug_info" => {
                debug_info = json!({"url":custom_string(custom),"byte_offset":custom.data_offset});
            }
            _ => {}
        }
        if custom_rows.len() < MAX_CUSTOM_SECTIONS {
            custom_rows.push(json!({"name":bounded(custom.name, LABEL_TEXT_BYTES),"byte_offset":custom.data_offset,
                "byte_end":custom.end,"bytes":custom.data.len()}));
        }
    }
    if module.customs.len() > MAX_CUSTOM_SECTIONS {
        omissions.push(format!(
            "Custom section limit of {MAX_CUSTOM_SECTIONS} reached; {} not listed.",
            plural(
                module.customs.len() - MAX_CUSTOM_SECTIONS,
                "later custom section is",
                "later custom sections are"
            )
        ));
    }
    if declared.producers_cut {
        omissions.push(format!(
            "Producer limit of {MAX_PRODUCERS} reached; later producers are read for conclusions, not listed."
        ));
    }
    if declared.features_cut {
        omissions.push(format!(
            "Target feature limit of {MAX_FEATURES} reached; later features are not listed."
        ));
    }
    let producer_rows = declared.producers;
    let feature_rows = declared.features;

    let cpp_declared = conclusions
        .by_id
        .get("c_cpp")
        .is_some_and(|(confidence, ..)| *confidence == Confidence::High);
    let mut labeler = Labeler {
        suggestions: Vec::new(),
        per_function: HashMap::new(),
        beyond_per_function: 0,
        cpp_declared,
        conclusions: &mut conclusions,
    };
    let records = module.imports.len() + module.exports.len() + module.names.len();
    for position in 0..records {
        if position.is_multiple_of(4096) {
            check_cancelled(cancelled, WHAT)?;
        }
        if let Some(import) = module.imports.get(position) {
            labeler.import(import);
        } else if let Some(export) = module.exports.get(position - module.imports.len()) {
            let function = (export.kind == ExternalKind::Func).then_some(export.index);
            labeler.symbol(export.name, function, "export", export.offset);
        } else {
            let (index, name, offset) =
                module.names[position - module.imports.len() - module.exports.len()];
            labeler.symbol(name, Some(index), "name", offset);
        }
    }
    if labeler.beyond_per_function > 0 {
        omissions.push(format!(
            "Per-function label limit of {MAX_SUGGESTIONS_PER_FUNCTION} reached; {} counted, not listed.",
            plural(labeler.beyond_per_function, "further label is", "further labels are")
        ));
    }
    let labeled_functions = labeler.per_function.len();
    let mut suggestions = labeler.suggestions;
    suggestions.sort_by_key(|entry| entry.function);
    let suggestion_total = suggestions.len();

    // Data first: immediates look for references to the tables it finds.
    let mut candidates = Candidates::default();
    let data_bytes: usize = module
        .segments
        .iter()
        .map(|segment| segment.data.len())
        .sum();
    let mut data_scanned = 0usize;
    for segment in &module.segments {
        let scan =
            wasm_constants::scan_data(segment.data, &mut || cancelled.load(Ordering::Relaxed));
        data_scanned += scan.scanned;
        check_cancelled(cancelled, WHAT)?;
        cluster(scan.runs, segment, cancelled, &mut candidates)?;
    }
    let (merged, separate) = merge_segments(std::mem::take(&mut candidates.kept));
    if separate > 0 {
        omissions.push(format!(
            "A table spans more than {MAX_MATCH_SEGMENTS} segments; {}.",
            plural(
                separate,
                "later part is listed as a separate match",
                "later parts are listed as separate matches"
            )
        ));
    }
    let mut data_matches = suppress_data(merged, cancelled)?;
    let scan = scan_functions(
        bytes,
        module.imported_functions,
        &mut data_matches,
        cancelled,
        &mut candidates,
    )?;
    let mut matches = data_matches;
    matches.extend(candidates.kept);
    // Complete and larger matches first, so a cut keeps the strongest.
    matches.sort_by_key(|entry| {
        (
            !entry.complete(),
            std::cmp::Reverse(entry.matched()),
            entry.location != "data",
            entry.byte_offset,
        )
    });
    let match_total = matches.len();
    let complete_matches = matches.iter().filter(|entry| entry.complete()).count();

    let mut ordered = conclusions.by_id.into_iter().collect::<Vec<_>>();
    ordered.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.2.cmp(&a.1.2)));
    ordered.truncate(MAX_CONCLUSIONS);
    // Strongest evidence first, so the summary chip and any trimmed list keep
    // the reason for the confidence a conclusion reports.
    for (_, (_, evidence, _)) in ordered.iter_mut() {
        evidence.sort_by_key(|(strength, _)| std::cmp::Reverse(*strength));
    }
    let toolchain_labels = ordered
        .iter()
        .filter(|(_, (confidence, ..))| *confidence != Confidence::Low)
        .map(|(id, _)| tool_label(id))
        .collect::<Vec<_>>();

    // The fixed part at decreasing detail until it fits its budget: evidence
    // per conclusion, listed sections and the references and sites per match.
    let levels = [
        (MAX_EVIDENCE, MAX_LISTED, MAX_REFERENCES),
        (2, 8, 2),
        (1, 2, 1),
    ];
    let mut document = Value::Null;
    for (level, (evidence_limit, list_limit, detail_limit)) in levels.into_iter().enumerate() {
        let conclusion_rows = ordered
            .iter()
            .map(|(id, (confidence, evidence, count))| {
                let toolchain = TOOLCHAINS.iter().find(|tool| tool.id == *id).expect("known toolchain");
                let kept = &evidence[..evidence.len().min(evidence_limit)];
                json!({"id":id,"label":toolchain.label,"kind":toolchain.kind,
                    "confidence":confidence.name(),"evidence_count":count,"evidence_truncated":*count > kept.len(),
                    "evidence":kept.iter().map(|(strength, item)| {
                        let mut row = item.json();
                        row["confidence"] = json!(strength.name());
                        row
                    }).collect::<Vec<_>>()})
            })
            .collect::<Vec<_>>();
        let list = |rows: &[Value]| rows[..rows.len().min(list_limit)].to_vec();
        let mut level_omissions = omissions.clone();
        if level > 0 {
            level_omissions.push(format!(
                "Report trimmed to fit one page: at most {evidence_limit} evidence items per conclusion, {list_limit} listed producers, features and custom sections, and {detail_limit} references or sites per match."
            ));
        }
        let match_limit = if level == 0 {
            MAX_MATCHES
        } else {
            MAX_MATCHES >> level
        };
        let listed = matches.len().min(match_limit);
        if matches.len() > listed {
            level_omissions.push(format!(
                "Constant match limit of {listed} reached; {} later matches are counted, not listed.",
                matches.len() - listed
            ));
        }
        document = json!({
            "schema":"wasm-identification-v1","artifact_id":null,"sha256":null,"byte_size":bytes.len(),
            "status":if level_omissions.is_empty() {"complete"} else {"partial"},
            "evidence":"static_identification",
            "summary":{"toolchains":toolchain_labels,"labeled_functions":labeled_functions,
                "suggestions":suggestion_total,"constant_matches":match_total,"complete_constant_matches":complete_matches},
            "toolchain":{"conclusions":conclusion_rows,"producers":list(&producer_rows),"target_features":list(&feature_rows),
                "source_mapping_url":source_map,"external_debug_info":debug_info,"custom_sections":list(&custom_rows),
                "name_section":{"present":module.name_section.is_some(),"byte_offset":module.name_section,
                    "module_name":module.module_name.map(|(name, _)| bounded(name, LABEL_TEXT_BYTES)),
                    "function_names":module.names.len()}},
            "functions":{"imported_functions":module.imported_functions,"defined_functions":module.defined_functions,
                "labeled_functions":labeled_functions,
                "suggestion_fields":["function_index","label","category","library","confidence","source","byte_offset"],
                "suggestions":[],
                "suggestion_window":{"offset":0,"rows":0,"total_rows":suggestions.len(),"next_offset":null}},
            "constants":{"matches":matches.iter().take(match_limit)
                .map(|entry| entry.json(bytes, detail_limit, detail_limit)).collect::<Vec<_>>()},
            "coverage":{"data_segments":module.segments.len(),"data_bytes":data_bytes,"data_bytes_scanned":data_scanned,
                "data_scan_complete":data_scanned == data_bytes,"functions_scanned":scan.functions_scanned,
                "immediates_scanned":scan.immediates},
            "omissions":level_omissions.render(),
            "limits":{"max_conclusions":MAX_CONCLUSIONS,
                "max_evidence_per_conclusion":MAX_EVIDENCE,"suggestion_page":SUGGESTION_PAGE,
                "max_suggestions_per_function":MAX_SUGGESTIONS_PER_FUNCTION,"max_constant_matches":MAX_MATCHES,
                "max_references_per_match":MAX_REFERENCES,"max_sites_per_match":MAX_SITES,"match_preview_bytes":MATCH_PREVIEW_BYTES,
                "max_label_text_bytes":LABEL_TEXT_BYTES,
                "page_bytes":PAGE_BYTES,"fixed_bytes":FIXED_BYTES},
            "notice":"Static identification only. Labels and toolchain conclusions are analyzer suggestions from the cited bytes, never captured or analyst names; a constant match shows the values are present, not that an algorithm runs; an address reference is an immediate naming a matched table's start or a load offset inside it, not an observed load. Nothing is concluded from absence."
        });
        if serialized(&document) <= FIXED_BYTES {
            break;
        }
    }

    let document_bytes = serialized(&document);
    Ok(Report {
        document,
        document_bytes,
        suggestions,
    })
}

fn tool_label(id: &str) -> &'static str {
    TOOLCHAINS
        .iter()
        .find(|tool| tool.id == id)
        .map_or("", |tool| tool.label)
}
