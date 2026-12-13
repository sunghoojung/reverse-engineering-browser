//! How functions pair: normalization, export, call graph and structural
//! evidence, ties kept ambiguous, and equal bytes that mean something else.
use super::super::structural::Sets;
use super::super::*;
use super::{CONTESTED_A, CONTESTED_B, TIE_A, TIE_B, report, report_with, row, rows};

#[test]
fn renumbered_calls_locals_and_data_addresses_normalize_to_the_same_hash() {
    // B inserts an import and a helper, so every call index shifts, and
    // moves its static data, so the address constant changes.
    let a = r#"(module (memory 1) (data (i32.const 2048) "hello")
        (func $leaf (param i32) (result i32) local.get 0 i32.const 3 i32.mul)
        (func $root (export "root") (param i32) (result i32) (local i32 i64)
          local.get 0 call $leaf local.set 1 i32.const 2048 i32.load local.get 1 i32.add))"#;
    let b = r#"(module (import "env" "log" (func $log (param i32))) (memory 1)
        (data (i32.const 4096) "hello")
        (func $extra (param f64) (result f64) local.get 0)
        (func $leaf (param i32) (result i32) local.get 0 i32.const 3 i32.mul)
        (func $root (export "root") (param i32) (result i32) (local i64 i32)
          local.get 0 call $leaf local.set 2 i32.const 4096 i32.load local.get 2 i32.add))"#;
    let report = report(a, b);
    let found = rows(&report);
    for expected in [
        row("identical", Some("identical"), Some(0), Some(2)),
        row("renumbered", Some("normalized"), Some(1), Some(3)),
        row("added", None, None, Some(0)),
        row("added", None, None, Some(1)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
    assert!(report.complete);
}

#[test]
fn a_changed_constant_inside_the_data_span_is_changed_not_renumbered() {
    // Both constants are inside the same data segment, so the coarse hash
    // treats them as addresses, but they point at different bytes.
    let data = "\\00".repeat(60_000);
    let module = |value: u32| {
        format!(
            r#"(module (memory 2) (data (i32.const 1024) "{data}")
            (func (export "f") (result i32) i32.const {value} i32.load))"#
        )
    };
    let found = rows(&report(&module(2000), &module(50_000)));
    assert_eq!(
        found,
        vec![row("changed", Some("normalized"), Some(0), Some(0))]
    );
}

