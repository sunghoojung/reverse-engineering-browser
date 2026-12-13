//! Effect order through control: branches, loops, handlers, tail calls and
//! loads, each read against the exact lines it must lift to.
use super::*;

#[test]
fn a_loop_result_reaches_its_end_in_its_own_temporary() {
    assert_eq!(
        exact(
            "(module (func (result i32) loop (result i32) i32.const 7 end))",
            0
        ),
        [
            "func f0() -> i32 {",
            "loop {",
            "t0 = 7",
            "}",
            "return t0",
            "}"
        ]
    );
    // Inside an if arm, the loop's result flows on to the if's result.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i32)
                    local.get 0
                    if (result i32) loop (result i32) i32.const 1 end else i32.const 2 end))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "if (p0) {",
            "loop {",
            "t0 = 1",
            "}",
            "t1 = t0",
            "} else {",
            "t1 = 2",
            "}",
            "return t1",
            "}"
        ]
    );
    // A br_if out of a loop and the loop's own fallthrough both arrive.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i32)
                    block (result i32)
                      loop (result i32) i32.const 5 local.get 0 br_if 1 drop i32.const 6 end
                    end))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "block L1 {",
            "loop {",
            "br_if L1 (p0) with t0 = 5",
            "drop(5)",
            "t1 = 6",
            "}",
            "t0 = t1",
            "}",
            "return t0",
            "}"
        ]
    );
    // A loop's i64 result never lands in its i32 parameter's temporary.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i64)
                    local.get 0 loop (param i32) (result i64) drop i64.const 9 end))",
            0
        ),
        [
            "func f0(p0: i32) -> i64 {",
            "t0 = p0",
            "loop with t1 = t0 {",
            "drop(t1)",
            "t2 = 9L",
            "}",
            "return t2",
            "}"
        ]
    );
}

#[test]
fn effects_pending_at_a_br_if_run_before_it() {
    // f runs whether or not the branch is taken, so it reads first.
    assert_eq!(
        exact(
            "(module (func $f (result i32) i32.const 1) (func $h (param i32))
                  (func (param i32) block call $f local.get 0 br_if 0 call $h end))",
            2
        ),
        [
            "func f2(p0: i32) {",
            "block L1 {",
            "t0 = f()",
            "br_if L1 (p0)",
            "h(t0)",
            "}",
            "}"
        ]
    );
    // A global read and a trapping load stay before the branch, and the
    // lines' first bytes keep the order of the code.
    let wat = "(module (global (mut i32) (i32.const 0)) (memory 1)
            (func (param i32)
              block global.get 0 local.get 0 i32.load local.get 0 br_if 0 i32.add drop end))";
    assert_eq!(
        exact(wat, 0),
        [
            "func f0(p0: i32) {",
            "block L1 {",
            "t0 = g0",
            "t1 = i32.load(p0)",
            "br_if L1 (p0)",
            "drop(t0 + t1)",
            "}",
            "}"
        ]
    );
    let document = lift_of(wat, 0);
    let firsts: Vec<u64> = document["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line[2].as_u64().unwrap() > 0)
        .map(|line| line[3][0][0].as_u64().unwrap())
        .collect();
    assert!(
        firsts.windows(2).all(|pair| pair[0] <= pair[1]),
        "{firsts:?}"
    );
    // A pure pending value may wait: if the branch is taken it is unseen.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i32)
                    block (result i32) local.get 0 i32.const 1 i32.add local.get 0 br_if 0 end))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "block L1 {",
            "t0 = p0 + 1",
            "br_if L1 (p0) with t1 = t0",
            "t1 = t0",
            "}",
            "return t1",
            "}"
        ]
    );
}

#[test]
fn a_br_if_never_moves_a_local_read_past_a_write_of_it() {
    // The call's argument writes p0 and must run before the branch; the
    // pending read of the original p0 below it is assigned first.
    assert_eq!(
        exact(
            "(module (func $f (param i32) (result i32) local.get 0)
                  (func (param i32) (result i32) (local i32)
                    block local.get 0 i32.const 3 local.tee 0 call $f i32.const 0 br_if 0
                      i32.add local.set 1 end
                    local.get 1))",
            1
        ),
        [
            "func f1(p0: i32) -> i32 {",
            "var l1: i32",
            "block L1 {",
            "t0 = p0",
            "t1 = f(p0 = 3)",
            "br_if L1 (0)",
            "l1 = t0 + t1",
            "}",
            "return l1",
            "}"
        ]
    );
    // The same for a carried value: the sum reads the parameter, not 9.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i32)
                    block (result i32)
                      local.get 0 i32.const 1 i32.add i32.const 9 local.tee 0 local.get 0 br_if 0
                      i32.add
                    end))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "block L1 {",
            "t0 = p0 + 1",
            "t1 = p0 = 9",
            "br_if L1 (p0) with t2 = t1",
            "t2 = t0 + t1",
            "}",
            "return t2",
            "}"
        ]
    );
}

