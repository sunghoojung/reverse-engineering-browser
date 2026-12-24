//! Property test for `wasm-value-flow-v2`: a typed generator of valid modules
//! and an independent flow-sensitive reference.
//!
//! The reference tracks, for every value, the set of leaves it is built from
//! backward (`b`: params, local zero values, constants, globals, loads and
//! call results) and the set it carries forward (`f`), through locals, joins,
//! loop back edges (to a fixpoint) and same-block constant-address stores. For
//! every operand of every reachable instruction the slice's backward sources
//! must equal the reference's `b`; for every reachable constant the slice's
//! forward sinks must be exactly the consumers whose operand carries it; every
//! unreachable instruction must be refused. Each class of wrong slice found by
//! review stays caught: producer seeds that skipped the leaf rules, seeds that
//! are also their own source around a loop, sinks hidden by a source role.
//!
//! Seeds are deterministic; `REB_VALUE_FLOW_FUZZ_SEEDS` raises the count.
mod generator;
mod reference;

use crate::{wasm_def_use::Module, wasm_graph::Artifact, wasm_value_flow};
use generator::{generate, module_text};
use reference::{Leaf, analyze};
use serde_json::Value;
use sha2::Digest;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;

const NLOC: usize = 5;
const DEFAULT_SEEDS: u64 = 120;
/// Seeds past the default range that each produced a node that is both ends
/// of a slice (a call or load whose result returns to its own operand around
/// a back edge); a mutation that let a source role hide a sink failed only on
/// these.
const PINNED_SEEDS: [u64; 3] = [122, 254, 281];

/// Ends the reference models: exact flow and address operands. Possible flow
/// through memory cells and control dependence are classes it does not have.
fn exact_end(node: &Value) -> bool {
    !matches!(node["class"].as_str(), Some("memory_may" | "control"))
}

fn leaf_of(node: &Value, index_of: &HashMap<u64, usize>) -> (String, usize) {
    let kind = node["kind"].as_str().unwrap();
    let at = |key: &str| node[key].as_u64().unwrap() as usize;
    match kind {
        "param" => ("param".into(), at("local")),
        "local_init" => ("init".into(), at("local")),
        "const" | "load" | "global_get" | "call" | "import_call" => {
            let name = match kind {
                "global_get" => "global",
                "import_call" => "call",
                other => other,
            };
            let offset = node["byte_offset"].as_u64().unwrap();
            (
                name.into(),
                index_of.get(&offset).copied().unwrap_or(usize::MAX),
            )
        }
        other => (other.into(), node["byte_offset"].as_u64().unwrap() as usize),
    }
}

/// Prints the module of the seeds in `REB_VALUE_FLOW_FUZZ_DUMP` (comma
/// separated), with instruction indices, to read a disagreement.
#[test]
#[ignore]
fn dump_generated_module() {
    for seed in std::env::var("REB_VALUE_FLOW_FUZZ_DUMP")
        .unwrap_or_default()
        .split(',')
        .filter_map(|seed| seed.trim().parse::<u64>().ok())
    {
        eprintln!("seed {seed}:");
        for (index, line) in generate(seed).iter().enumerate() {
            eprintln!("{index:4} {line}");
        }
    }
}

/// Prints the slice of one query on one generated module:
/// `REB_VALUE_FLOW_FUZZ_SLICE=seed:instruction[:operand]:direction`.
#[test]
#[ignore]
fn dump_slice_of_generated_module() {
    let spec = std::env::var("REB_VALUE_FLOW_FUZZ_SLICE").unwrap_or_default();
    let parts: Vec<&str> = spec.split(':').collect();
    let (seed, instruction, direction) = (
        parts[0].parse::<u64>().unwrap(),
        parts[1].parse::<usize>().unwrap(),
        *parts.last().unwrap(),
    );
    let operand = (parts.len() == 4).then(|| parts[2]);
    let body = generate(seed);
    let bytes = wat::parse_str(module_text(&body)).unwrap();
    let module = Module::read(&bytes).unwrap();
    let mut reader = module.bodies[1].get_operators_reader().unwrap();
    let mut offsets = Vec::new();
    while !reader.eof() {
        offsets.push(reader.read_with_offset().unwrap().1 as u64);
    }
    let index_of: HashMap<u64, usize> = offsets.iter().enumerate().map(|(i, o)| (*o, i)).collect();
    let mut query = format!(
        "function=2&offset={}&direction={direction}&interprocedural=false&node_limit=100000&source_limit=100000&sink_limit=100000",
        offsets[instruction]
    );
    if let Some(operand) = operand {
        query.push_str(&format!("&operand={operand}"));
    }
    let artifact = Artifact {
        bytes: bytes.clone(),
        artifact_id: Value::from("1"),
        sha256: Value::from(hex::encode(sha2::Sha256::digest(&bytes))),
        cut_short: None,
    };
    let request = wasm_value_flow::parse_query(&query).unwrap();
    let document =
        wasm_value_flow::value_flow_of(&artifact, &request, &AtomicBool::new(false)).unwrap();
    eprintln!(
        "status {} omissions {}",
        document["status"], document["omissions"]
    );
    for node in document["nodes"].as_array().unwrap() {
        let at = index_of
            .get(&node["byte_offset"].as_u64().unwrap())
            .map_or("-".to_owned(), |i| i.to_string());
        eprintln!(
            "node {} at {at} {} {} class={} role={} parent={} edge={} through={} locals={} text={}",
            node["id"],
            node["kind"],
            node["direction"],
            node["class"],
            node["role"],
            node["parent"],
            node["edge"]["kind"],
            node["edge"]["through"]["kind"],
            node["edge"]["locals"],
            node["text"]
        );
    }
    for list in ["sources", "sinks"] {
        for item in document[list]["items"].as_array().unwrap() {
            let at = index_of
                .get(&item["byte_offset"].as_u64().unwrap())
                .map_or("-".to_owned(), |i| i.to_string());
            eprintln!(
                "{list} {} at {at} {} class={}",
                item["id"], item["kind"], item["class"]
            );
        }
    }
}