#[test]
fn calling_a_different_function_of_the_same_signature_is_changed() {
    let helpers =
        "(func (result i32) i32.const 1) (func (result i32) i32.const 2 i32.const 3 i32.add)";
    let a = format!(r#"(module {helpers} (func (export "root") (result i32) call 0))"#);
    let b = format!(r#"(module {helpers} (func (export "root") (result i32) call 1))"#);
    let found = rows(&report(&a, &b));
    assert!(
        found.contains(&row("changed", Some("normalized"), Some(2), Some(2))),
        "{found:?}"
    );
}

#[test]
fn changed_bodies_match_by_export_call_graph_and_structure() {
    // Unnamed functions: wat would otherwise emit a name section.
    let a = r#"(module
        (func (param i32) (result i32) local.get 0 i32.const 3 i32.mul)
        (func (param i32) (result i32) local.get 0 call 0 i32.const 1 i32.add)
        (func (export "run") (param i32) (result i32) local.get 0 call 1 i32.const 7 i32.xor))"#;
    let b = r#"(module
        (func (param i32) (result i32) local.get 0 i32.const 5 i32.mul)
        (func (param i32) (result i32) local.get 0 call 0 i32.const 2 i32.add)
        (func (export "run") (param i32) (result i32) local.get 0 call 1 i32.const 9 i32.xor))"#;
    let found = rows(&report(a, b));
    for expected in [
        row("changed", Some("export_name"), Some(2), Some(2)),
        row("changed", Some("call_graph"), Some(1), Some(1)),
        row("changed", Some("call_graph"), Some(0), Some(0)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
}

#[test]
fn swapped_call_order_does_not_carry_wrong_pairs() {
    // Two leaves of different shapes, each under its own helper, both under
    // the root. B calls the helpers in the other order and changes every
    // constant. Position alone would pair each helper with the other one
    // and then each leaf with the other one.
    let leaves = |k: u32| {
        format!(
            "(func i32.const {k} drop)
             (func i32.const {k} i32.const 1 i32.add i32.const 2 i32.mul drop)"
        )
    };
    let helpers = |k: u32| {
        format!(
            "(func call 0 i32.const {k} drop)
             (func call 1 i32.const {k} i32.const {k} i32.add drop i32.const 0 drop)"
        )
    };
    let a = format!(
        r#"(module {} {} (func (export "root") call 2 call 3))"#,
        leaves(1),
        helpers(5)
    );
    let b = format!(
        r#"(module {} {} (func (export "root") call 3 call 2))"#,
        leaves(7),
        helpers(9)
    );
    let found = rows(&report(&a, &b));
    for expected in [
        row("changed", Some("call_graph"), Some(0), Some(0)),
        row("changed", Some("call_graph"), Some(1), Some(1)),
        row("changed", Some("call_graph"), Some(2), Some(2)),
        row("changed", Some("call_graph"), Some(3), Some(3)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
    // The root's bodies normalize equally, but its calls now reach the
    // helpers in the other order, so it changed.
    assert!(
        found.contains(&row("changed", Some("normalized"), Some(4), Some(4))),
        "{found:?}"
    );
}

#[test]
fn name_section_names_match_changed_functions() {
    let a = r#"(module (func $parse (result i32) i32.const 1) (func $emit (param i32)))"#;
    let b = r#"(module (func $emit (param i32)) (func $parse (result i32) i32.const 2))"#;
    let found = rows(&report(a, b));
    assert!(
        found.contains(&row("changed", Some("name"), Some(0), Some(1))),
        "{found:?}"
    );
    assert!(
        found.contains(&row("identical", Some("identical"), Some(1), Some(0))),
        "{found:?}"
    );
}

#[test]
fn identical_twins_stay_ambiguous_with_every_member_listed() {
    let twin = "(func (result i32) i32.const 42)";
    let a = format!("(module {})", twin.repeat(2));
    let b = format!("(module {})", twin.repeat(3));
    let report = report(&a, &b);
    assert_eq!(
        rows(&report),
        vec![
            row("ambiguous", Some("identical"), Some(0), None),
            row("ambiguous", Some("identical"), Some(1), None),
            row("ambiguous", Some("identical"), None, Some(0)),
            row("ambiguous", Some("identical"), None, Some(1)),
            row("ambiguous", Some("identical"), None, Some(2)),
        ]
    );
    assert!(report.rows.iter().all(|row| row.group == Some(0)));
    assert_eq!(report.groups, vec![(2, 3)]);
}

#[test]
fn a_large_tie_pages_every_member() {
    let twin = "(func (result i32) i32.const 42)";
    let module = format!("(module {})", twin.repeat(40));
    let report = report(&module, &module);
    assert_eq!(report.groups, vec![(40, 40)]);
    let mut seen = 0;
    let mut offset = 0;
    loop {
        let page = render(
            &report,
            &Page {
                offset,
                limit: 30,
                statuses: Some(vec!["ambiguous".into()]),
            },
        )
        .unwrap();
        seen += page["rows"].as_array().unwrap().len();
        assert!(page["rows"][0]["group"] == json!({"id": 0, "a": 40, "b": 40}));
        match page["row_window"]["next_offset"].as_u64() {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert_eq!(seen, 80);
}

#[test]
fn imports_match_by_name_and_report_a_signature_change() {
    let a = r#"(module (import "env" "f" (func (param i32))) (import "env" "g" (func)))"#;
    let b = r#"(module (import "env" "g" (func)) (import "env" "f" (func (param i64))))"#;
    let found = rows(&report(a, b));
    assert!(
        found.contains(&row("changed", Some("import_name"), Some(0), Some(1))),
        "{found:?}"
    );
    assert!(
        found.contains(&row("identical", Some("import_name"), Some(1), Some(0))),
        "{found:?}"
    );
}

#[test]
fn a_renamed_import_paired_through_its_caller_is_changed() {
    let a = r#"(module (import "env" "f" (func))
        (func (export "run") call 0))"#;
    let b = r#"(module (import "env" "f2" (func))
        (func (export "run") call 0))"#;
    let found = rows(&report(a, b));
    assert!(
        found.contains(&row("changed", Some("call_graph"), Some(0), Some(0))),
        "{found:?}"
    );
}

#[test]
fn a_module_importing_one_name_twice_matches_itself() {
    let module = r#"(module (import "env" "f" (func (param i32))) (import "env" "f" (func (param i64)))
        (import "env" "f" (func (param i32))))"#;
    let found = rows(&report(module, module));
    assert_eq!(
        found,
        vec![
            row("identical", Some("import_name"), Some(0), Some(0)),
            row("identical", Some("import_name"), Some(1), Some(1)),
            row("identical", Some("import_name"), Some(2), Some(2)),
        ]
    );
}

#[test]
fn structural_matching_keeps_to_one_signature() {
    // Same shape, different signatures: they must not pair.
    let a = r#"(module (func (param i32) (result i32) local.get 0 i32.const 3 i32.add))"#;
    let b = r#"(module (func (param i64) (result i64) local.get 0 i64.const 5 i64.add))"#;
    assert_eq!(
        rows(&report(a, b)),
        vec![
            row("added", None, None, Some(0)),
            row("removed", None, Some(0), None)
        ]
    );
}

#[test]
fn a_structural_tie_is_ambiguous_not_a_pick() {
    let report = report(TIE_A, TIE_B);
    assert_eq!(
        rows(&report),
        vec![
            row("ambiguous", Some("structural"), Some(0), None),
            row("ambiguous", Some("structural"), Some(1), None),
            row("ambiguous", Some("structural"), None, Some(0)),
        ]
    );
    assert!(report.complete);
}

#[test]
fn a_twin_outside_the_window_contests_a_single_best_candidate() {
    // A0 has one best candidate inside its window, B0. B64, another twin, is
    // past the 63 fillers and outside it. Joining the contest used to leave
    // A0 the root of its set, which read as "joined nothing".
    let twin = |k: i64| format!("(func i32.const {k} drop i32.const {k} drop)");
    let a = format!("(module {})", twin(1));
    let b = format!(
        "(module {}{}{})",
        twin(2),
        "(func nop nop nop nop)".repeat(63),
        twin(3)
    );
    let report = report_with(&a, &b, Limits::DEFAULT);
    let found = rows(&report);
    assert!(
        !found.contains(&row("added", None, None, Some(64))),
        "{found:?}"
    );
    assert!(
        found.contains(&row("ambiguous", Some("structural"), Some(0), None)),
        "{found:?}"
    );
    assert!(
        found.contains(&row("ambiguous", Some("structural"), None, Some(0)))
            && found.contains(&row("ambiguous", Some("structural"), None, Some(64))),
        "{found:?}"
    );
}

#[test]
fn repeated_call_sites_spend_the_comparison_cap_once() {
    // One normalized-equal root with 500 x 64 calls to 64 changed leaves,
    // and 200 unrelated changed functions only the structural pass pairs.
    let leaf = |i: i64, v: i64| {
        let mut text = String::from("(func");
        for j in 0..1 + i % 7 {
            text.push_str(&format!(" i32.const {} drop", i * 11 + v * 1000 + j));
        }
        text + ")"
    };
    let module = |v: i64| {
        let mut text = String::from("(module");
        for i in 0..64 {
            text.push_str(&leaf(i, v));
        }
        text.push_str(" (func (export \"root\")");
        for _ in 0..500 {
            for i in 0..64 {
                text.push_str(&format!(" call {i}"));
            }
        }
        text.push(')');
        for i in 0..200i64 {
            text.push_str(&format!(
                " (func (param i64) (result i64) local.get 0 i64.const {} i64.add{})",
                i * 13 + v,
                " i64.const 3 i64.mul".repeat((i % 9) as usize)
            ));
        }
        text + ")"
    };
    let limits = Limits {
        max_comparisons: 200_000,
        ..Limits::DEFAULT
    };
    let report = report_with(&module(1), &module(2), limits);
    assert!(report.complete, "{:?}", report.omissions);
    assert!(report.rows.iter().all(|row| row.status != UNCLASSIFIED));
}

#[test]
fn contested_propagation_is_a_tie_and_the_same_every_run() {
    let first = rows(&report_with(CONTESTED_A, CONTESTED_B, Limits::DEFAULT));
    for expected in [
        row("ambiguous", Some("call_graph"), Some(0), None),
        row("ambiguous", Some("call_graph"), None, Some(0)),
        row("ambiguous", Some("call_graph"), None, Some(1)),
    ] {
        assert!(first.contains(&expected), "{expected:?} not in {first:?}");
    }
    for _ in 0..60 {
        assert_eq!(
            rows(&report_with(CONTESTED_A, CONTESTED_B, Limits::DEFAULT)),
            first
        );
    }
}

/// Two callees of one shape under an exported root that changed, so its
/// body does not normalize equally. `order` is the order B calls them in.
fn equal_callees(order: [u32; 2]) -> (String, String) {
    let a = r#"(module (func i32.const 1 drop) (func i32.const 2 drop)
        (func (export "root") call 0 call 1 i32.const 7 drop))"#;
    let b = format!(
        r#"(module (func i32.const 3 drop) (func i32.const 4 drop)
        (func (export "root") call {} call {} i32.const 8 drop))"#,
        order[0], order[1]
    );
    (a.into(), b)
}

#[test]
fn equally_shaped_callees_of_a_changed_parent_stay_ambiguous() {
    // Every score ties, so no callee is anyone's best by the margin.
    let (a, b) = equal_callees([0, 1]);
    let found = rows(&report(&a, &b));
    for expected in [
        row("ambiguous", Some("structural"), Some(0), None),
        row("ambiguous", Some("structural"), Some(1), None),
        row("ambiguous", Some("structural"), None, Some(0)),
        row("ambiguous", Some("structural"), None, Some(1)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
}

#[test]
fn call_position_counts_only_under_a_parent_that_normalizes_equally() {
    // The root changed, so its call sites need not correspond: pairing the
    // callees by position here would pair each with the other one.
    let (a, b) = equal_callees([1, 0]);
    let found = rows(&report(&a, &b));
    assert!(
        found.iter().filter(|row| row.0 == "ambiguous").count() == 4,
        "{found:?}"
    );
}

#[test]
fn a_twin_another_a_function_scored_still_contests() {
    // B64 is outside A0's window but inside unrelated A1's, so it was
    // treated as already scored and never got a window of its own.
    let twin = |k: i64| format!("(func i32.const {k} drop i32.const {k} drop)");
    let a = format!("(module {}{})", twin(1), "(func nop nop nop nop nop)");
    let b = format!(
        "(module {}{}{})",
        twin(2),
        "(func nop nop nop nop)".repeat(63),
        twin(3)
    );
    let report = report_with(&a, &b, Limits::DEFAULT);
    let found = rows(&report);
    assert!(
        !found.contains(&row("added", None, None, Some(64))),
        "{found:?}"
    );
    for expected in [
        row("ambiguous", Some("structural"), Some(0), None),
        row("ambiguous", Some("structural"), None, Some(0)),
        row("ambiguous", Some("structural"), None, Some(64)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
}

#[test]
fn thunks_renumbered_by_an_insertion_pair_through_their_callees() {
    // B inserts a function at index 0, so A's `call 1` thunk has the same
    // bytes as B's `call 1` thunk, which calls what was A's function 0.
    let a = r#"(module
        (func i32.const 1 drop)
        (func i32.const 2 drop nop)
        (func (export "t0") call 0)
        (func (export "t1") call 1))"#;
    let b = r#"(module
        (func i32.const 9 drop nop nop nop)
        (func i32.const 1 drop)
        (func i32.const 2 drop nop)
        (func call 1)
        (func call 2))"#;
    let found = rows(&report_with(a, b, Limits::DEFAULT));
    for expected in [
        row("renumbered", Some("call_graph"), Some(2), Some(3)),
        row("renumbered", Some("call_graph"), Some(3), Some(4)),
        row("identical", Some("identical"), Some(0), Some(1)),
        row("identical", Some("identical"), Some(1), Some(2)),
        row("added", None, None, Some(0)),
    ] {
        assert!(found.contains(&expected), "{expected:?} not in {found:?}");
    }
}

#[test]
fn readers_of_moved_data_pair_by_the_offset_they_read() {
    // B's segment starts 16 bytes later, so A1's bytes (reading offset 16)
    // equal B0's (reading offset 0).
    let a = r#"(module (memory 1) (data (i32.const 4096) "abcdefghijklmnopqrstuvwxyz0123456789")
        (func i32.const 4096 i32.load drop)
        (func i32.const 4112 i32.load drop))"#;
    let b = r#"(module (memory 1) (data (i32.const 4112) "abcdefghijklmnopqrstuvwxyz0123456789")
        (func i32.const 4112 i32.load drop)
        (func i32.const 4128 i32.load drop))"#;
    let found = rows(&report_with(a, b, Limits::DEFAULT));
    assert_eq!(
        found,
        vec![
            row("renumbered", Some("normalized"), Some(0), Some(0)),
            row("renumbered", Some("normalized"), Some(1), Some(1)),
        ]
    );
}

#[test]
fn several_structural_ties_come_out_the_same_every_run() {
    // Six shapes of three functions each: six structural ties whose ids and
    // row order must not follow hash map order.
    let module = |v: i64| {
        let mut text = String::from("(module");
        for size in 1..=6 {
            for j in 0..3 {
                text.push_str(&format!(
                    " (func{} i32.const {} drop)",
                    " nop".repeat(size * 3),
                    (size * 3 + j) as i64 * 2 + v
                ));
            }
        }
        text + ")"
    };
    let (a, b) = (module(0), module(1));
    let first = report_with(&a, &b, Limits::DEFAULT);
    assert_eq!(first.groups.len(), 6, "{:?}", first.groups);
    for _ in 0..30 {
        let again = report_with(&a, &b, Limits::DEFAULT);
        assert_eq!(rows(&again), rows(&first));
        assert_eq!(
            again.rows.iter().map(|r| r.group).collect::<Vec<_>>(),
            first.rows.iter().map(|r| r.group).collect::<Vec<_>>()
        );
    }
}

#[test]
fn union_find_reports_joined_members_whichever_is_the_root() {
    // The root of a joined set is a member too: inferring "joined" from
    // whether a node is its own root would call the root unjoined.
    let mut sets = Sets::new(6);
    sets.union(5, 0);
    assert!(
        sets.joined(0) && sets.joined(5),
        "both members of a pair are joined"
    );
    assert!(!sets.joined(3), "an untouched node is alone");
    sets.union(3, 5);
    assert!(sets.joined(3) && sets.find(3) == sets.find(0));
    let root = sets.find(0);
    assert_eq!(sets.size[root as usize], 3);
}

#[test]
fn equal_bytes_that_mean_something_else_are_changed_not_identical() {
    // B swapped its two helpers, so the thunk's `call 1` now reaches what
    // was A's function 0: same bytes, a different callee.
    let a = r#"(module (func i32.const 1 drop) (func i32.const 2 drop nop)
        (func (export "t") call 1))"#;
    let b = r#"(module (func i32.const 2 drop nop) (func i32.const 1 drop)
        (func (export "t") call 1))"#;
    let found = rows(&report_with(a, b, Limits::DEFAULT));
    assert!(
        found.contains(&row("changed", Some("normalized"), Some(2), Some(2))),
        "{found:?}"
    );
    // The segment moved under an unchanged constant: same bytes, but they
    // read offset 16 in A and offset 0 in B.
    let a = r#"(module (memory 1) (data (i32.const 4096) "abcdefghijklmnopqrstuvwxyz0123456789")
        (func i32.const 4112 i32.load drop))"#;
    let b = r#"(module (memory 1) (data (i32.const 4112) "abcdefghijklmnopqrstuvwxyz0123456789")
        (func i32.const 4112 i32.load drop))"#;
    assert_eq!(
        rows(&report_with(a, b, Limits::DEFAULT)),
        vec![row("changed", Some("normalized"), Some(0), Some(0))]
    );
}

