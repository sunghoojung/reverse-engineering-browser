//! Tests of the readable view: the shared lift and store helpers, the corpus
//! writer `make wasm-readable-values-check` runs by this path, and the lifts
//! of loads, control, `br_table`, effects, proposals, windows and errors.
use super::*;
use generators::{value_module, value_program};
use wasmparser::{Validator, WasmFeatures};

mod bounds;
mod generators;
mod ordering;
mod pages;
mod properties;

fn store(bytes: &[u8]) -> tempfile::TempDir {
    use sha2::{Digest, Sha256};
    let directory = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(directory.path().join("blobs")).unwrap();
    let hash = hex::encode(Sha256::digest(bytes));
    std::fs::write(directory.path().join(format!("blobs/{hash}.bin")), bytes).unwrap();
    let record = json!({"protocol_version":1,"artifact_id":"7","session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/module.wasm",
        "mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,"content_path":format!("blobs/{hash}.bin")});
    std::fs::write(
        directory.path().join("manifest.jsonl"),
        format!("{record}\n"),
    )
    .unwrap();
    directory
}
fn lift_of(wat: &str, function: u32) -> Value {
    let bytes = wat::parse_str(wat).expect("fixture");
    let directory = store(&bytes);
    let text = pseudocode(directory.path(), "7", function, 0, MAX_LINE_LIMIT).unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    check_accounting(&document, &bytes);
    document
}
/// Every instruction is owned by one line and every range lies inside
/// the function body.
fn check_accounting(document: &Value, bytes: &[u8]) {
    let owned: u64 = document["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line[2].as_u64().unwrap())
        .sum();
    if document["status"] == "complete" && document["window"]["next_line_offset"].is_null() {
        assert_eq!(
            owned,
            document["instruction_count"].as_u64().unwrap(),
            "{document}"
        );
    }
    let start = document["byte_offset"].as_u64().unwrap();
    let end = document["byte_end"].as_u64().unwrap();
    assert!(end as usize <= bytes.len());
    for line in document["lines"].as_array().unwrap() {
        for range in line[3].as_array().unwrap() {
            let (a, b) = (range[0].as_u64().unwrap(), range[1].as_u64().unwrap());
            assert!(
                start <= a && a < b && b <= end,
                "{range} outside {start}..{end}"
            );
        }
    }
    let text_lines = document["text"].as_str().unwrap().lines().count();
    assert_eq!(text_lines, document["lines"].as_array().unwrap().len());
}
fn text(document: &Value) -> Vec<String> {
    document["text"]
        .as_str()
        .unwrap()
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

/// Lifts `function` and checks the reading is whole: status complete,
/// every instruction owned, and every code byte owned by exactly one line.
/// Returns the trimmed lines.
fn exact(wat: &str, function: u32) -> Vec<String> {
    let bytes = wat::parse_str(wat).expect("fixture");
    let document = lift_of(wat, function);
    assert_eq!(document["status"], "complete", "{}", document["text"]);
    assert_eq!(document["unowned_instructions"], 0);
    assert_eq!(document["repeated_instructions"], 0);
    assert_bytes_owned_once(&bytes, function);
    text(&document)
}
fn internal(
    bytes: &[u8],
    function: u32,
    cancelled: &AtomicBool,
    budget: Budget,
) -> (Lift, usize, usize) {
    let scanned = scan(bytes, function).unwrap();
    let body = scanned.body.clone().unwrap();
    let (lift, _) = lift(
        &scanned,
        &body,
        scanned.type_index.unwrap(),
        function,
        cancelled,
        budget,
    )
    .unwrap();
    let mut locals = body.get_locals_reader().unwrap();
    for _ in 0..locals.get_count() {
        locals.read().unwrap();
    }
    (lift, locals.original_position(), body.range().end)
}
fn assert_bytes_owned_once(bytes: &[u8], function: u32) {
    let (lift, start, end) = internal(bytes, function, &AtomicBool::new(false), BUDGET);
    let mut owners = vec![0u32; end - start];
    for line in &lift.lines {
        for &instruction in &line.owned {
            for byte in lift.starts[instruction as usize]..lift.ends[instruction as usize] {
                owners[byte as usize - start] += 1;
            }
        }
    }
    let wrong: Vec<usize> = owners
        .iter()
        .enumerate()
        .filter(|(_, count)| **count != 1)
        .map(|(byte, _)| byte + start)
        .collect();
    assert!(wrong.is_empty(), "bytes not owned exactly once: {wrong:?}");
}

/// Imports that can throw, and a function whose handler reads p0.
fn throwing(body: &str) -> String {
    format!(
        r#"(module (import "env" "thr" (func $thr (param i32)))
                 (import "env" "f" (func $f (param i32) (result i32)))
                 (func (param i32 i32) (result i32 i32) {body}))"#
    )
}

/// Writes the corpus `make wasm-readable-values-check` runs in V8 and
/// compares with each listing: one JSON line per valid program with its
/// module bytes and lifted text. The hand cases are the handler-reads-a-
/// local shapes the effect-order checks once missed.
#[test]
#[ignore = "make wasm-readable-values-check writes the corpus it checks"]
fn write_value_corpus() {
    let path = std::env::var("REB_WASM_READABLE_VALUES_OUTPUT").expect("an output path");
    let seeds: u64 = std::env::var("REB_WASM_READABLE_VALUES_SEEDS")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(3_000);
    let hand = [
        "block try_table (catch_all 0) i32.const 5 local.tee 0 i32.const 1 call $thr drop end end local.get 0 local.get 1",
        "block try_table (catch_all 0) i32.const 13 call $f i32.const 5 local.set 0 drop end end local.get 0 local.get 1",
        "block try_table (catch_all 0) local.get 0 call $f local.set 1 local.get 1 call $thr end end local.get 0 local.get 1",
        // A tail callee that throws: the exception escapes the handler.
        "block try_table (catch_all 0) i32.const 13 return_call $mv end end local.get 0 local.get 1",
        "block try_table (catch_all 0) local.get 0 return_call $mv end end local.get 0 local.get 1",
        // Legacy try: a write before a call its catch arm can observe,
        // and a catch arm whose call an outer try catches.
        "try i32.const 5 local.tee 0 i32.const 1 call $thr drop catch_all end local.get 0 local.get 1",
        "try try i32.const 1 call $thr catch_all i32.const 5 local.tee 0 i32.const 1 call $thr drop end catch_all end local.get 0 local.get 1",
    ];
    let mut programs: Vec<(String, String)> = hand
        .iter()
        .enumerate()
        .map(|(index, body)| (format!("hand-{index}"), value_module(body)))
        .collect();
    programs.extend((0..seeds).map(|seed| (seed.to_string(), value_program(seed))));
    let mut out = String::new();
    let mut invalid = 0;
    for (seed, wat) in programs {
        let bytes = wat::parse_str(&wat).unwrap();
        if Validator::new_with_features(WasmFeatures::all())
            .validate_all(&bytes)
            .is_err()
        {
            invalid += 1;
            continue;
        }
        let directory = store(&bytes);
        let document: Value =
            serde_json::from_str(&pseudocode(directory.path(), "7", 7, 0, MAX_LINE_LIMIT).unwrap())
                .unwrap();
        out.push_str(
            &json!({"seed": seed, "wasm": hex::encode(&bytes), "body": wat.rsplit_once("(local i32 i32)").map(|(_, body)| body.trim()),
                "text": document["text"], "status": document["status"], "fallbacks": document["fallback_count"],
                "exception_handlers": document["fallbacks"]["exception_handler"], "next": document["window"]["next_line_offset"]})
            .to_string(),
        );
        out.push('\n');
    }
    assert!(
        invalid * 20 < seeds as usize,
        "{invalid} of {seeds} programs do not validate"
    );
    std::fs::write(path, out).unwrap();
}

#[test]
fn folds_loads_arithmetic_calls_and_names_from_the_module() {
    let document = lift_of(
        r#"(module (import "env" "log" (func (param i32)))
                (memory 1)
                (func $helper (param i32) (result i32) local.get 0)
                (func (export "run") (param i32) (result i32) (local i32 i32)
                  local.get 0 i32.load offset=8 i32.const 1 i32.add local.set 2
                  local.get 2 call $helper call 0
                  local.get 0 local.get 2 i32.store8 offset=3 align=1
                  local.get 2))"#,
        2,
    );
    assert_eq!(document["schema"], "wasm-pseudocode-v1");
    assert_eq!(document["status"], "complete");
    assert_eq!(document["name"], "run");
    assert_eq!(document["name_source"], "export");
    assert_eq!(document["params"], 1);
    assert_eq!(document["locals"], 2);
    assert_eq!(document["fallback_count"], 0);
    let lines = text(&document);
    assert_eq!(lines[0], "func run(p0: i32) -> i32 {");
    assert_eq!(lines[1], "var l1, l2: i32");
    assert!(
        lines.contains(&"l2 = i32.load(p0, offset 8) + 1".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"env.log(helper(l2))".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"i32.store8(p0, offset 3) = l2".to_owned()),
        "{lines:?}"
    );
    assert_eq!(lines.last().unwrap(), "}");
    assert!(lines.contains(&"return l2".to_owned()), "{lines:?}");
    let callees = document["callees"].as_array().unwrap();
    assert!(callees.contains(&json!([0, "env.log", "import"])));
    assert!(callees.contains(&json!([1, "helper", "name_section"])));
    // The folded load line covers the four instructions it came from as
    // one contiguous range.
    let position = lines
        .iter()
        .position(|line| line.starts_with("l2 = i32.load"))
        .unwrap();
    let line = &document["lines"][position];
    assert_eq!(line[2], 5);
    assert_eq!(line[3].as_array().unwrap().len(), 1);
}

#[test]
fn structured_control_reads_as_blocks_with_labels_only_where_targeted() {
    let document = lift_of(
        r#"(module (func (param i32) (result i32) (local i32)
                block $out
                  loop $again
                    local.get 1 i32.const 1 i32.add local.set 1
                    local.get 1 local.get 0 i32.lt_s br_if $again
                    local.get 1 i32.const 100 i32.gt_u br_if $out
                  end
                end
                local.get 0
                if (result i32) i32.const 1 else i32.const 2 end))"#,
        0,
    );
    let lines = text(&document);
    assert!(lines.contains(&"block L1 {".to_owned()), "{lines:?}");
    assert!(lines.contains(&"loop L2 {".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"br_if L2 (l1 < p0)".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"br_if L1 (l1 >u 100)".to_owned()),
        "{lines:?}"
    );
    assert!(lines.contains(&"if (p0) {".to_owned()), "{lines:?}");
    assert!(lines.contains(&"} else {".to_owned()), "{lines:?}");
    let slot = lines
        .iter()
        .find(|line| line.ends_with(" = 1"))
        .unwrap()
        .clone();
    let name = slot.trim_end_matches(" = 1");
    assert!(lines.contains(&format!("{name} = 2")), "{lines:?}");
    assert!(lines.contains(&format!("return {name}")), "{lines:?}");
    assert_eq!(document["nesting"]["max_depth"], 2);
    assert_eq!(document["nesting"]["loop"], 1);
    let frames = document["frames"].as_array().unwrap();
    assert!(
        frames
            .iter()
            .any(|frame| frame[3] == "loop" && frame[2] == 2)
    );
    // Lines are indented by depth.
    let raw = document["text"].as_str().unwrap();
    assert!(raw.contains("\n    loop L2 {\n"), "{raw}");
}

