//! Extended property test for `wasm-value-flow-v2`, beside the i32 one in
//! `wasm_value_flow_fuzz.rs`: the same kind of typed generator and
//! flow-sensitive reference over typed values (i32, i64, f32, f64, funcref,
//! exnref), multi-value blocks and calls, block and loop params, try_table with
//! catch, catch_ref, catch_all and catch_all_ref, throw and throw_ref, typed
//! select, atomics and atomic.fence, bulk memory, table ops, return_call,
//! call_indirect, call_ref and deep loop nests with br_table.
//!
//! The default range keeps it to a few seconds in `make check`;
//! `REB_VALUE_FLOW_EXTENDED_FROM`/`_TO` widen it, `_LIST` runs chosen seeds.
mod generator;
mod reference;
mod values;

use crate::{wasm_def_use::Module, wasm_graph::Artifact, wasm_value_flow};
use reference::{analyze, plain};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;
use values::Leaf;

pub(crate) use generator::{generate, module_text};

const NLOC: usize = 8;
/// The extended modules cost about a third of a second each in a debug build
/// under load; 60 keep the run near 20 s and include the fence shapes (seeds
/// 6, 11, 43 and 55 fail when a fence does not block forwarding).
const DEFAULT_EXTENDED_SEEDS: u64 = 60;

/// Ends the reference models: exact flow and address operands. Possible flow
/// through memory cells and control dependence are classes it does not have.
fn exact_end(node: &Value) -> bool {
    !matches!(node["class"].as_str(), Some("memory_may" | "control"))
}

fn leaf_of(node: &Value, index_of: &HashMap<u64, usize>) -> (String, usize) {
    let kind = node["kind"].as_str().unwrap();
    let at = |key: &str| node[key].as_u64().unwrap() as usize;
    let index = || {
        index_of
            .get(&node["byte_offset"].as_u64().unwrap())
            .copied()
            .unwrap_or(usize::MAX)
    };
    match kind {
        "param" => ("param".into(), at("local")),
        "local_init" => ("init".into(), at("local")),
        "const" | "load" | "atomic" | "table" | "memory" => (kind.into(), index()),
        "global_get" => ("global".into(), index()),
        "call" | "import_call" | "call_indirect" | "call_ref" => ("call".into(), index()),
        "exception_value" => ("exc".into(), index()),
        other => (other.into(), node["byte_offset"].as_u64().unwrap() as usize),
    }
}

