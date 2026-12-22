//! Observed instructions: the rows a run keeps of each, that observing changes
//! nothing the module can see, and what a request may not name.
use super::*;

fn at(bytes: &[u8], operator: &str) -> Vec<u64> {
    let mut found = Vec::new();
    for body in scan(bytes).unwrap().bodies {
        let reader = wasmparser::BinaryReader::new(&bytes[body.clone()], body.start);
        let mut operators = wasmparser::FunctionBody::new(reader)
            .get_operators_reader()
            .unwrap();
        while !operators.eof() {
            let (op, offset) = operators.read_with_offset().unwrap();
            if crate::wasm::mnemonic(&op) == operator {
                found.push(offset as u64);
            }
        }
    }
    found
}

/// The program `words` as the fixture's machine expects it, encrypted.
fn program(words: &[u32]) -> Value {
    let mut key = 7u32;
    let mut memory = 7u32.to_le_bytes().to_vec();
    memory.resize(60, 0);
    for word in words {
        memory.extend_from_slice(&(word ^ key).to_le_bytes());
        key = key.wrapping_add(*word);
    }
    json!([{"offset": 4, "hex": hex::encode(memory)}])
}

fn observed(source: &[u8], extra: Value) -> (Value, Vec<Vec<u32>>) {
    let (request, limits) = request(extra);
    let (record, bytes) = execute(&request, limits, source, Instant::now()).unwrap();
    let rows = &record["observed"];
    let start = rows["at"].as_u64().unwrap() as usize;
    let kept = &bytes.unwrap_or_default()[start..];
    assert_eq!(rows["length"], kept.len());
    assert_eq!(rows["sha256"], digest(kept));
    let rows = kept
        .chunks_exact(rows["row_bytes"].as_u64().unwrap() as usize)
        .map(|row| {
            let (words, rest) = row.as_chunks::<4>();
            assert!(rest.is_empty());
            words.iter().map(|word| u32::from_le_bytes(*word)).collect()
        })
        .collect();
    (record, rows)
}

#[test]
fn rows_show_what_each_step_read_and_chose() {
    let bytes = module(&fixture("machine.wat"));
    let dispatch = at(&bytes, "call_indirect")[0];
    // The last store of `$fetch` moves the counter past the word it read.
    let fetched = at(&bytes, "i32.store")[2];
    let run = json!({"args":[{"type":"i64","value":"1"}],
        "memory_writes": program(&[1, 5, 2, 1, 300, 0]),
        "memory_reads": [{"offset":12,"length":4}]});
    let plain = request(run.clone());
    let (plain, _) = execute(&plain.0, plain.1, &bytes, Instant::now()).unwrap();
    assert_eq!(plain["observed"], Value::Null);
    let mut watched = run;
    watched["observe"] = json!({"sites":[dispatch, fetched],
        "memory":[{"offset":0,"length":4},{"offset":8,"length":4}]});
    let (record, rows) = observed(&bytes, watched);
    // Each row is the site, the number chosen by, the counter and the word.
    assert_eq!(
        rows,
        [
            [1, 0, 0, 1],
            [0, 1, 1, 1],
            [1, 0, 1, 5],
            [1, 0, 2, 2],
            [0, 2, 3, 2],
            [1, 0, 3, 1],
            [0, 1, 4, 1],
            [1, 0, 4, 300],
            [1, 0, 5, 0],
            [0, 0, 6, 0],
        ]
    );
    let shown = &record["observed"];
    assert_eq!(shown["complete"], true);
    assert_eq!(shown["rows"], 10);
    assert_eq!(shown["read"], 1);
    assert_eq!(shown["sites"][0]["operator"], "call_indirect");
    assert_eq!(shown["sites"][0]["chooses"], true);
    assert_eq!(shown["sites"][0]["function_index"], 4);
    assert_eq!(shown["sites"][1]["operator"], "i32.store");
    assert_eq!(shown["sites"][1]["chooses"], false);
    // The module saw nothing of it.
    assert_eq!(record["results"], plain["results"]);
    assert_eq!(record["results"][0]["value"], "310");
    assert_eq!(record["memory_reads"], plain["memory_reads"]);
    assert_eq!(record["function"], plain["function"]);
}