#[test]
fn br_table_reads_as_a_switch_and_call_indirect_names_type_and_table() {
    let document = lift_of(
        r#"(module (type $t (func (param i32) (result i32))) (table 4 funcref)
                (func (param i32) (result i32)
                  block block block
                    local.get 0 br_table 0 1 1 2 0
                  end i32.const 10 return
                  end i32.const 20 return
                  end
                  i32.const 7 local.get 0 call_indirect (type $t)))"#,
        0,
    );
    let lines = text(&document);
    assert!(lines.contains(&"block x3 L1..L3 {".to_owned()), "{lines:?}");
    assert!(lines.contains(&"switch (p0) {".to_owned()), "{lines:?}");
    assert!(lines.contains(&"case 0: br L3".to_owned()), "{lines:?}");
    assert!(lines.contains(&"case 1-2: br L2".to_owned()), "{lines:?}");
    assert!(lines.contains(&"case 3: br L1".to_owned()), "{lines:?}");
    assert!(lines.contains(&"default: br L3".to_owned()), "{lines:?}");
    assert!(lines.contains(&"return 10".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"return call_indirect(7; index p0, type 0, table 0)".to_owned()),
        "{lines:?}"
    );
    assert_eq!(document["nesting"]["br_table"], 1);
}

#[test]
fn effects_keep_their_order_through_temporaries() {
    let document = lift_of(
        r#"(module (import "env" "f" (func (result i32))) (global $g (mut i32) (i32.const 0))
                (func (param i32) (result i32)
                  call 0
                  i32.const 5 global.set $g
                  local.get 0
                  i32.const 9 local.set 0
                  i32.add
                  global.get $g
                  i32.add))"#,
        1,
    );
    let lines = text(&document);
    // The call ran before the global was written, and the old p0 was read
    // before p0 was set: both become temporaries first.
    let call = lines
        .iter()
        .position(|line| line.ends_with("= env.f()"))
        .unwrap();
    let global = lines.iter().position(|line| line == "g0 = 5").unwrap();
    let read = lines
        .iter()
        .position(|line| line.ends_with("= p0"))
        .unwrap();
    let write = lines.iter().position(|line| line == "p0 = 9").unwrap();
    assert!(call < global && read < write, "{lines:?}");
    assert!(document["spill_count"].as_u64().unwrap() >= 2);
}