#[test]
fn slices_match_a_flow_sensitive_reference_on_generated_modules() {
    let seeds: u64 = std::env::var("REB_VALUE_FLOW_FUZZ_SEEDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(DEFAULT_SEEDS);
    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0usize;
    let mut validator_features = wasmparser::WasmFeatures::all();
    validator_features.remove(wasmparser::WasmFeatures::COMPONENT_MODEL);
    let all: Vec<u64> = (0..seeds)
        .chain(PINNED_SEEDS.into_iter().filter(|seed| *seed >= seeds))
        .collect();
    for seed in all {
        let body = generate(seed);
        let text = module_text(&body);
        let bytes =
            wat::parse_str(&text).unwrap_or_else(|error| panic!("seed {seed}: {error}\n{text}"));
        wasmparser::Validator::new_with_features(validator_features)
            .validate_all(&bytes)
            .unwrap_or_else(|error| panic!("seed {seed} does not validate: {error}\n{text}"));
        let module = Module::read(&bytes).unwrap();
        let mut reader = module.bodies[1].get_operators_reader().unwrap();
        let mut offsets = Vec::new();
        while !reader.eof() {
            offsets.push(reader.read_with_offset().unwrap().1 as u64);
        }
        assert_eq!(
            offsets.len(),
            body.len() + 1,
            "seed {seed}: one instruction per line"
        );
        let index_of: HashMap<u64, usize> =
            offsets.iter().enumerate().map(|(i, o)| (*o, i)).collect();
        let mut instrs = body.clone();
        instrs.push("end".into());
        let reference = analyze(&instrs);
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
        let mut dead = Vec::new();
        let mut disagreements: Vec<String> = Vec::new();
        let mut seeded: Vec<usize> = reference.rec.keys().copied().collect();
        seeded.sort_unstable();
        for i in seeded {
            let values = &reference.rec[&i];
            let name = instrs[i].split_whitespace().next().unwrap();
            if !reference.live[i] && name != "end" {
                continue;
            }
            let offset = offsets[i];
            let operands = if name == "i32.load" {
                let mut whole = BTreeSet::new();
                for value in values {
                    whole.extend(expected(&value.b));
                }
                let document = ask(format!("function=2&offset={offset}&direction=backward"));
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
                    "function=2&offset={offset}&operand={k}&direction=backward"
                ));
                // Both directions at once must give the same sources as
                // backward alone and the same sinks as forward alone: a node
                // that is both ends of the slice keeps both.
                if let Ok(document) = &backward {
                    let both = ask(format!(
                        "function=2&offset={offset}&operand={k}&direction=both"
                    ));
                    let forward = ask(format!(
                        "function=2&offset={offset}&operand={k}&direction=forward"
                    ));
                    if let (Ok(both), Ok(forward)) = (both, forward) {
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
                        if ends(&both, "sources") != ends(document, "sources")
                            || ends(&both, "sinks") != ends(&forward, "sinks")
                        {
                            disagreements.push(format!(
                                "seed {seed} {} at {i} operand {k}: both gives sources {:?} sinks {:?}, backward {:?}, forward {:?}",
                                instrs[i],
                                ends(&both, "sources"),
                                ends(&both, "sinks"),
                                ends(document, "sources"),
                                ends(&forward, "sinks")
                            ));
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
        for i in 0..instrs.len() {
            let name = instrs[i].split_whitespace().next().unwrap();
            if name == "i32.const" && reference.live[i] {
                let want: BTreeSet<(String, usize)> = reference
                    .sinks
                    .iter()
                    .filter(|(_, _, value)| value.f.contains(&("const", i)))
                    .map(|(j, _, _)| ("sink".to_owned(), *j))
                    .collect();
                let document = ask(format!(
                    "function=2&offset={}&direction=forward",
                    offsets[i]
                ));
                record(
                    format!("{} at {i} forward", instrs[i]),
                    document,
                    want,
                    true,
                );
            }
            if !reference.live[i]
                && !matches!(
                    name,
                    "block"
                        | "loop"
                        | "if"
                        | "else"
                        | "end"
                        | "i32.const"
                        | "local.get"
                        | "global.get"
                )
            {
                dead.push(i);
            }
        }
        checked += disagreements.len();
        failures.append(&mut disagreements);
        for i in dead {
            checked += 1;
            match ask(format!(
                "function=2&offset={}&operand=0&direction=both",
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
    eprintln!("value-flow property: {checked} checks over {seeds} modules");
    assert!(checked > seeds as usize * 20, "only {checked} checks ran");
    assert!(
        failures.is_empty(),
        "{} of {checked} checks failed:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