#[test]
fn equal_bytes_naming_a_global_or_type_of_another_type_are_changed() {
    // B swaps its globals, so `global.get 0` reads an i64 where A read an
    // i32; the export pairs the functions and the bytes are equal.
    let global = report(
        r#"(module (global (mut i32) (i32.const 0)) (global (mut i64) (i64.const 0))
            (func (export "f") global.get 0 drop))"#,
        r#"(module (global (mut i64) (i64.const 0)) (global (mut i32) (i32.const 0))
            (func (export "f") global.get 0 drop))"#,
    );
    assert_eq!(
        rows(&global),
        vec![row("changed", Some("export_name"), Some(0), Some(0))]
    );
    // B swaps its types, so `call_indirect (type 1)` expects another
    // signature.
    let ty = report(
        r#"(module (type (func (param i32))) (type (func)) (table 1 funcref)
            (func (export "f") i32.const 0 call_indirect (type 1)))"#,
        r#"(module (type (func)) (type (func (param i32))) (table 1 funcref)
            (func (export "f") i32.const 0 call_indirect (type 1)))"#,
    );
    assert_eq!(
        rows(&ty),
        vec![row("changed", Some("export_name"), Some(0), Some(0))]
    );
}

#[test]
fn equal_bytes_of_another_signature_are_not_paired() {
    // `local.get 0` is the same bytes over an i32 and an i64.
    let found = report(
        r#"(module (func (param i32) (result i32) local.get 0) (func (export "x") nop nop))"#,
        r#"(module (func (param i64) (result i64) local.get 0) (func (export "x") nop nop))"#,
    );
    assert_eq!(
        rows(&found),
        vec![
            row("added", None, None, Some(0)),
            row("removed", None, Some(0), None),
            row("identical", Some("identical"), Some(1), Some(1)),
        ]
    );
    // Twins of two signatures are two ties, not one.
    let twins = report(
        r#"(module (func (param i32) (result i32) local.get 0) (func (param i32) (result i32) local.get 0)
            (func (param i64) (result i64) local.get 0) (func (param i64) (result i64) local.get 0))"#,
        r#"(module (func (param i32) (result i32) local.get 0) (func (param i32) (result i32) local.get 0)
            (func (param i64) (result i64) local.get 0) (func (param i64) (result i64) local.get 0))"#,
    );
    assert_eq!(twins.groups, vec![(2, 2), (2, 2)]);
}

