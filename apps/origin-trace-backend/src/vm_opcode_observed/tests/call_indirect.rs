//! Observed call_indirect claims compared with the element segments' claim
//! for each table slot.
use super::*;

/// Owned synthetic handler-table interpreter. Table 0 is placed by its
/// element segment; table 1 is placed through an imported global, so only
/// run time decides its slots.
const INDIRECT: &str = r#"(module
      (import "env" "base" (global $base i32))
      (memory 1)
      (type $op (func (param i32) (result i32)))
      (table $placed 3 funcref)
      (table $runtime 4 funcref)
      (func $inc (type $op) (i32.add (local.get 0) (i32.const 1)))
      (func $dec (type $op) (i32.sub (local.get 0) (i32.const 1)))
      (func $dbl (type $op) (i32.shl (local.get 0) (i32.const 1)))
      (elem (table $placed) (i32.const 0) func $inc $dec)
      (elem (table $runtime) (global.get $base) func $dbl)
      (func (export "run") (param $code i32) (param $len i32) (result i32)
        (local $pc i32) (local $acc i32)
        (block $exit (loop $again
          (br_if $exit (i32.ge_u (local.get $pc) (local.get $len)))
          (local.set $acc (call_indirect $placed (type $op) (local.get $acc)
            (i32.load8_u (i32.add (local.get $code) (local.get $pc)))))
          (local.set $acc (call_indirect $runtime (type $op) (local.get $acc)
            (i32.load8_u (i32.add (local.get $code) (local.get $pc)))))
          (local.set $pc (i32.add (local.get $pc) (i32.const 1)))
          (br $again)))
        (local.get $acc)))"#;

/// One native `wasm_indirect_observation` at `site` in function 3.
fn indirect(seq: u64, site: u64, table: u64, slot: u64, resolution: u64, callee: u64) -> Value {
    let mut p = vec![0u8; 128];
    p[..4].copy_from_slice(&[1, 0, 128, 0]);
    for (at, value) in [
        (4, 3),
        (8, site),
        (12, table),
        (16, slot),
        (20, callee),
        (24, resolution),
    ] {
        put(&mut p, at, value, 4);
    }
    event("wasm_indirect_observation", seq, 0, MODULE, &p)
}

#[test]
fn wasm_call_indirect_claims_compare_with_element_slots() {
    let bytes = wat::parse_str(INDIRECT).unwrap();
    let mut module = super::super::super::native_module::Module::parse(&bytes).unwrap();
    let sites = module.function(3).unwrap().call_indirects.clone();
    let sites = sites
        .keys()
        .map(|offset| u64::from(*offset))
        .collect::<Vec<_>>();
    let (placed, runtime) = (sites[0], sites[1]);
    let root = tempfile::tempdir().unwrap();
    let wasm = artifact(root.path(), MODULE, "wasm", &bytes, 0, 0);
    let events = [
        indirect(10, placed, 0, 0, 0, 0),
        indirect(11, placed, 0, 0, 0, 0),
        // The host replaced slot 1 at run time.
        indirect(12, placed, 0, 1, 0, 2),
        // Slot 2 is never placed by an element segment.
        indirect(13, placed, 0, 2, 0, 1),
        indirect(14, runtime, 1, 3, 0, 2),
        // Traps and foreign entries name no callee here.
        indirect(15, placed, 0, 9, 2, 0),
        indirect(16, runtime, 1, 0, 3, 0),
        // Never accepted: the wrong table for the site, and a callee
        // reported for a null entry.
        indirect(17, placed, 1, 0, 0, 0),
        indirect(18, placed, 0, 0, 1, 2),
    ];
    let workspace = analyze(root.path(), &[wasm], &events);
    assert_eq!(
        workspace["native_wasm_indirect_observation_count"], 7,
        "{workspace:#}"
    );
    let rows = workspace["native_wasm_indirect_observations"]
        .as_array()
        .unwrap();
    assert_eq!(rows[5]["resolution"], "out-of-bounds");
    assert!(rows[5]["callee_function_index"].is_null());
    assert!(
        omission(&workspace, "native-wasm-indirect-observation-invalid")
            .unwrap()
            .starts_with("Rejected 2 ")
    );
    let claims = workspace["observed_claims"].as_array().unwrap();
    let summary = claims
        .iter()
        .map(|c| {
            (
                c["site"]["byte_offset"].as_u64().unwrap(),
                c["selector"].as_u64().unwrap(),
                c["handler"]["callee_function_index"].as_u64().unwrap(),
                c["sample_count"].as_u64().unwrap(),
                c["static_claim"]["state"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        [
            (placed, 0, 0, 2, "agrees"),
            (placed, 1, 2, 1, "disagrees"),
            (placed, 2, 1, 1, "absent"),
            (runtime, 3, 2, 1, "withheld"),
        ]
    );
    for claim in claims {
        assert_eq!(claim["stream"], "native-wasm-indirect");
        assert_eq!(claim["confidence"], "observed");
        assert!(claim["opcode"].is_null());
    }
    assert_eq!(
        claims[1]["static_claim"],
        json!({"state":"disagrees","opcode":1,"handler_index":1,"byte_offset":placed})
    );
    assert_eq!(
        claims[3]["static_claim"],
        json!({"state":"withheld","opcode":3,"handler_index":null,"byte_offset":null})
    );
    assert_eq!(claims[3]["handler"]["table_index"], 1);
    assert!(
        omission(&workspace, "observed-claims-unresolved-callee")
            .unwrap()
            .starts_with("2 retained call_indirect observations name no callee")
    );
    assert!(workspace["unknowns"].as_array().unwrap().iter().any(|u| {
        u.as_str()
            .unwrap()
            .starts_with("1 observed dispatch claim disagrees")
    }));
    // The viewer recomputes each comparison against the listed element slots.
    let mut forged = document(root.path());
    forged["workspaces"][0]["observed_claims"][1]["static_claim"]["state"] = json!("agrees");
    assert!(!ui_accepts(&forged));
    let mut forged = document(root.path());
    forged["workspaces"][0]["observed_claims"][0]["static_claim"]["handler_index"] = json!(2);
    forged["workspaces"][0]["observed_claims"][0]["static_claim"]["state"] = json!("disagrees");
    assert!(!ui_accepts(&forged));
    let mut forged = document(root.path());
    forged["workspaces"][0]["observed_claims"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(!ui_accepts(&forged), "every resolved row needs its claim");
}
