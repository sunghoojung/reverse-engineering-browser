//! Classification of a whole Wasm module: each function body is validated and
//! simulated once, summarized, and its candidate sites classified.
use super::{
    Classified, Kind, MIN_COMPARE_ARMS, Memory, Meter, Repeats, Site, SiteTable, Source,
    facts::{DispatchOp, Facts, Node, NodeId, Query},
};
use crate::count_text::plural;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use wasmparser::{
    ExternalKind, FuncValidatorAllocations, Parser, Payload, TypeRef, ValidPayload, Validator,
    WasmFeatures,
};

/// What classification keeps of a function once its symbolic facts are
/// dropped: the summary a caller's trace consults and, for a function with
/// dispatch sites or comparisons, what links it to other functions.
struct Summary {
    index: u32,
    /// Dispatch sites and comparison ladders still to classify.
    candidates: u64,
    /// Direct callees, sorted and distinct.
    callees: Vec<u32>,
    /// (table, type) of each indirect call, sorted and distinct.
    indirect: Vec<(u32, u32)>,
    /// The result is a cursor fetch at a position the function advances.
    fetch: Option<Source>,
    /// Every value the function returns is a constant.
    terminal: bool,
}

/// Walks the module's function bodies in order and simulates each one
/// `wanted` accepts, typed by the validator while the module validates.
/// Returns the exported functions and the export section's offset, or None
/// when the module does not parse.
fn each_function<'a>(
    bytes: &[u8],
    tables: Option<&crate::vm::wasm_tables::Tables>,
    meter: &'a Meter,
    mut wanted: impl FnMut(u32) -> bool,
    mut visit: impl FnMut(u32, (usize, usize), Option<Facts<'a>>),
) -> Option<(BTreeSet<u32>, Option<usize>)> {
    let mut validator = Some(Validator::new_with_features(WasmFeatures::all()));
    let mut imported = 0u32;
    let mut defined = 0u32;
    let mut exports = BTreeSet::new();
    let mut export_offset = None;
    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload.ok()?;
        let function = match validator.as_mut().map(|v| v.payload(&payload)) {
            Some(Ok(ValidPayload::Func(function, _))) => Some(function),
            Some(Err(_)) => {
                // Unsupported or invalid structure: keep classifying untyped.
                validator = None;
                None
            }
            _ => None,
        };
        match payload {
            Payload::ImportSection(reader) => {
                for import in reader {
                    if matches!(import.ok()?.ty, TypeRef::Func(_)) {
                        imported += 1;
                    }
                }
            }
            Payload::ExportSection(reader) => {
                export_offset = Some(reader.range().start);
                for export in reader {
                    let export = export.ok()?;
                    if export.kind == ExternalKind::Func {
                        exports.insert(export.index);
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let index = imported + defined;
                defined += 1;
                if !wanted(index) {
                    continue;
                }
                let function =
                    function.map(|f| f.into_validator(FuncValidatorAllocations::default()));
                let params = match &function {
                    Some(v) => v.len_locals(),
                    None => tables
                        .and_then(|tables| {
                            let ty = tables.function_types.get(index as usize)?;
                            tables.signatures.get(*ty as usize)?.as_ref()
                        })
                        .map_or(0, |(params, _)| params.len() as u32),
                };
                let range = body.range();
                visit(
                    index,
                    (range.start, range.end),
                    Facts::simulate(&body, function, params, meter),
                );
            }
            _ => (),
        }
    }
    Some((exports, export_offset))
}

/// Classify every `br_table`, `call_indirect`, `return_call_indirect` and
/// equality ladder in a module. None only when the module does not decode.
///
/// Memory stays proportional to one function plus the sites found. A first
/// pass simulates each function and keeps only its summary. Callee fetch
/// summaries, table reachability and threaded chains are then resolved
/// module-wide. A second pass simulates each function with sites again and
/// classifies them before the next function. Sites are ordered module-wide by
/// dispatch strength (loop-enclosed sites with a load-derived selector
/// first), then function and offset. A caller's work budget is spent in
/// function order.
pub(crate) fn wasm(bytes: &[u8], meter: &Meter) -> Option<Classified> {
    let auxiliary = Memory::new(meter);
    // Validator metadata and parser-owned vectors are bounded by the encoded
    // module, separate from the explicitly reserved table and symbolic indexes.
    if !meter.charge(bytes.len() as u64) || !auxiliary.keep(bytes.len() as u64 * 4) {
        meter.count_unexamined(1);
        return Some(Classified {
            javascript: None,
            sites: Vec::new(),
            omissions: meter.omissions("function", "functions"),
        });
    }
    let tables = crate::vm::wasm_tables::Tables::parse_under(bytes, meter);
    let tables = tables.as_ref();
    let mut summaries = Vec::new();
    let (exports, export_offset) = each_function(
        bytes,
        tables,
        meter,
        |_| {
            let exhausted = meter.exhausted();
            if exhausted {
                meter.count_unexamined(1);
            }
            !exhausted
        },
        |index, _, facts| match facts {
            Some(facts) => {
                let mut summary = Summary {
                    index,
                    candidates: 0,
                    callees: Vec::new(),
                    indirect: Vec::new(),
                    fetch: facts.fetch_summary(),
                    terminal: facts.terminal(),
                };
                if (!facts.dispatch.is_empty() || !facts.compares.is_empty())
                    && meter.charge(facts.nodes.len() as u64)
                {
                    summary.candidates = (facts.dispatch.len() + facts.ladders().len()) as u64;
                    for node in &facts.nodes {
                        if let Node::Call {
                            callee: Some(callee),
                            ..
                        } = node
                        {
                            summary.callees.push(*callee);
                        }
                    }
                    summary.callees.sort_unstable();
                    summary.callees.dedup();
                    for dispatch in &facts.dispatch {
                        if let DispatchOp::CallIndirect { table, ty, .. } = dispatch.op {
                            summary.indirect.push((table, ty));
                        }
                    }
                    summary.indirect.sort_unstable();
                    summary.indirect.dedup();
                }
                let kept =
                    64 + summary.callees.len() as u64 * 4 + summary.indirect.len() as u64 * 8;
                if !auxiliary.keep(kept) || !auxiliary.push(&mut summaries, summary) {
                    meter.count_unclassified(facts.dispatch.len() as u64);
                    meter.count_unexamined(1);
                }
            }
            None if meter.exhausted() => meter.count_unexamined(1),
            None => (),
        },
    )?;
    let positions = summaries
        .iter()
        .enumerate()
        .map(|(position, summary)| (summary.index, position))
        .collect::<HashMap<_, _>>();
    // Defined functions placed in each table with each call type, which an
    // indirect call of that (table, type) can reach; None when the work
    // meter ran out before every slot was read.
    let mut members = BTreeMap::<(u32, u32), Option<BTreeSet<u32>>>::new();
    let mut callees = BTreeSet::new();
    for summary in &summaries {
        for callee in &summary.callees {
            if positions.contains_key(callee) && !callees.contains(callee) && auxiliary.keep(64) {
                callees.insert(*callee);
            }
        }
        let Some(tables) = tables else {
            continue;
        };
        for &(table, ty) in &summary.indirect {
            if members.contains_key(&(table, ty)) || !auxiliary.keep(128) {
                continue;
            }
            let mut reachable = Some(BTreeSet::new());
            let matching = tables.matching_slots(table, ty, meter);
            let placed = tables.slots.get(&table).map_or(&[][..], Vec::as_slice);
            for slot in matching.iter().flat_map(|matching| matching.0.iter()) {
                if !meter.charge(1) {
                    reachable = None;
                    break;
                }
                if let Ok(at) = placed.binary_search_by_key(slot, |(slot, _)| *slot)
                    && let Some(function) = placed[at].1.function()
                    && positions.contains_key(&function)
                    && auxiliary.keep(32)
                    && let Some(reachable) = reachable.as_mut()
                {
                    reachable.insert(function);
                }
            }
            members.insert((table, ty), reachable);
        }
    }
    for reachable in members.values().flatten() {
        callees.extend(reachable.iter().copied());
    }
    // Helpers whose result is a cursor fetch they advance themselves, and
    // handlers that only return constants. Each summary was taken on fresh
    // facts, so a site query never depends on whether a summary ran first.
    let mut fetchers = HashMap::new();
    let mut terminals = BTreeSet::new();
    for callee in callees {
        let summary = &summaries[positions[&callee]];
        if let Some(source) = summary.fetch
            && auxiliary.keep(64)
        {
            fetchers.insert(callee, source);
        } else if summary.terminal && auxiliary.keep(32) {
            terminals.insert(callee);
        }
    }
    // A chain is threaded through a cursor when every handler its indirect
    // call can reach returns a fetch at a position it advances itself, or
    // only constants (a halt handler), and at least one fetches. None marks
    // a table the work meter stopped before it was read.
    let mut chains = HashMap::new();
    for (call, reachable) in &members {
        let source = match reachable {
            None => None,
            Some(reachable) => {
                let mut source = None;
                let mut proven = true;
                for function in reachable {
                    match fetchers.get(function) {
                        Some(fetched) => source = source.or(Some(*fetched)),
                        None => proven &= terminals.contains(function),
                    }
                }
                match source.filter(|_| proven) {
                    Some(source) => Some(source),
                    None => continue,
                }
            }
        };
        if auxiliary.keep(32) {
            chains.insert(*call, source);
        }
    }
    let fetchers = std::rc::Rc::new(fetchers);
    let chains = std::rc::Rc::new(chains);
    let mut sites = Vec::new();
    each_function(
        bytes,
        tables,
        meter,
        |index| {
            let Some(summary) = positions.get(&index).map(|at| &summaries[*at]) else {
                return false;
            };
            if summary.candidates > 0 && meter.exhausted() {
                meter.count_unclassified(summary.candidates);
                return false;
            }
            summary.candidates > 0
        },
        |index, body, facts| {
            let position = positions[&index];
            let Some(mut facts) = facts else {
                meter.count_unclassified(summaries[position].candidates);
                return;
            };
            facts.fetchers = fetchers.clone();
            facts.chains = chains.clone();
            let memory = Memory::new(meter);
            let mut candidates = Vec::new();
            for (dispatch, entry) in facts.dispatch.iter().enumerate() {
                let strength = facts.strength(entry.selector, entry.offset);
                if !memory.push(
                    &mut candidates,
                    (strength, entry.offset, Candidate::Dispatch(dispatch)),
                ) {
                    meter.count_unclassified(1);
                }
            }
            for (subject, compares) in facts.ladders() {
                let first = &facts.compares[compares[0]];
                let strength = facts.strength(first.subject, first.offset);
                if !memory.push(
                    &mut candidates,
                    (strength, first.offset, Candidate::Ladder(subject, compares)),
                ) {
                    meter.count_unclassified(1);
                }
            }
            candidates.sort_unstable_by_key(|(strength, offset, _)| {
                (std::cmp::Reverse(*strength), *offset)
            });
            for (strength, offset, candidate) in candidates {
                if meter.exhausted() {
                    meter.count_unclassified(1);
                    continue;
                }
                match classify_candidate(&facts, index, body, tables, &members, candidate, meter) {
                    Some(site) if meter.retain(site.retained_bytes()) => {
                        sites.push(((std::cmp::Reverse(strength), position, offset), site));
                    }
                    _ => meter.count_unclassified(1),
                }
            }
        },
    )?;
    sites.sort_by_key(|(order, _)| *order);
    let mut sites = sites.into_iter().map(|(_, site)| site).collect::<Vec<_>>();
    if sites.is_empty() && !meter.exhausted() && exports.len() >= 2 {
        sites.push(Site {
            strength: 0,
            kind: Kind::ExportPerRole,
            source: Source::Unknown,
            repeats: Repeats::Unknown,
            instruction: "export".into(),
            function_index: None,
            function_body_offset: None,
            byte_offset: export_offset.unwrap_or(8),
            byte_size: 1,
            line: None,
            column: None,
            selector_expression:
                "The host selects an exported function by name; no in-module selector.".into(),
            selector_offset: None,
            through_lookup: false,
            through_helper: false,
            arm_count: Some(exports.len() as u64),
            loop_range: None,
            buffer_kind: None,
            anchor_offset: None,
            anchor_refusal: None,
            read_anchors: Vec::new(),
            ladder_left_out: None,
            arming_withheld: None,
            table: None,
        });
    }
    Some(Classified {
        javascript: None,
        sites,
        omissions: meter.omissions("function", "functions"),
    })
}

enum Candidate {
    Dispatch(usize),
    /// A rendered ladder subject and the indexes of its comparisons.
    Ladder(String, Vec<usize>),
}

impl Facts<'_> {
    /// Cheap dispatch strength for ordering: inside a loop, and a selector
    /// that is a load or a local some write loads.
    fn strength(&self, selector: NodeId, offset: usize) -> u8 {
        let looped = self.in_any_loop(offset);
        let core = self.strip(selector);
        let loaded = match self.nodes[core] {
            Node::Load { .. } => true,
            Node::Call {
                callee: Some(callee),
                ..
            } => self.fetchers.contains_key(&callee),
            Node::Local(local) => self.definitions(local).iter().take(8).any(|(_, def)| {
                self.meter.charge(1);
                matches!(self.nodes[self.strip(*def)], Node::Load { .. })
            }),
            _ => false,
        };
        u8::from(looped) * 2 + u8::from(loaded)
    }

    /// Equality ladders: comparisons on one subject with enough constants.
    fn ladders(&self) -> Vec<(String, Vec<usize>)> {
        let mut ladders = BTreeMap::<String, Vec<usize>>::new();
        for (position, compare) in self.compares.iter().enumerate() {
            self.meter.charge(1);
            let subject = self.strip(compare.subject);
            if matches!(self.nodes[subject], Node::Unknown | Node::Const(_)) {
                continue;
            }
            ladders
                .entry(self.render(subject, 0))
                .or_default()
                .push(position);
        }
        ladders
            .into_iter()
            .filter(|(_, compares)| {
                compares
                    .iter()
                    .map(|position| self.compares[*position].constant)
                    .collect::<BTreeSet<_>>()
                    .len()
                    >= MIN_COMPARE_ARMS
            })
            .collect()
    }
}

