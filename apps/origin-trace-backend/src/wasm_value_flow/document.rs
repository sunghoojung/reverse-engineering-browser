//! The `wasm-value-flow-v2` document: one page of a complete slice's nodes,
//! sources, sinks and joins, with their links and instruction texts.
use super::{
    Document, EXPRESSION_DEPTH, MAX_BODY_BYTES, MAX_EXPRESSION_BYTES, MAX_TEXT_BYTES, Page,
    SeedInfo, Texts,
    texts::{capped, instruction_text},
};
use crate::{
    error::Result,
    wasm_def_use::{self, EdgeKind, NONE, NodeKind, Simulation},
    wasm_value_slice::SliceNode,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

fn link_object(link: &crate::wasm_value_slice::Link) -> Map<String, Value> {
    let mut edge = Map::new();
    edge.insert("kind".into(), json!(link.kind.name()));
    edge.insert("operand".into(), json!(link.operand));
    edge.insert("result".into(), json!(link.result));
    if let Some(via) = link.via.name() {
        edge.insert("via".into(), json!(via));
        edge.insert("via_offset".into(), json!(link.via_offset));
    }
    edge
}

/// A page's nodes grouped by the function they are in, with the texts of
/// their instructions decoded once per function.
struct PageTexts {
    by_function: HashMap<u32, HashMap<u32, String>>,
}

impl PageTexts {
    fn new(document: &Document<'_>, ids: impl Iterator<Item = u32>) -> Result<Self> {
        let slice = document.slice;
        let mut wanted: HashMap<u32, HashSet<u32>> = HashMap::new();
        let mut frontier: Vec<(u32, u32, u32)> = ids
            .map(|id| {
                let node = slice.nodes[id as usize];
                (node.function, node.node, EXPRESSION_DEPTH + 1)
            })
            .collect();
        // The inputs of a node's expression are texts too, a bounded number
        // of steps in.
        while let Some((function, node, depth)) = frontier.pop() {
            let sim = &slice.functions[function as usize].sim;
            let n = &sim.nodes[node as usize];
            if n.instruction != NONE && !wanted.entry(function).or_default().insert(n.instruction) {
                continue;
            }
            if depth == 0 {
                continue;
            }
            for edge in sim.adjacency.inputs(node) {
                let edge = sim.edges[*edge as usize];
                if !matches!(
                    edge.kind,
                    EdgeKind::Merge
                        | EdgeKind::ForwardedStore
                        | EdgeKind::ForwardedGlobal
                        | EdgeKind::MemoryMay
                        | EdgeKind::Control
                ) {
                    frontier.push((function, edge.from, depth - 1));
                }
            }
        }
        let mut by_function = HashMap::new();
        for (function, instructions) in wanted {
            let entry = &slice.functions[function as usize];
            let body = document.functions.body(entry.index)?;
            by_function.insert(
                function,
                instruction_text(&document.artifact.bytes, body, &entry.sim, &instructions)?,
            );
        }
        Ok(Self { by_function })
    }

    fn texts<'a>(&'a self, document: &'a Document<'_>, function: u32) -> Texts<'a> {
        Texts {
            sim: &document.slice.functions[function as usize].sim,
            instructions: self.by_function.get(&function),
        }
    }
}