#[test]
fn unreachable_code_and_unmodelled_operators_stay_raw_and_counted() {
    let document = lift_of(
        r#"(module (func (param i32) (result i32)
                block (result i32)
                  local.get 0 br 0
                  i32.const 1 i32.const 2 i32.add drop
                end))"#,
        0,
    );
    let lines = text(&document);
    assert_eq!(document["fallbacks"]["unreachable_code"], 4);
    assert_eq!(document["fallback_count"], 4);
    assert!(
        lines.iter().any(|line| line.starts_with("i32.const")),
        "{lines:?}"
    );
    assert!(
        document["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o.as_str().unwrap().contains("raw fallback"))
    );
    let kinds: Vec<u64> = document["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line[1].as_u64().unwrap())
        .collect();
    assert_eq!(kinds.iter().filter(|kind| **kind == 6).count(), 4);
}

#[test]
fn every_proposal_decodes_to_lines_that_account_for_each_instruction() {
    // Multi-value, SIMD lanes, atomics, bulk memory, reference types,
    // tail calls, exceptions and GC: folded or raw, never dropped.
    let document = lift_of(
        r#"(module
                (type $pair (func (result i32 i64)))
                (type $s (struct (field i32)))
                (memory 1 1 shared) (table 2 funcref) (tag $e (param i32))
                (func $two (type $pair) i32.const 1 i64.const 2)
                (func (param i32 v128) (result i32)
                  (local (ref null $s))
                  call $two drop
                  local.get 1 i32x4.extract_lane 2 drop
                  local.get 1 local.get 1 i8x16.shuffle 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 drop
                  local.get 0 i32.const 1 i32.atomic.rmw.add offset=4 drop
                  local.get 0 i32.const 0 i32.const 4 memory.fill
                  ref.null func drop
                  i32.const 3 struct.new $s local.set 2
                  block $h (result i32)
                    try_table (catch $e $h)
                      local.get 0 throw $e
                    end
                    i32.const 0
                  end
                  drop
                  block $n
                    local.get 2 br_on_null $n drop
                  end
                  local.get 0
                  return_call 2)
                (func (param i32) (result i32) local.get 0))"#,
        1,
    );
    assert_eq!(document["status"], "complete");
    assert_eq!(document["unknown_operands"], 0, "{}", document["text"]);
    let lines = text(&document);
    assert!(
        lines
            .iter()
            .any(|line| line.contains(", ") && line.ends_with("= two()")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"drop(i32x4.extract_lane(p1, lane: 2))".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("drop(i32.atomic.rmw.add(p0, 1, offset 4))")),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"memory.fill(p0, 0, 4)".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("try_table catch tag 0 -> L")),
        "{lines:?}"
    );
    assert!(lines.contains(&"throw tag 0(p0)".to_owned()), "{lines:?}");
    assert!(
        lines.contains(&"return_call f2(p0)".to_owned()),
        "{lines:?}"
    );
    assert_eq!(document["fallbacks"]["exception_handler"], 1);
    assert_eq!(document["fallbacks"]["gc_branch"], 1);
    assert!(
        lines.contains(&"drop(ref.null(funcref))".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("br_on_null")),
        "{lines:?}"
    );
}