#[test]
fn a_function_reference_to_another_function_is_changed() {
    // $p and $q have one signature and differ in body, so the bytes pass
    // pairs them across B's swap; `ref.func 0` then names $p in A and $q in
    // B with equal bytes and an equal normalized hash.
    let a = r#"(module (func $p nop) (func $q nop nop)
        (func (export "f") ref.func 0 drop) (elem declare func 0 1))"#;
    let swapped = r#"(module (func $q nop nop) (func $p nop)
        (func (export "f") ref.func 0 drop) (elem declare func 0 1))"#;
    let followed = r#"(module (func $q nop nop) (func $p nop)
        (func (export "f") ref.func 1 drop) (elem declare func 0 1))"#;
    let found = rows(&report(a, swapped));
    assert!(
        found.contains(&row("changed", Some("normalized"), Some(2), Some(2))),
        "{found:?}"
    );
    let found = rows(&report(a, followed));
    assert!(
        found.contains(&row("renumbered", Some("normalized"), Some(2), Some(2))),
        "{found:?}"
    );
    // The reviewer's case: the swapped functions differ in signature too.
    let found = rows(&report(
        r#"(module (func $p (param i32)) (func $q)
            (func (export "f") ref.func 0 drop) (elem declare func 0 1))"#,
        r#"(module (func $q) (func $p (param i32))
            (func (export "f") ref.func 0 drop) (elem declare func 0 1))"#,
    ));
    assert!(
        found.contains(&row("changed", Some("export_name"), Some(2), Some(2))),
        "{found:?}"
    );
}

