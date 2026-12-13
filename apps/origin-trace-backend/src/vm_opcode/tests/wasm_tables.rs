//! WebAssembly element tables and frames in the dispatch classification:
//! real slot indexes, whole expansion, shared slot sets and `try_table`.
use super::*;

/// Element slots are real table indexes: a segment at offset 1 starts at
/// slot 1, a second segment at offset 5 starts at slot 5, and the empty
/// slots in between are not renumbered.
#[test]
fn wasm_element_tables_keep_real_slot_indexes_across_offset_segments() {
    let bytes = include_bytes!(
        "../../../../../tools/fixtures/dispatch-shapes/handler-table-interpreter.wasm"
    );
    let (_, _, document) = analyze_artifact(bytes, "wasm", &[]);
    let workspace = &document["workspaces"][0];
    let element = workspace["handler_tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["kind"] == "element")
        .unwrap();
    assert_eq!(element["table_index"], 0);
    assert_eq!(element["entry_count"], 5);
    let slots = element["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cluster| {
            (
                cluster["target"].as_u64().unwrap(),
                cluster["selectors"].clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        slots,
        [
            (0, json!([1])),
            (1, json!([2])),
            (2, json!([3])),
            (3, json!([5])),
            (4, json!([6])),
        ]
    );
    assert_eq!(
        element["segments"],
        json!([
            {"segment_index":0,"placement":"placed","offset":1,"global_index":null,"entry_count":3},
            {"segment_index":1,"placement":"placed","offset":5,"global_index":null,"entry_count":2},
        ])
    );
    assert_schema(&document);
}

/// An element table of more than a million slots is expanded whole.
/// Producers before 2.21.0 left one past 1,000,000 slots unexpanded and
/// named it `element-table-limit`.
#[test]
fn large_element_tables_are_expanded() {
    let slots = 1_000_001;
    let text = format!(
        r#"(module (memory 1)
              (type $t (func (param i32) (result i32)))
              (table {slots} funcref)
              (func $h (type $t) (local.get 0))
              (elem (i32.const 0) func {})
              (func (export "run") (param $code i32) (param $len i32) (result i32)
                (local $pc i32) (local $acc i32)
                (block $exit (loop $again
                  (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
                  (local.set $acc (call_indirect (type $t) (local.get $acc)
                    (i32.load8_u (i32.add (local.get $code) (local.get $pc)))))
                  (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
                  (br $again)))
                (local.get $acc)))"#,
        "$h ".repeat(slots)
    );
    let bytes = wat::parse_str(text).unwrap();
    let (root, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let workspace = &document["workspaces"][0];
    assert!(
        !workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "element-table-limit"),
        "{}",
        workspace["coverage"]["omissions"]
    );
    let element = workspace["handler_tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["kind"] == "element")
        .unwrap();
    assert_eq!(element["entry_count"], slots);
    assert_eq!(element["clusters"][0]["selector_count"], slots);
    assert_eq!(
        element["clusters"][0]["selectors"]
            .as_array()
            .unwrap()
            .len(),
        slots
    );
    // VM detectors before 1.14.0 left this table unexpanded. A site lists
    // 32 of the slots it shares with every site of its table and type,
    // and the classification lists that set once, whole.
    let classification = &workspace["dispatch_classification"];
    let site = classification["sites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|site| !site["table"].is_null())
        .unwrap();
    assert_eq!(site["table"]["populated_slot_count"], slots);
    assert_eq!(site["table"]["matching_slot_count"], slots);
    assert_eq!(
        site["table"]["matching_slots"].as_array().unwrap().len(),
        32
    );
    let table = &classification["indirect_tables"][0];
    assert_eq!(table["matching_slot_count"], slots);
    assert_eq!(table["matching_slots"].as_array().unwrap().len(), slots);
    assert_eq!(table["matching_slots"][slots - 1], slots - 1);
    assert_schema(&document);
    assert_ui_accepts(root.path());
}

/// `try_table` opens a frame like `block`, so its `end` closes neither the
/// function body nor an enclosing loop. A module analyzes exactly like the
/// same module with a `nop` where each `try_table` is.
#[test]
fn try_table_frames_keep_the_function_end_and_loop_depth() {
    let module = |top: &str, inner: &str| {
        wat::parse_str(format!(
            r#"(module (memory 1)
                  (func (export "run") (param $pc i32) (result i32)
                    {top}
                    (block $exit
                      (loop $next
                        {inner}
                        (block $b (block $a
                          (br_table $a $b $exit (i32.load8_u (local.get $pc)))))
                        (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
                        (br $next)))
                    (local.get $pc)))"#
        ))
        .unwrap()
    };
    let shape = |bytes: Vec<u8>| {
        let (_, analysis, document) = analyze_artifact(&bytes, "wasm", &[]);
        let result = &analysis["results"][0];
        let sites = result["frontend"]["dispatch_classification"]["sites"]
            .as_array()
            .map(|sites| {
                sites
                    .iter()
                    .map(|site| (site["role"].clone(), site["repeats"].clone()))
                    .collect::<Vec<_>>()
            });
        let handlers = document["workspaces"][0]["handlers"]
            .as_array()
            .map(|handlers| {
                handlers
                    .iter()
                    .map(|h| h["opcode"].clone())
                    .collect::<Vec<_>>()
            });
        (
            result["status"].clone(),
            result["tier"].clone(),
            result["vm_score"].clone(),
            sites,
            handlers,
        )
    };
    let expected = shape(module("(nop)", "(nop)"));
    assert_eq!(expected.1, "likely-vm");
    for (top, inner) in [
        ("(try_table (nop))", "(nop)"),
        ("(nop)", "(try_table (nop))"),
    ] {
        assert_eq!(shape(module(top, inner)), expected, "{top} {inner}");
    }
}

/// Sites that share a table and call type list its matching slots once,
/// whole, in `indirect_tables`, so the classification grows with sites
/// plus slots. A whole copy on each of these 400 sites would hold two
/// million slot indexes.
#[test]
fn sites_sharing_a_table_list_its_slots_once() {
    let slots = 5000;
    let bytes = vm::review_inputs::indirect_sites(slots, 400);
    let (_, analysis, _) = analyze_artifact(&bytes, "wasm", &[]);
    let classification = &analysis["results"][0]["frontend"]["dispatch_classification"];
    let sites = classification["sites"].as_array().unwrap();
    assert_eq!(sites.len(), 400);
    for site in sites {
        assert_eq!(site["table"]["matching_slot_count"], slots);
        assert_eq!(
            site["table"]["matching_slots"],
            json!((0..32).collect::<Vec<_>>())
        );
    }
    let tables = classification["indirect_tables"].as_array().unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(
        tables[0]["matching_slots"],
        json!((0..slots).collect::<Vec<_>>())
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/vm-dispatch-classification-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(classification)
        .unwrap();
    // Linear: a few hundred bytes a site and a few bytes a slot.
    let size = classification.to_string().len();
    assert!(size < 400 * 1024 + slots * 8, "{size}");
}

/// Every element segment is listed.
#[test]
fn every_element_segment_is_listed() {
    let elems = (0..70)
        .map(|i| format!("(elem (i32.const {i}) func $h)"))
        .collect::<String>();
    let bytes = wat::parse_str(format!(
        r#"(module (memory 1)
              (type $t (func (param i32) (result i32)))
              (table 80 funcref)
              (func $h (type $t) (local.get 0))
              {elems}
              (func (export "run") (param $code i32) (param $len i32) (result i32)
                (local $pc i32) (local $acc i32)
                (block $exit (loop $again
                  (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
                  (local.set $acc (call_indirect (type $t) (local.get $acc)
                    (i32.load8_u (i32.add (local.get $code) (local.get $pc)))))
                  (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
                  (br $again)))
                (local.get $acc)))"#
    ))
    .unwrap();
    let (root, _, document) = analyze_artifact(&bytes, "wasm", &[]);
    let element = document["workspaces"][0]["handler_tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["kind"] == "element")
        .unwrap()
        .clone();
    // Producers before 2.21.0 listed 64 and counted 6 as omitted.
    assert_eq!(element["segments"].as_array().unwrap().len(), 70);
    assert_eq!(element["omitted_segment_count"], 0);
    assert_schema(&document);
    assert_ui_accepts(root.path());
}