#[test]
fn windows_page_lines_and_limits_are_named() {
    let mut body = String::new();
    for _ in 0..50 {
        body.push_str("local.get 0 i32.const 1 i32.add local.set 0\n");
    }
    let wat = format!("(module (func (param i32) {body}))");
    let bytes = wat::parse_str(&wat).unwrap();
    let directory = store(&bytes);
    let first: Value =
        serde_json::from_str(&pseudocode(directory.path(), "7", 0, 0, 10).unwrap()).unwrap();
    assert_eq!(first["window"]["lines"], 10);
    assert_eq!(first["window"]["next_line_offset"], 10);
    assert_eq!(first["line_count"], 52);
    let last: Value =
        serde_json::from_str(&pseudocode(directory.path(), "7", 0, 50, 10).unwrap()).unwrap();
    assert_eq!(last["window"]["lines"], 2);
    assert!(last["window"]["next_line_offset"].is_null());
    assert_eq!(
        pseudocode(directory.path(), "7", 0, 53, 10)
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        pseudocode(directory.path(), "7", 0, 0, 0)
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        pseudocode(directory.path(), "7", 0, 0, MAX_LINE_LIMIT + 1)
            .unwrap_err()
            .status,
        400
    );
    assert_eq!(
        pseudocode(directory.path(), "7", 1, 0, 10)
            .unwrap_err()
            .status,
        404
    );
}

