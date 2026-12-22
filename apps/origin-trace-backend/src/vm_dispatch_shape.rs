//! Structural dispatch-site classification, contract
//! `vm-dispatch-classification-v1`.
//!
//! Every record answers three questions before any opcode or decode logic
//! runs: how control picks the next handler (`dispatch_kind`), where the
//! selector value comes from (`selector_source`), and whether the dispatch is
//! re-derived each loop iteration or fires once per invocation (`repeats`).
//! A record is interpretation of stored bytes: `confidence` is always
//! `structural`. It never rewrites captured evidence and never raises a tier.
//!
//! Only `repeats=loop` with a cursor-like selector is an interpreter
//! candidate. A `once` dispatch on a call argument is a multiplexer: its
//! arms or constants route one call to one function and are not opcodes.
// Contract registry exercised against every embedded schema and the real UI.
#[cfg(test)]
pub(crate) const OMISSION_REASONS: &[&str] = &[
    "classification-work-limit",
    "classification-trace-limit",
    "classification-region-limit",
    "classification-unavailable",
    "parse-failed",
    "analysis-worker-failed",
    "handler-binding-unproven",
];

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

#[path = "vm_dispatch_shape/facts.rs"]
mod facts;
#[path = "vm_dispatch_shape/intervals.rs"]
mod intervals;
#[path = "vm_dispatch_shape_js.rs"]
pub(crate) mod javascript;
#[path = "vm_dispatch_shape/meter.rs"]
mod meter;
#[path = "vm_dispatch_shape/module.rs"]
mod module;
#[path = "vm_dispatch_shape/render.rs"]
mod render;
#[path = "vm_dispatch_shape/repeats.rs"]
mod repeats;
#[path = "vm_dispatch_shape/trace.rs"]
mod trace;

pub(crate) use intervals::Intervals;
pub(crate) use meter::{Memory, Meter};
pub(crate) use module::wasm;

pub(crate) const CLASSIFICATION_VERSION: u32 = 1;
const MAX_TRACE_DEPTH: u8 = 16;
const MAX_EXPRESSION_CHARS: usize = 160;
/// Fewer equality tests are ordinary branching, not a selector ladder.
pub(crate) const MIN_COMPARE_ARMS: usize = 3;
/// Matching slots listed on each `call_indirect` site; `matching_slot_count`
/// counts them all. Every site with the same table and type shares one set,
/// listed whole once in `indirect_tables`: a whole copy on each site would
/// grow the document with sites times slots, quadratic in the module.
const MAX_LISTED_SLOTS: usize = 32;
/// Alternative reaching sources kept per local, after merging alternatives
/// that differ only in where a constant or handler value was written.
/// Exceeding it makes the site an honest, counted unknown.
const MAX_ALTERNATIVES: usize = 16;
/// Logical trace steps for one selector query. Memo hits replay what a fresh
/// computation would spend, so a query's result never depends on order.
const MAX_QUERY_STEPS: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Kind {
    SwitchOnValue,
    HandlerTable,
    CompareChain,
    ExportPerRole,
    Threaded,
    /// Reserved: a dispatch whose selection mechanism is not recognized.
    Unknown,
}