#[test]
fn a_local_write_keeps_its_order_with_a_call_that_can_throw_to_a_handler() {
    // The tee runs before the call; if the call throws, the handler
    // after the try_table reads 5 in p0.
    assert_eq!(
        exact(
            &throwing(
                "block try_table (catch_all 0)
                       i32.const 5 local.tee 0 i32.const 1 call $thr drop
                     end end
                     local.get 0 local.get 1"
            ),
            2
        ),
        [
            "func f2(p0: i32, p1: i32) -> (i32, i32) {",
            "block L1 {",
            "try_table catch_all -> L1 {",
            "t0 = p0 = 5",
            "thr(1)",
            "drop(t0)",
            "}",
            "}",
            "return p0, p1",
            "}"
        ]
    );
    // The call runs before the set; if it throws, p0 is unchanged.
    assert_eq!(
        exact(
            &throwing(
                "block try_table (catch_all 0)
                       i32.const 13 call $f i32.const 5 local.set 0 drop
                     end end
                     local.get 0 local.get 1"
            ),
            2
        ),
        [
            "func f2(p0: i32, p1: i32) -> (i32, i32) {",
            "block L1 {",
            "try_table catch_all -> L1 {",
            "t0 = f(13)",
            "p0 = 5",
            "drop(t0)",
            "}",
            "}",
            "return p0, p1",
            "}"
        ]
    );
    // A legacy try body orders them the same way; its catch arm reads p0.
    assert_eq!(
        exact(
            &throwing(
                "try (result i32)
                       i32.const 5 local.tee 0 i32.const 1 call $thr
                     catch_all
                       local.get 0
                     end
                     local.get 1"
            ),
            2
        ),
        [
            "func f2(p0: i32, p1: i32) -> (i32, i32) {",
            "try {",
            "t0 = p0 = 5",
            "thr(1)",
            "t1 = t0",
            "} catch_all {",
            "t1 = p0",
            "}",
            "return t1, p1",
            "}"
        ]
    );
    // With no handler in the function a throw leaves it, so the write
    // may still fold past the call.
    assert_eq!(
        exact(
            &throwing("i32.const 5 local.tee 0 i32.const 1 call $thr drop local.get 0 local.get 1"),
            2
        ),
        [
            "func f2(p0: i32, p1: i32) -> (i32, i32) {",
            "thr(1)",
            "drop(p0 = 5)",
            "return p0, p1",
            "}"
        ]
    );
}

#[test]
fn a_tail_call_reads_as_leaving_every_handler() {
    // Inside a try_table, a tail call still leaves this function first:
    // V8 lets an exception from mv escape, so it must not read as a
    // return the braces protect.
    assert_eq!(
        exact(
            r#"(module (import "env" "mv" (func $mv (param i32) (result i32 i32)))
                  (type $t (func (param i32) (result i32 i32))) (table 1 funcref)
                  (func (param i32 i32) (result i32 i32)
                    block try_table (catch_all 0) local.get 0 return_call $mv end end
                    block try_table (catch_all 0) local.get 1 i32.const 0 return_call_indirect (type $t) end end
                    local.get 0 local.get 1))"#,
            1
        ),
        [
            "func f1(p0: i32, p1: i32) -> (i32, i32) {",
            "block L1 {",
            "try_table catch_all -> L1 {",
            "return_call mv(p0)",
            "}",
            "}",
            "block L3 {",
            "try_table catch_all -> L3 {",
            "return_call call_indirect(p1; index 0, type 0, table 0)",
            "}",
            "}",
            "return p0, p1",
            "}"
        ]
    );
}

#[test]
fn a_br_if_assigns_a_pending_local_write_before_the_branch() {
    // The tee runs whether or not the branch is taken, so its write
    // reads before the br_if, not in the drop after it.
    assert_eq!(
        exact(
            "(module (func (param i32) (result i32)
                    block i32.const 5 local.tee 0 i32.const 1 br_if 0 drop end
                    local.get 0))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "block L1 {",
            "t0 = p0 = 5",
            "br_if L1 (1)",
            "drop(t0)",
            "}",
            "return p0",
            "}"
        ]
    );
}

#[test]
fn a_legacy_catch_arm_inside_an_outer_try_still_orders_writes_and_calls() {
    // The inner try's catch arm is no longer guarded by the inner try,
    // but the outer try still catches what the arm's call throws, so
    // the tee keeps its place before the call.
    assert_eq!(
        exact(
            &throwing(
                "try
                       try i32.const 1 call $thr
                       catch_all i32.const 5 local.tee 0 i32.const 1 call $thr drop
                       end
                     catch_all
                     end
                     local.get 0 local.get 1"
            ),
            2
        ),
        [
            "func f2(p0: i32, p1: i32) -> (i32, i32) {",
            "try {",
            "try {",
            "thr(1)",
            "} catch_all {",
            "t0 = p0 = 5",
            "thr(1)",
            "drop(t0)",
            "}",
            "} catch_all {",
            "}",
            "return p0, p1",
            "}"
        ]
    );
}

#[test]
fn a_try_table_result_is_assigned_inside_the_protected_region() {
    assert_eq!(
        exact(
            "(module (func $f (result i32) i32.const 1)
                  (func (result i32)
                    block $h
                      try_table (result i32) (catch_all $h) call $f end
                      return
                    end
                    i32.const 0))",
            1
        ),
        [
            "func f1() -> i32 {",
            "block L1 {",
            "try_table catch_all -> L1 {",
            "t0 = f()",
            "}",
            "return t0",
            "}",
            "return 0",
            "}"
        ]
    );
}

#[test]
fn a_load_reads_before_a_later_store() {
    assert_eq!(
        exact(
            "(module (memory 1) (func (param i32) (result i32)
                    local.get 0 i32.load local.get 0 i32.const 5 i32.store))",
            0
        ),
        [
            "func f0(p0: i32) -> i32 {",
            "t0 = i32.load(p0)",
            "i32.store(p0) = 5",
            "return t0",
            "}"
        ]
    );
}