#[test]
fn deep_expressions_are_split_and_long_names_quoted() {
    let mut body = String::from("local.get 0");
    for _ in 0..40 {
        body.push_str(" i32.const 3 i32.mul");
    }
    let wat = format!(
        r#"(module (func (export "p1") (param i32) (result i32) {body})
                (func (export "a b\n") (result i32) i32.const 0 call 0))"#
    );
    let document = lift_of(&wat, 0);
    assert_eq!(document["name"], "\"p1\"");
    assert!(document["spill_count"].as_u64().unwrap() >= 3);
    for line in text(&document) {
        assert!(
            line.matches('(').count() <= MAX_EXPR_DEPTH as usize + 2,
            "{line}"
        );
    }
    let caller = lift_of(&wat, 1);
    assert_eq!(caller["name"], "\"a b\\n\"");
    assert!(
        text(&caller).contains(&"return \"p1\"(0)".to_owned()),
        "{:?}",
        text(&caller)
    );
}

#[test]
fn malformed_imported_and_oversized_inputs_get_named_errors() {
    let bytes = wat::parse_str(r#"(module (import "env" "f" (func)) (func nop))"#).unwrap();
    let directory = store(&bytes);
    let imported = pseudocode(directory.path(), "7", 0, 0, 10).unwrap_err();
    assert_eq!(imported.status, 404);
    assert!(imported.message.contains("imported"));
    let mut bad = bytes.clone();
    let last = bad.len() - 1;
    bad[last] = 0x01;
    let directory = store(&bad);
    assert_eq!(
        pseudocode(directory.path(), "7", 1, 0, 10)
            .unwrap_err()
            .status,
        422
    );
    let directory = store(b"\0asm\x01\0\0\0\x0a");
    assert_eq!(
        pseudocode(directory.path(), "7", 0, 0, 10)
            .unwrap_err()
            .status,
        422
    );
}