fn classify_candidate(
    facts: &Facts,
    index: u32,
    (body_offset, body_end): (usize, usize),
    tables: Option<&crate::vm::wasm_tables::Tables>,
    members: &BTreeMap<(u32, u32), Option<BTreeSet<u32>>>,
    candidate: Candidate,
    meter: &Meter,
) -> Option<Site> {
    match candidate {
        Candidate::Dispatch(position) => {
            let dispatch = &facts.dispatch[position];
            let Query {
                trace,
                mut repeats,
                range: mut loop_range,
                limited,
            } = facts.query(dispatch.selector, dispatch.offset)?;
            meter.count_limited(limited);
            // A handler that dispatches the table it is placed in with a
            // cursor fetch that outlives one call re-enters that table each
            // step: a threaded cycle through the function body. Membership
            // alone is not threading, because a compiled module places every
            // address-taken function in one table. A tail call leaves its
            // function, so an enclosing loop never runs it again; outside a
            // cycle it fires once.
            let (cycle, tail) = match dispatch.op {
                DispatchOp::CallIndirect { table, ty, tail } => (
                    trace.source.cursor_like()
                        && facts.persistent(&trace)
                        && members
                            .get(&(table, ty))
                            .and_then(Option::as_ref)
                            .is_some_and(|reachable| reachable.contains(&index)),
                    tail,
                ),
                DispatchOp::BrTable { .. } => (false, false),
            };
            if cycle {
                if repeats != Repeats::Loop || tail {
                    repeats = Repeats::Loop;
                    loop_range = Some((body_offset, body_end));
                }
            } else if tail {
                repeats = Repeats::Once;
                loop_range = facts.innermost_loop(Some(dispatch.offset));
            }
            let (kind, instruction, arm_count, table) = match dispatch.op {
                DispatchOp::BrTable { arms } => {
                    (Kind::SwitchOnValue, "br_table", Some(u64::from(arms)), None)
                }
                DispatchOp::CallIndirect {
                    table: table_index,
                    ty,
                    tail,
                } => {
                    let kind =
                        if tail || cycle || trace.chained || trace.source == Source::HandlerAddress
                        {
                            Kind::Threaded
                        } else {
                            Kind::HandlerTable
                        };
                    let matching =
                        tables.and_then(|tables| tables.matching_slots(table_index, ty, meter));
                    (
                        kind,
                        if tail {
                            "return_call_indirect"
                        } else {
                            "call_indirect"
                        },
                        matching.as_ref().map(|matching| matching.0.len() as u64),
                        Some(SiteTable {
                            table_index,
                            type_index: ty,
                            matching,
                        }),
                    )
                }
            };
            Some(Site {
                strength: 0,
                kind,
                source: trace.source,
                repeats,
                instruction: instruction.into(),
                function_index: Some(index),
                function_body_offset: Some(body_offset),
                byte_offset: dispatch.offset,
                byte_size: dispatch.size,
                line: None,
                column: None,
                selector_expression: facts.selector_text(dispatch.selector, &trace),
                selector_offset: trace.anchor,
                through_lookup: trace.through_lookup,
                through_helper: trace.helper.is_some(),
                arm_count,
                loop_range,
                buffer_kind: None,
                anchor_offset: None,
                anchor_refusal: None,
                read_anchors: Vec::new(),
                ladder_left_out: None,
                arming_withheld: None,
                table,
            })
        }
        Candidate::Ladder(subject, compares) => {
            let first = &facts.compares[compares[0]];
            let Query {
                trace,
                repeats,
                range: loop_range,
                limited,
            } = facts.query(first.subject, first.offset)?;
            meter.count_limited(limited);
            Some(Site {
                strength: 0,
                kind: Kind::CompareChain,
                source: trace.source,
                repeats,
                instruction: "i32.eq ladder".into(),
                function_index: Some(index),
                function_body_offset: Some(body_offset),
                byte_offset: first.offset,
                byte_size: first.size,
                line: None,
                column: None,
                selector_expression: format!(
                    "{subject} == constant ({})",
                    plural(compares.len(), "comparison", "comparisons")
                ),
                selector_offset: trace.anchor,
                through_lookup: trace.through_lookup,
                through_helper: trace.helper.is_some(),
                arm_count: Some(compares.len() as u64),
                loop_range,
                buffer_kind: None,
                anchor_offset: None,
                anchor_refusal: None,
                read_anchors: Vec::new(),
                ladder_left_out: None,
                arming_withheld: None,
                table: None,
            })
        }
    }
}