impl Kind {
    const ALL: [Kind; 6] = [
        Kind::SwitchOnValue,
        Kind::HandlerTable,
        Kind::CompareChain,
        Kind::ExportPerRole,
        Kind::Threaded,
        Kind::Unknown,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::SwitchOnValue => "switch_on_value",
            Self::HandlerTable => "handler_table",
            Self::CompareChain => "compare_chain",
            Self::ExportPerRole => "export_per_role",
            Self::Threaded => "threaded",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Source {
    CursorIndex,
    CursorPointer,
    FrameSlot,
    CallArgument,
    HandlerAddress,
    Constant,
    Unknown,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::CursorIndex => "cursor_index",
            Self::CursorPointer => "cursor_pointer",
            Self::FrameSlot => "frame_slot",
            Self::CallArgument => "call_argument",
            Self::HandlerAddress => "handler_address",
            Self::Constant => "constant",
            Self::Unknown => "unknown",
        }
    }
    fn cursor_like(self) -> bool {
        matches!(
            self,
            Self::CursorIndex | Self::CursorPointer | Self::FrameSlot
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Repeats {
    Loop,
    Once,
    Unknown,
}

impl Repeats {
    pub fn label(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Once => "once",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Role {
    InterpreterCandidate,
    Multiplexer,
    Other,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::InterpreterCandidate => "interpreter-candidate",
            Self::Multiplexer => "multiplexer",
            Self::Other => "other",
        }
    }
}

/// Derived from the three axes plus two recorded refinements. A threaded
/// dispatch is an interpreter only when its next-handler index is re-derived
/// from a cursor each step; a chain of computed handler addresses is not. A
/// cursor loop over text (`buffer_kind` string or arguments) reads
/// characters or argument values, not opcodes. A switch or ladder on a table
/// read keyed by a cursor-loaded value is a lookup-driven walk, such as a
/// worklist or graph traversal; only a handler table, threaded or not, reads
/// its handler through that one lookup by design.
pub(crate) fn role(
    kind: Kind,
    source: Source,
    repeats: Repeats,
    buffer_kind: Option<&str>,
    through_lookup: bool,
) -> Role {
    let selects = matches!(
        kind,
        Kind::SwitchOnValue | Kind::HandlerTable | Kind::CompareChain
    );
    let interprets = selects || kind == Kind::Threaded;
    let text = matches!(buffer_kind, Some("string" | "arguments"));
    let lookup = through_lookup && !matches!(kind, Kind::HandlerTable | Kind::Threaded);
    if interprets && repeats == Repeats::Loop && source.cursor_like() && !text && !lookup {
        Role::InterpreterCandidate
    } else if selects && repeats == Repeats::Once && source == Source::CallArgument {
        Role::Multiplexer
    } else {
        Role::Other
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Site {
    /// Structural scheduling strength, never a ranking score.
    pub strength: u8,
    pub kind: Kind,
    pub source: Source,
    pub repeats: Repeats,
    pub instruction: std::borrow::Cow<'static, str>,
    pub function_index: Option<u32>,
    pub function_body_offset: Option<usize>,
    pub byte_offset: usize,
    pub byte_size: usize,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub selector_expression: String,
    pub selector_offset: Option<usize>,
    /// The selector is a table read keyed by a cursor-loaded value.
    pub through_lookup: bool,
    /// The selector is the value a statically bound helper call returns.
    pub through_helper: bool,
    pub arm_count: Option<u64>,
    pub loop_range: Option<(usize, usize)>,
    pub buffer_kind: Option<std::borrow::Cow<'static, str>>,
    /// JavaScript only: UTF-8 byte offset where the native dispatch probe
    /// anchors this site: the `switch` keyword, the `[` of the member that
    /// supplies the callee, or the variable in an if ladder's first test. None
    /// when the probe cannot observe it, and for a self call.
    #[serde(default)]
    pub anchor_offset: Option<usize>,
    /// A self call only: the `[` of every read that supplies its handler, in
    /// source order. The probe anchors all of them.
    #[serde(default)]
    pub read_anchors: Vec<usize>,
    /// Why a JavaScript site has no probe anchor. Not part of the document.
    #[serde(default)]
    pub anchor_refusal: Option<std::borrow::Cow<'static, str>>,
    /// JavaScript if ladders only: why a ladder over a buffer is not an
    /// interpreter candidate.
    #[serde(default)]
    pub ladder_left_out: Option<std::borrow::Cow<'static, str>>,
    /// JavaScript switches only: why an interpreter candidate is not armed by
    /// itself.
    #[serde(default)]
    pub arming_withheld: Option<std::borrow::Cow<'static, str>>,
    #[serde(skip)]
    pub table: Option<SiteTable>,
}

/// A `call_indirect` site's table facts. The matching slots are one list
/// shared by every site with the same table and type, so a site costs a
/// pointer, not a copy; JSON is rendered only for listed sites.
pub(crate) struct SiteTable {
    pub table_index: u32,
    pub type_index: u32,
    pub matching: crate::vm::wasm_tables::Matching,
}

impl SiteTable {
    /// The shared set, whole, for `indirect_tables`.
    fn whole_json(&self) -> Value {
        let matching = self.matching.as_deref();
        json!({
            "table_index": self.table_index,
            "type_index": self.type_index,
            "populated_slot_count": matching.map(|matching| matching.1),
            "matching_slot_count": matching.map(|matching| matching.0.len()),
            "matching_slots": matching.map(|matching| matching.0.clone()),
        })
    }

    fn json(&self) -> Value {
        let matching = self.matching.as_deref();
        json!({
            "table_index": self.table_index,
            "type_index": self.type_index,
            "populated_slot_count": matching.map(|matching| matching.1),
            "matching_slot_count": matching.map(|matching| matching.0.len()),
            "matching_slots": matching.map(|matching| {
                let slots = &matching.0;
                slots.iter().take(MAX_LISTED_SLOTS).copied().collect::<Vec<_>>()
            }),
        })
    }
}

impl Site {
    /// Bytes this record keeps until the document is written, charged to
    /// the artifact meter so a module of millions of sites stays bounded.
    pub fn retained_bytes(&self) -> u64 {
        (std::mem::size_of::<Self>() * 2
            + self.selector_expression.capacity()
            + self.read_anchors.capacity() * std::mem::size_of::<usize>()) as u64
    }

    pub fn role(&self) -> Role {
        if self.ladder_left_out.is_some() {
            return Role::Other;
        }
        role(
            self.kind,
            self.source,
            self.repeats,
            self.buffer_kind.as_deref(),
            self.through_lookup,
        )
    }
}

pub(crate) fn bounded_expression(text: &str) -> String {
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return "?".into();
    }
    if text.len() > MAX_EXPRESSION_CHARS {
        let mut end = MAX_EXPRESSION_CHARS - 3;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("...");
    }
    text
}

/// The versioned classification object. Every classified site is listed, in
/// byte order. VM detector producers before 1.13.0 listed the 256 strongest
/// and counted the rest in `omitted_site_count`, which is now always 0. Since
/// 1.15.0 each table and call type a site uses is listed once, whole, in
/// `indirect_tables`.
pub(crate) fn document(artifact_id: &Value, mut sites: Vec<Site>, omissions: Vec<Value>) -> Value {
    let mut role_counts = BTreeMap::<&str, usize>::new();
    let mut kind_counts = BTreeMap::<&str, usize>::new();
    for role in [Role::InterpreterCandidate, Role::Multiplexer, Role::Other] {
        role_counts.insert(role.label(), 0);
    }
    for kind in Kind::ALL {
        kind_counts.insert(kind.label(), 0);
    }
    for site in &sites {
        *role_counts.get_mut(site.role().label()).expect("role") += 1;
        *kind_counts.get_mut(site.kind.label()).expect("kind") += 1;
    }
    let total = sites.len();
    sites.sort_by_key(|site| site.byte_offset);
    let listed = sites
        .iter()
        .map(|site| {
            let mut row = json!({
                "artifact_id": artifact_id,
                "dispatch_kind": site.kind.label(),
                "selector_source": site.source.label(),
                "repeats": site.repeats.label(),
                "role": site.role().label(),
                "confidence": "structural",
                "instruction": site.instruction,
                "location": {
                    "function_index": site.function_index,
                    "function_body_offset": site.function_body_offset,
                    "byte_offset": site.byte_offset,
                    "byte_size": site.byte_size.max(1),
                    "line": site.line,
                    "column": site.column,
                    "anchor_offset": site.anchor_offset,
                },
                "selector": {
                    "expression": bounded_expression(&site.selector_expression),
                    "byte_offset": site.selector_offset,
                    "through_lookup": site.through_lookup,
                    "through_helper": site.through_helper,
                },
                "arm_count": site.arm_count,
                "loop": site.loop_range.map(|(start, end)| json!({
                    "byte_offset": start,
                    "byte_size": end.saturating_sub(start).max(1),
                })),
                "buffer_kind": site.buffer_kind,
                "table": site.table.as_ref().map(SiteTable::json),
            });
            if let Some(reason) = &site.ladder_left_out {
                row["selector"]["ladder_left_out"] = json!(reason);
            }
            if let Some(reason) = &site.arming_withheld {
                row["selector"]["arming_withheld"] = json!(reason);
            }
            // Only a self call the probe can observe has this list.
            if !site.read_anchors.is_empty() {
                row["location"]["read_anchor_offsets"] = json!(site.read_anchors);
            }
            row
        })
        .collect::<Vec<_>>();
    let mut tables = BTreeMap::new();
    for table in sites.iter().filter_map(|site| site.table.as_ref()) {
        tables
            .entry((table.table_index, table.type_index))
            .or_insert(table);
    }
    json!({
        "classification_version": CLASSIFICATION_VERSION,
        "site_count": total,
        "omitted_site_count": 0,
        "role_counts": role_counts,
        "kind_counts": kind_counts,
        "sites": listed,
        "indirect_tables": tables.values().map(|table| table.whole_json()).collect::<Vec<_>>(),
        "omissions": omissions,
    })
}

/// The role of every classified site of one artifact, keyed by its exact
/// dispatch byte offset. Built from the full classification, never from the
/// listed document.
pub(crate) struct Roles {
    pub javascript: Option<std::rc::Rc<javascript::Proofs>>,
    roles: HashMap<usize, Role>,
    /// Every classified JavaScript site, in source order, for joining native
    /// dispatch observations by probe anchor and for the arming export.
    js_sites: Vec<JsSite>,
    _memory: Memory,
    limited: bool,
    pub meter: Meter,
}

/// One classified JavaScript site as the native dispatch probe sees it.
#[derive(Clone)]
pub(crate) struct JsSite {
    pub byte_offset: usize,
    pub byte_size: usize,
    pub line: Option<usize>,
    pub column: Option<usize>,
    /// Where the probe observes the site: one anchor, or every read that
    /// feeds a self call. Empty when it cannot.
    pub anchors: Vec<usize>,
    pub refusal: Option<std::borrow::Cow<'static, str>>,
    pub role: Role,
    pub kind: Kind,
    pub instruction: std::borrow::Cow<'static, str>,
    pub ladder_left_out: Option<std::borrow::Cow<'static, str>>,
    pub arming_withheld: Option<std::borrow::Cow<'static, str>>,
}

impl JsSite {
    /// The probe's shape for this site, as the site file and records name it.
    pub fn shape(&self) -> Option<&'static str> {
        match self.instruction.as_ref() {
            "switch" => Some("switch"),
            "indexed call" => Some("indexed-call"),
            "aliased call" | "self call" => Some("indexed-read"),
            "if ladder" => Some("compare-chain"),
            _ => None,
        }
    }
}

impl Roles {
    pub fn new(classified: &Classified, meter: &Meter) -> Self {
        let memory = Memory::new(meter);
        let available = memory.keep(classified.sites.len() as u64 * 64)
            && meter.charge(classified.sites.len() as u64 * 64);
        let javascript = classified.javascript.is_some();
        let mut js_sites = Vec::new();
        if available && javascript && memory.keep(classified.sites.len() as u64 * 128) {
            js_sites = classified
                .sites
                .iter()
                .map(|site| JsSite {
                    byte_offset: site.byte_offset,
                    byte_size: site.byte_size.max(1),
                    line: site.line,
                    column: site.column,
                    anchors: site
                        .anchor_offset
                        .into_iter()
                        .chain(site.read_anchors.iter().copied())
                        .collect(),
                    refusal: site.anchor_refusal.clone(),
                    role: site.role(),
                    kind: site.kind,
                    instruction: site.instruction.clone(),
                    ladder_left_out: site.ladder_left_out.clone(),
                    arming_withheld: site.arming_withheld.clone(),
                })
                .collect();
            js_sites.sort_by_key(|site| (site.byte_offset, site.anchors.first().copied()));
        }
        Self {
            meter: meter.clone(),
            javascript: classified.javascript.clone(),
            js_sites,
            _memory: memory,
            roles: if available {
                classified
                    .sites
                    .iter()
                    .map(|site| (site.byte_offset, site.role()))
                    .collect()
            } else {
                HashMap::new()
            },
            limited: classified.omissions.iter().any(|omission| {
                matches!(
                    omission["reason"].as_str(),
                    Some("classification-work-limit" | "classification-region-limit")
                )
            }),
        }
    }

    /// None when no classified site starts at this offset.
    pub fn get(&self, offset: usize) -> Option<Role> {
        self.roles.get(&offset).copied()
    }

    /// The JavaScript site the native probe anchors at this byte offset.
    pub fn js_anchor(&self, anchor: usize) -> Option<&JsSite> {
        self.js_sites
            .iter()
            .find(|site| site.anchors.contains(&anchor))
    }

    /// Every classified JavaScript site in source order.
    pub fn js_sites(&self) -> &[JsSite] {
        &self.js_sites
    }

    /// A work bound refused sites, so an absent site may be unclassified.
    pub fn limited(&self) -> bool {
        self.limited || self.meter.exhausted()
    }
}

/// Sources ranked for a site that no loop re-derives.
fn priority(source: Source) -> u8 {
    match source {
        Source::CursorIndex | Source::CursorPointer | Source::FrameSlot => 5,
        Source::CallArgument => 4,
        Source::HandlerAddress => 3,
        Source::Constant => 2,
        Source::Unknown => 0,
    }
}

/// Classified sites plus visible omissions for work the bounds refused.
pub(crate) struct Classified {
    pub javascript: Option<std::rc::Rc<javascript::Proofs>>,
    pub sites: Vec<Site>,
    pub omissions: Vec<Value>,
}