/// Runs the property over `seeds`; returns (checks, failures).
pub(crate) fn run(seeds: std::ops::Range<u64>, verbose: bool) -> (usize, Vec<String>) {
    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0usize;
    let mut validator_features = wasmparser::WasmFeatures::all();
    validator_features.remove(wasmparser::WasmFeatures::COMPONENT_MODEL);
    let mut skipped = 0;
    for seed in seeds.clone() {
        let body = generate(seed);
        let text = module_text(&body);
        let bytes = match wat::parse_str(&text) {
            Ok(bytes) => bytes,
            Err(error) => panic!("seed {seed}: {error}\n{text}"),
        };
        if let Err(error) =
            wasmparser::Validator::new_with_features(validator_features).validate_all(&bytes)
        {
            panic!("seed {seed} does not validate: {error}\n{text}");
        }
        let module = Module::read(&bytes).unwrap();
        let mut reader = module.bodies[2].get_operators_reader().unwrap();
        let mut offsets = Vec::new();
        while !reader.eof() {
            offsets.push(reader.read_with_offset().unwrap().1 as u64);
        }
        if offsets.len() != body.len() + 1 {
            skipped += 1;
            continue;
        }
        let index_of: HashMap<u64, usize> =
            offsets.iter().enumerate().map(|(i, o)| (*o, i)).collect();
        let mut instrs = body.clone();
        instrs.push("end".into());
        let reference = match std::panic::catch_unwind(|| analyze(&instrs)) {
            Ok(reference) => reference,
            Err(_) => {
                failures.push(format!("seed {seed}: REFERENCE PANIC"));
                continue;
            }
        };
        let artifact = Artifact {
            bytes: bytes.clone(),
            artifact_id: Value::from("1"),
            sha256: Value::from(hex::encode(sha2::Sha256::digest(&bytes))),
            cut_short: None,
        };
        let ask = |query: String| -> Result<Value, (u16, String)> {
            let request =
                wasm_value_flow::parse_query(&format!(
                    "{query}&interprocedural=false&node_limit=1&source_limit=100000000&sink_limit=100000000"
                ))
                    .unwrap();
            wasm_value_flow::value_flow_of(&artifact, &request, &AtomicBool::new(false))
                .map_err(|error| (error.status, error.message))
        };
        let expected = |set: &BTreeSet<Leaf>| -> BTreeSet<(String, usize)> {
            set.iter()
                .map(|(kind, at)| ((*kind).to_owned(), *at))
                .collect()
        };
        let ends = |document: &Value, key: &str| -> BTreeSet<(String, u64)> {
            document[key]["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|node| exact_end(node))
                .map(|node| {
                    (
                        node["kind"].as_str().unwrap().to_owned(),
                        node["byte_offset"].as_u64().unwrap(),
                    )
                })
                .collect()
        };
        let mut record = |what: String,
                          document: Result<Value, (u16, String)>,
                          want: BTreeSet<(String, usize)>,
                          sinks: bool| {
            checked += 1;
            let document = match document {
                Ok(document) => document,
                Err((status, message)) => {
                    failures.push(format!("seed {seed} {what}: error {status} {message}"));
                    return;
                }
            };
            if document["status"] != "computed" {
                failures.push(format!(
                    "seed {seed} {what}: status {} omissions {}",
                    document["status"], document["omissions"]
                ));
                return;
            }
            let ids = if sinks {
                &document["sinks"]["items"]
            } else {
                &document["sources"]["items"]
            };
            let got: BTreeSet<(String, usize)> = ids
                .as_array()
                .unwrap()
                .iter()
                .filter(|node| exact_end(node))
                .map(|node| {
                    if sinks {
                        let offset = node["byte_offset"].as_u64().unwrap();
                        (
                            "sink".to_owned(),
                            index_of.get(&offset).copied().unwrap_or(usize::MAX),
                        )
                    } else {
                        leaf_of(node, &index_of)
                    }
                })
                .collect();
            if got != want {
                let missing: Vec<_> = want.difference(&got).collect();
                let extra: Vec<_> = got.difference(&want).collect();
                failures.push(format!(
                    "seed {seed} {what}: missing {missing:?} extra {extra:?}"
                ));
            }
        };
        let mut seeded: Vec<usize> = reference.rec.keys().copied().collect();
        seeded.sort_unstable();
        let mut disagreements = Vec::new();
        for i in seeded {
            let values = &reference.rec[&i];
            let name = instrs[i].split_whitespace().next().unwrap();
            if !reference.live[i] && name != "end" {
                continue;
            }
            let offset = offsets[i];
            let operands = if name.contains(".load") {
                let mut whole = BTreeSet::new();
                for value in values {
                    whole.extend(expected(&value.b));
                }
                let document = ask(format!("function=3&offset={offset}&direction=backward"));
                record(
                    format!("{} at {i} whole", instrs[i]),
                    document,
                    whole,
                    false,
                );
                1
            } else {
                values.len()
            };
            for (k, value) in values.iter().enumerate().take(operands) {
                let backward = ask(format!(
                    "function=3&offset={offset}&operand={k}&direction=backward"
                ));
                if let Ok(document) = &backward {
                    let both = ask(format!(
                        "function=3&offset={offset}&operand={k}&direction=both"
                    ));
                    let forward = ask(format!(
                        "function=3&offset={offset}&operand={k}&direction=forward"
                    ));
                    if let (Ok(both), Ok(forward)) = (both, forward) {
                        if ends(&both, "sources") != ends(document, "sources")
                            || ends(&both, "sinks") != ends(&forward, "sinks")
                        {
                            disagreements.push(format!(
                                "seed {seed} {} at {i} operand {k}: both/each direction differ",
                                instrs[i]
                            ));
                        }
                        // A seed node is never its own source unless the
                        // reference shows a cycle back to it.
                        for document in [document, &both] {
                            for node in document["sources"]["items"].as_array().unwrap() {
                                if node["seed"] == true {
                                    let leaf = leaf_of(node, &index_of);
                                    let cyc = value
                                        .b
                                        .iter()
                                        .any(|(k2, at)| *k2 == leaf.0.as_str() && *at == leaf.1);
                                    if !cyc {
                                        disagreements.push(format!(
                                            "seed {seed} {} at {i} operand {k}: seed listed as its own source without a cycle",
                                            instrs[i]
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                record(
                    format!("{} at {i} operand {k}", instrs[i]),
                    backward,
                    expected(&value.b),
                    false,
                );
            }
        }
        // Forward from every live leaf instruction.
        for i in 0..instrs.len() {
            let name = instrs[i].split_whitespace().next().unwrap();
            if !reference.live[i] {
                continue;
            }
            let leaf: Option<&'static str> = if plain(name).is_some_and(|(_, _, l)| l.is_some()) {
                Some("const")
            } else if name.contains(".load") {
                Some("load")
            } else if name == "global.get" {
                Some("global")
            } else if matches!(name, "call" | "call_indirect" | "call_ref") {
                Some("call")
            } else if name.contains(".atomic.rmw") {
                Some("atomic")
            } else if matches!(name, "table.get" | "table.size") {
                Some("table")
            } else if name == "memory.grow" {
                Some("memory")
            } else {
                None
            };
            let Some(leaf) = leaf else { continue };
            let want: BTreeSet<(String, usize)> = reference
                .sinks
                .iter()
                .filter(|(_, _, value)| value.f.iter().any(|(k, at)| *k == leaf && *at == i))
                .map(|(j, _, _)| ("sink".to_owned(), *j))
                .collect();
            let document = ask(format!(
                "function=3&offset={}&direction=forward",
                offsets[i]
            ));
            record(
                format!("{} at {i} forward", instrs[i]),
                document,
                want,
                true,
            );
        }
        // Dead instructions are refused.
        for i in 0..instrs.len() {
            let name = instrs[i].split_whitespace().next().unwrap();
            if !reference.live[i]
                && !matches!(name, "block" | "loop" | "if" | "else" | "end" | "try_table")
            {
                checked += 1;
                match ask(format!(
                    "function=3&offset={}&operand=0&direction=both",
                    offsets[i]
                )) {
                    Err((400, _)) => {}
                    other => failures.push(format!(
                        "seed {seed} dead {} at {i} not refused: {:?}",
                        instrs[i],
                        other.map(|_| "document")
                    )),
                }
            }
        }
        checked += disagreements.len();
        failures.append(&mut disagreements);
        if verbose && seed % 100 == 0 {
            eprintln!("seed {seed}: {checked} checks, {} failures", failures.len());
        }
    }
    eprintln!(
        "extended property: {checked} checks over {} modules ({skipped} skipped)",
        seeds.end - seeds.start
    );
    (checked, failures)
}

#[test]
fn extended_slices_match_the_reference() {
    let var = |name: &str| std::env::var(format!("REB_VALUE_FLOW_EXTENDED_{name}")).ok();
    let from: u64 = var("FROM").and_then(|t| t.parse().ok()).unwrap_or(0);
    let to: u64 = var("TO")
        .and_then(|t| t.parse().ok())
        .unwrap_or(DEFAULT_EXTENDED_SEEDS);
    let (checked, failures) = if let Some(list) = var("LIST") {
        let mut checked = 0;
        let mut failures = Vec::new();
        for seed in list.split(',') {
            let seed: u64 = seed.parse().unwrap();
            let (c, mut f) = run(seed..seed + 1, false);
            checked += c;
            failures.append(&mut f);
        }
        (checked, failures)
    } else {
        run(from..to, false)
    };
    assert!(checked > 0, "no checks ran");
    assert!(
        failures.is_empty(),
        "{} of {checked} checks failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(60)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