/// `n` uncalled getters, each reading its own i32 global, after `extra`
/// leading globals the getters skip.
fn getters(n: usize, extra: usize) -> String {
    let globals = (0..n + extra)
        .map(|k| format!(" (global (mut i32) (i32.const {k}))"))
        .collect::<String>();
    let funcs = (0..n)
        .map(|k| format!(" (func (result i32) global.get {})", k + extra))
        .collect::<String>();
    format!("(module{globals}{funcs})")
}

#[test]
fn a_module_compared_with_itself_is_all_identical() {
    // Every getter normalizes to the same hash, so they form one exact tie;
    // with the same globals, types and tables on both sides each getter's
    // bytes name the same global, and only its twin on the other side has
    // them.
    let module = getters(3_000, 0);
    let found = report(&module, &module);
    assert!(found.groups.is_empty(), "{:?}", found.groups);
    assert_eq!(found.rows.len(), 3_000);
    assert!(
        found
            .rows
            .iter()
            .all(|row| row.status == IDENTICAL && row.a == row.b),
        "{:?}",
        &rows(&found)[..3]
    );
    // One global inserted before them renumbers every getter, and equal
    // bytes no longer name the same global: the tie stays a tie.
    let found = report(&getters(30, 0), &getters(30, 1));
    assert_eq!(found.groups, vec![(30, 30)]);
    // So does a global section of the same length with other bytes: global
    // k starts at -k.
    let reversed = getters(30, 0).replace("(i32.const ", "(i32.const -");
    let found = report(&getters(30, 0), &reversed);
    assert_eq!(found.groups, vec![(30, 30)]);
}