#[test]
fn observed_rows_are_stored_and_read_in_pages() {
    let bytes = module(&fixture("machine.wat"));
    let body = json!({"export":"run","args":[{"type":"i64","value":"1"}],
        "memory_writes": program(&[2, 0]),
        "memory_reads": [{"offset":0,"length":8}],
        "observe": {"sites": at(&bytes, "call_indirect")}});
    let (directory, record) = store::run_stored(&bytes, body);
    let id = record["run_id"].as_str().unwrap();
    let page = |start, length| memory(directory.path(), id, 1, start, length).unwrap();
    let whole = page(0, 1000);
    assert_eq!(whole["hex"], "00000000020000000000000000000000");
    assert_eq!(whole["total"], 16);
    assert_eq!(whole["next_start"], Value::Null);
    assert_eq!(whole["sha256"], record["observed"]["sha256"]);
    assert_eq!(page(4, 4)["hex"], "02000000");
    assert_eq!(page(4, 4)["next_start"], 8);
    // The read the request made keeps its own index and bytes.
    let own = memory(directory.path(), id, 0, 0, 1000).unwrap();
    assert_eq!(own["hex"], "0200000009000000");
    assert!(memory(directory.path(), id, 2, 0, 1).is_err());
}

#[test]
fn a_br_table_shows_the_number_it_chose_by() {
    let bytes = module(&fixture("machine.wat"));
    let site = at(&bytes, "br_table")[0];
    for (case, result) in [("0", "10"), ("1", "11"), ("9", "12")] {
        let (record, rows) = observed(
            &bytes,
            json!({"export":"pick","args":[{"type":"i32","value":case}],"observe":{"sites":[site]}}),
        );
        assert_eq!(rows, [[0, case.parse().unwrap()]]);
        assert_eq!(record["results"][0]["value"], result);
    }
}

#[test]
fn a_module_without_a_table_or_memory_is_observed_too() {
    let bytes = module(
        "(module (func (export \"run\") (param i32) (result i32) (if (result i32) (local.get 0) (then (i32.const 3)) (else (i32.const 4)))))",
    );
    let site = at(&bytes, "if")[0];
    let ending = at(&bytes, "end")[1];
    let (record, rows) = observed(
        &bytes,
        json!({"args":[{"type":"i32","value":"-1"}],"observe":{"sites":[ending, site]}}),
    );
    assert_eq!(rows, [[1, u32::MAX], [0, 0]]);
    assert_eq!(record["results"][0]["value"], "3");
}

#[test]
fn a_run_stops_and_says_so_when_it_keeps_no_more_rows() {
    let bytes = module("(module (memory 16) (func (export \"run\") (loop $again (br $again))))");
    let site = at(&bytes, "br")[0];
    let (record, rows) = observed(
        &bytes,
        json!({"limits":{"deadline_ms":10_000},
            "observe":{"sites":[site],"memory":[{"offset":0,"length":1_048_568}]}}),
    );
    assert_eq!(record["outcome"]["status"], "observation_limit");
    assert_eq!(record["observed"]["complete"], false);
    // 1 MiB a row, so every row that fits was kept whole.
    assert_eq!(rows.len(), MAX_OBSERVED_BYTES >> 20);
}

#[test]
fn a_request_names_instructions_and_memory_that_exist() {
    let bytes = module(&fixture("machine.wat"));
    let site = at(&bytes, "call_indirect")[0];
    let refused = |observe: Value| {
        let (request, limits) =
            request(json!({"observe": observe,"args":[{"type":"i64","value":"1"}]}));
        let error = execute(&request, limits, &bytes, Instant::now()).unwrap_err();
        assert_eq!(error.status, 400, "{}", error.message);
        error.message
    };
    assert!(refused(json!({"sites":[site + 1]})).contains("begins at byte"));
    assert!(refused(json!({"sites":[3]})).contains("begins at byte 3"));
    assert!(refused(json!({"sites":[site, site]})).contains("twice"));
    assert!(
        refused(json!({"sites":[site],"memory":[{"offset":65_535,"length":2}]}))
            .contains("does not fit memory 0")
    );
    for observe in [
        json!({"sites":[]}),
        json!({"sites":[site],"memory":[{"offset":0,"length":0}]}),
    ] {
        let body = json!({"artifact_id":"1","sha256":"0".repeat(64),"export":"run",
            "confirm_offline_execution":true,"observe":observe});
        assert!(Request::parse(&serde_json::to_vec(&body).unwrap()[..]).is_err());
    }
}