impl Document<'_> {
    fn role(node: &SliceNode) -> &'static str {
        if node.seed {
            "seed"
        } else if node.source {
            "source"
        } else if node.sink {
            "sink"
        } else if node.boundary {
            "boundary"
        } else {
            "interior"
        }
    }

    /// The identifying fields of a node beside its kind and offset.
    fn identity(&self, entry: &SliceNode, object: &mut Map<String, Value>) {
        let sim = &self.slice.functions[entry.function as usize].sim;
        let n = &sim.nodes[entry.node as usize];
        match n.kind {
            NodeKind::Param
            | NodeKind::LocalInit
            | NodeKind::LocalGet
            | NodeKind::LocalSet
            | NodeKind::LocalTee => {
                object.insert("local".into(), json!(n.index));
            }
            NodeKind::Phi => {
                if n.index != NONE {
                    object.insert("local".into(), json!(n.index));
                } else {
                    object.insert("slot".into(), json!(n.aux));
                }
                object.insert("join".into(), json!(n.join.name()));
            }
            NodeKind::GlobalGet | NodeKind::GlobalSet => {
                object.insert("global".into(), json!(n.index));
            }
            NodeKind::Call | NodeKind::ImportCall => {
                object.insert("callee".into(), json!(n.index));
                if n.kind == NodeKind::ImportCall
                    && let Some((module_name, field)) = self.module.imports.get(n.index as usize)
                {
                    object.insert(
                        "import".into(),
                        json!({"module": module_name, "name": field}),
                    );
                }
            }
            NodeKind::CallIndirect => {
                object.insert("type".into(), json!(n.index));
                object.insert("table".into(), json!(n.aux));
            }
            NodeKind::CallRef => {
                object.insert("type".into(), json!(n.index));
            }
            NodeKind::ExceptionValue | NodeKind::Throw if n.index != NONE => {
                object.insert("tag".into(), json!(n.index));
            }
            NodeKind::MemoryCell => {
                let cell = &sim.cells[n.index as usize];
                let mut address = Map::new();
                address.insert("memory".into(), json!(cell.memory));
                if cell.base == wasm_def_use::ABSOLUTE {
                    address.insert("address".into(), json!(cell.displacement));
                } else {
                    address.insert(
                        "base_offset".into(),
                        json!(sim.nodes[cell.base.node as usize].offset),
                    );
                    address.insert("displacement".into(), json!(cell.displacement));
                }
                address.insert("offset".into(), json!(cell.offset));
                address.insert("width".into(), json!(cell.width));
                object.insert("cell".into(), Value::Object(address));
            }
            _ => {}
        }
    }

    /// One listed node of the slice.
    fn node(&self, id: u32, page_texts: &PageTexts) -> Value {
        let slice = self.slice;
        let entry = slice.nodes[id as usize];
        let function = &slice.functions[entry.function as usize];
        let n = function.sim.nodes[entry.node as usize];
        let (parent, link, through, locals) = slice.listed_parent(id);
        let mut object = Map::new();
        object.insert("id".into(), json!(id));
        object.insert("walk".into(), json!(slice.position[id as usize]));
        object.insert("kind".into(), json!(n.kind.name()));
        object.insert("byte_offset".into(), json!(n.offset));
        object.insert("function".into(), json!(function.index));
        object.insert("direction".into(), json!(entry.dir.name()));
        object.insert("class".into(), json!(entry.class.name()));
        object.insert("depth".into(), json!(slice.depth(id)));
        object.insert("role".into(), json!(Self::role(&entry)));
        object.insert("seed".into(), json!(entry.seed));
        object.insert("source".into(), json!(entry.source));
        object.insert("sink".into(), json!(entry.sink));
        object.insert("boundary".into(), json!(entry.boundary));
        object.insert("results".into(), json!(n.results));
        if parent == NONE {
            object.insert("parent".into(), Value::Null);
            object.insert("edge".into(), Value::Null);
        } else {
            object.insert("parent".into(), json!(parent));
            let mut edge = link_object(&link);
            edge.insert("locals".into(), json!(locals));
            edge.insert(
                "through".into(),
                through.map_or(Value::Null, |link| Value::Object(link_object(&link))),
            );
            object.insert("edge".into(), Value::Object(edge));
        }
        self.identity(&entry, &mut object);
        let texts = page_texts.texts(self, entry.function);
        object.insert("text".into(), json!(capped(texts.text(entry.node))));
        if n.results > 0 && !matches!(n.kind, NodeKind::Return | NodeKind::LocalSet) {
            object.insert(
                "expression".into(),
                json!(texts.bounded_expression(entry.node)),
            );
        }
        Value::Object(object)
    }

    /// A compact source or sink row.
    fn end(&self, id: u32, texts: &PageTexts) -> Value {
        let slice = self.slice;
        let entry = slice.nodes[id as usize];
        let function = &slice.functions[entry.function as usize];
        let n = function.sim.nodes[entry.node as usize];
        let mut object = Map::new();
        object.insert("id".into(), json!(id));
        object.insert("walk".into(), json!(slice.position[id as usize]));
        object.insert("kind".into(), json!(n.kind.name()));
        object.insert("class".into(), json!(entry.class.name()));
        object.insert("byte_offset".into(), json!(n.offset));
        object.insert("function".into(), json!(function.index));
        object.insert("seed".into(), json!(entry.seed));
        self.identity(&entry, &mut object);
        object.insert(
            "text".into(),
            json!(capped(texts.texts(self, entry.function).text(entry.node))),
        );
        Value::Object(object)
    }

    /// The joins (phi and memory cell nodes) among `ids`, each with a page of
    /// its incoming entries.
    fn joins(&self, ids: &[u32]) -> Vec<Value> {
        let slice = self.slice;
        let page = self.request.joins;
        let mut joins = Vec::new();
        for id in ids {
            let entry = slice.nodes[*id as usize];
            let function = &slice.functions[entry.function as usize];
            let sim = &function.sim;
            let n = sim.nodes[entry.node as usize];
            if !matches!(n.kind, NodeKind::Phi | NodeKind::MemoryCell) {
                continue;
            }
            let incoming: Vec<u32> = sim
                .adjacency
                .inputs(entry.node)
                .iter()
                .copied()
                .filter(|edge| {
                    matches!(
                        sim.edges[*edge as usize].kind,
                        EdgeKind::Merge | EdgeKind::MemoryMay
                    )
                })
                .collect();
            let (listed, next) = page.of(&incoming);
            let rows: Vec<Value> = listed
                .iter()
                .map(|edge| {
                    let e = sim.edges[*edge as usize];
                    let from = sim.nodes[e.from as usize];
                    let from_id = function.backward_id(e.from);
                    json!({
                        "from": from_id,
                        "from_kind": from.kind.name(),
                        "from_offset": from.offset,
                        "via": e.via.name(),
                        "via_offset": if e.via_offset == NONE { Value::Null } else { json!(e.via_offset) },
                    })
                })
                .collect();
            let mut object = Map::new();
            object.insert("node".into(), json!(id));
            object.insert(
                "join".into(),
                json!(if n.kind == NodeKind::MemoryCell {
                    "memory"
                } else {
                    n.join.name().unwrap_or("block")
                }),
            );
            object.insert("byte_offset".into(), json!(n.offset));
            object.insert("function".into(), json!(function.index));
            if n.kind == NodeKind::Phi {
                if n.index != NONE {
                    object.insert("local".into(), json!(n.index));
                } else {
                    object.insert("slot".into(), json!(n.aux));
                }
            }
            object.insert("incoming_count".into(), json!(incoming.len()));
            object.insert("incoming_offset".into(), json!(page.offset));
            object.insert("next_incoming_offset".into(), json!(next));
            object.insert("incoming".into(), Value::Array(rows));
            if sim.open_joins.contains(&entry.node) {
                object.insert("incomplete".into(), json!(true));
            }
            joins.push(Value::Object(object));
        }
        joins
    }

    /// A paged, kind-filtered list of ends with its kind histogram.
    fn ends(
        &self,
        ids: &[u32],
        page: Page,
        kind: Option<&str>,
        texts_of: impl Fn(&[u32]) -> Result<PageTexts>,
    ) -> Result<Value> {
        let slice = self.slice;
        let mut histogram: BTreeMap<(&'static str, &'static str), usize> = BTreeMap::new();
        for id in ids {
            let entry = slice.nodes[*id as usize];
            let n = slice.functions[entry.function as usize].sim.nodes[entry.node as usize];
            *histogram
                .entry((n.kind.name(), entry.class.name()))
                .or_default() += 1;
        }
        let mut kinds: Vec<Value> = histogram
            .iter()
            .map(|((kind, class), count)| json!({"kind": kind, "class": class, "count": count}))
            .collect();
        kinds.sort_by_key(|row| std::cmp::Reverse(row["count"].as_u64().unwrap_or(0)));
        let filtered: Vec<u32> = match kind {
            None => ids.to_vec(),
            Some(kind) => ids
                .iter()
                .copied()
                .filter(|id| {
                    let entry = slice.nodes[*id as usize];
                    slice.functions[entry.function as usize].sim.nodes[entry.node as usize]
                        .kind
                        .name()
                        == kind
                })
                .collect(),
        };
        let (listed, next) = page.of(&filtered);
        let texts = texts_of(listed)?;
        let items: Vec<Value> = listed.iter().map(|id| self.end(*id, &texts)).collect();
        Ok(json!({
            "count": ids.len(),
            "filtered_count": filtered.len(),
            "kind": kind,
            "kinds": kinds,
            "offset": page.offset,
            "limit": page.limit,
            "next_offset": next,
            "items": items,
        }))
    }

    pub(super) fn render(
        &self,
        range: std::ops::Range<usize>,
        sim: &Simulation,
        seed: &SeedInfo,
        cached: bool,
        callers: Value,
    ) -> Result<Value> {
        let slice = self.slice;
        let request = self.request;
        let listed = &slice.listed;
        let (page_ids, next_node) = request.nodes.of(listed);
        // Every listed ancestor of a page node that is not itself on the page,
        // so each page node's path to the seed is in the document.
        let on_page: HashSet<u32> = page_ids.iter().copied().collect();
        let mut path_ids: Vec<u32> = Vec::new();
        let mut path_seen: HashSet<u32> = HashSet::new();
        for id in page_ids {
            for ancestor in slice.ancestors(*id) {
                if on_page.contains(&ancestor) || !path_seen.insert(ancestor) {
                    continue;
                }
                path_ids.push(ancestor);
            }
        }
        path_ids.sort_unstable();
        let texts = PageTexts::new(self, page_ids.iter().chain(path_ids.iter()).copied())?;
        let nodes: Vec<Value> = page_ids.iter().map(|id| self.node(*id, &texts)).collect();
        let path_nodes: Vec<Value> = path_ids.iter().map(|id| self.node(*id, &texts)).collect();
        let joins = self.joins(page_ids);
        let sources: Vec<u32> = listed
            .iter()
            .copied()
            .filter(|id| slice.nodes[*id as usize].source)
            .collect();
        let sinks: Vec<u32> = listed
            .iter()
            .copied()
            .filter(|id| slice.nodes[*id as usize].sink)
            .collect();
        let texts_of = |ids: &[u32]| PageTexts::new(self, ids.iter().copied());
        let source_list = self.ends(
            &sources,
            request.sources,
            request.source_kind.as_deref(),
            texts_of,
        )?;
        let sink_list = self.ends(
            &sinks,
            request.sinks,
            request.sink_kind.as_deref(),
            texts_of,
        )?;
        let join_count = listed
            .iter()
            .filter(|id| {
                let entry = slice.nodes[**id as usize];
                matches!(
                    slice.functions[entry.function as usize].sim.nodes[entry.node as usize].kind,
                    NodeKind::Phi | NodeKind::MemoryCell
                )
            })
            .count();
        let boundary_count = listed
            .iter()
            .filter(|id| slice.nodes[**id as usize].boundary)
            .count();
        let mut omissions: Vec<String> = sim.omissions.clone();
        if let Some(note) = &seed.note {
            omissions.push(note.clone());
        }
        for function in slice.functions.iter().skip(1) {
            for omission in &function.sim.omissions {
                omissions.push(format!("In function {}: {omission}", function.index));
            }
        }
        omissions.extend(self.functions.notes());
        let partial = !omissions.is_empty() || sim.stopped_at.is_some();
        let functions: Vec<Value> = slice
            .functions
            .iter()
            .map(|function| {
                json!({
                    "index": function.index,
                    "instructions_simulated": function.sim.instructions.len(),
                    "stopped_at": function.sim.stopped_at,
                })
            })
            .collect();
        let seed_nodes: Vec<u32> = slice.seeds.clone();
        let mut document = Map::new();
        let mut put = |key: &str, value: Value| {
            document.insert(key.to_owned(), value);
        };
        put("schema", json!("wasm-value-flow-v2"));
        put("artifact_id", self.artifact.artifact_id.clone());
        put("sha256", self.artifact.sha256.clone());
        put("byte_size", json!(self.artifact.bytes.len()));
        put("function_index", json!(request.function));
        put("type_index", json!(sim.type_index));
        put("byte_offset", json!(range.start));
        put("byte_end", json!(range.end));
        put("params", json!(sim.params));
        put("locals", json!(sim.locals));
        put("results", json!(sim.results));
        put("evidence", json!("declared_static"));
        put("complete", json!(false));
        put(
            "status",
            json!(if partial { "partial" } else { "computed" }),
        );
        put(
            "request",
            json!({
                "direction": request.options.direction.name(),
                "control": request.options.control,
                "interprocedural": request.options.interprocedural,
                "node_offset": request.nodes.offset,
                "node_limit": request.nodes.limit,
                "source_offset": request.sources.offset,
                "source_limit": request.sources.limit,
                "source_kind": request.source_kind,
                "sink_offset": request.sinks.offset,
                "sink_limit": request.sinks.limit,
                "sink_kind": request.sink_kind,
                "join_offset": request.joins.offset,
                "join_limit": request.joins.limit,
            }),
        );
        put(
            "seed",
            json!({
                "kind": if seed.local.is_some() { "local" } else { "instruction" },
                "byte_offset": seed.offset,
                "operand": seed.operand,
                "operand_count": seed.operand_count,
                "local": seed.local,
                "nodes": seed_nodes,
            }),
        );
        put("instructions_simulated", json!(sim.instructions.len()));
        put("simulation_stopped_at", json!(sim.stopped_at));
        put("simulation_bytes", json!(sim.bytes()));
        put("cached", json!(cached));
        put("functions", Value::Array(functions));
        put("node_count", json!(listed.len()));
        put("transport_count", json!(slice.transport_count()));
        put("source_count", json!(sources.len()));
        put("sink_count", json!(sinks.len()));
        put("join_count", json!(join_count));
        put("boundary_count", json!(boundary_count));
        put("node_offset", json!(request.nodes.offset));
        put("next_node_offset", json!(next_node));
        put("nodes", Value::Array(nodes));
        put("path_nodes", Value::Array(path_nodes));
        put("joins", Value::Array(joins));
        put("sources", source_list);
        put("sinks", sink_list);
        put("callers", callers);
        put("omissions", json!(omissions));
        put(
            "limits",
            json!({
                "max_body_bytes": MAX_BODY_BYTES,
                "max_locals": wasm_def_use::MAX_LOCALS,
                "simulation_memory_bytes": wasm_def_use::memory_budget(),
                "max_expression_bytes": MAX_EXPRESSION_BYTES,
                "max_text_bytes": MAX_TEXT_BYTES,
            }),
        );
        put(
            "notice",
            json!(
                "Declared static value flow from the module bytes, complete for the seed: every node's class says whether it provably carries the value, may through memory, computed an address, or decided a path. Calls are entered; summaries return results to their call. Nothing was executed."
            ),
        );
        Ok(Value::Object(document))
    }
}
