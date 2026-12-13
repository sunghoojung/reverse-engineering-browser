//! Properties over generated modules: folding keeps effect order and owns
//! every instruction byte once, for every partial assignment too.
use super::*;
use super::{
    super::operators::pure,
    generators::{generated, typed},
};
use crate::{wasm, wasm_stack};
use wasmparser::{Parser, Payload, Validator, WasmFeatures};

/// The folding guarantee, checked on a lift: read in line order, with an
/// expression's operands before the expression, the instructions with an
/// effect (calls, memory, globals, tables, traps, throws) and the
/// branches (if, br, br_if, br_table, return) keep their byte order, and
/// no access to a local moves across a write to that local.
fn assert_effect_order(bytes: &[u8], function: u32) {
    let (lift, _, _) = internal(bytes, function, &AtomicBool::new(false), BUDGET);
    let scanned = scan(bytes, function).unwrap();
    let body = scanned.body.clone().unwrap();
    let mut reader = body.get_operators_reader().unwrap();
    // Per instruction: an effect, or a local access (index, is a write),
    // whether it can throw, and whether a handler of this function would
    // catch that throw (a try body, or a try_table with catch clauses).
    let mut effect = Vec::new();
    let mut local = Vec::new();
    let mut throwing = Vec::new();
    let mut catching = Vec::new();
    let mut frames = vec![false];
    while !reader.eof() {
        let op = reader.read().unwrap();
        catching.push(frames.iter().any(|open| *open));
        throwing.push(matches!(
            op,
            Operator::Call { .. }
                | Operator::CallIndirect { .. }
                | Operator::CallRef { .. }
                | Operator::ReturnCall { .. }
                | Operator::ReturnCallIndirect { .. }
                | Operator::ReturnCallRef { .. }
                | Operator::Throw { .. }
                | Operator::ThrowRef
                | Operator::Rethrow { .. }
        ));
        match &op {
            Operator::Block { .. } | Operator::Loop { .. } | Operator::If { .. } => {
                frames.push(false)
            }
            Operator::Try { .. } => frames.push(true),
            Operator::TryTable { try_table } => frames.push(!try_table.catches.is_empty()),
            Operator::Catch { .. } | Operator::CatchAll => {
                if let Some(open) = frames.last_mut() {
                    *open = false;
                }
            }
            Operator::End | Operator::Delegate { .. } => {
                frames.pop();
            }
            _ => {}
        }
        let mut fields = Vec::new();
        let memarg = immediates(&op, &mut fields).is_some();
        let mnemonic = wasm::mnemonic(&op);
        let (is_effect, access) = match op {
            Operator::LocalGet { local_index } => (false, Some((local_index, false))),
            Operator::LocalSet { local_index } | Operator::LocalTee { local_index } => {
                (false, Some((local_index, true)))
            }
            Operator::GlobalGet { .. } | Operator::GlobalSet { .. } => (true, None),
            Operator::Call { .. }
            | Operator::CallIndirect { .. }
            | Operator::CallRef { .. }
            | Operator::ReturnCall { .. }
            | Operator::ReturnCallIndirect { .. }
            | Operator::Throw { .. }
            | Operator::Unreachable
            // A branch decides whether what follows runs, so nothing
            // with an effect may cross it either way.
            | Operator::If { .. }
            | Operator::Br { .. }
            | Operator::BrIf { .. }
            | Operator::BrTable { .. }
            | Operator::Return => (true, None),
            _ => (
                memarg
                    || (wasm_stack::arity(&op, &scanned.module, &[])
                        .is_some_and(|(_, pushes)| pushes <= 1)
                        && !pure(&mnemonic)
                        && !matches!(
                            op,
                            Operator::I32Const { .. }
                                | Operator::I64Const { .. }
                                | Operator::F32Const { .. }
                                | Operator::F64Const { .. }
                                | Operator::Drop
                                | Operator::Select
                                | Operator::TypedSelect { .. }
                                | Operator::Nop
                                | Operator::End
                                | Operator::Else
                                | Operator::Block { .. }
                                | Operator::Loop { .. }
                                | Operator::If { .. }
                                | Operator::Br { .. }
                                | Operator::BrIf { .. }
                                | Operator::BrTable { .. }
                                | Operator::Return
                        )),
                None,
            ),
        };
        effect.push(is_effect);
        local.push(access);
    }
    let order: Vec<u32> = lift
        .lines
        .iter()
        .flat_map(|line| line.owned.iter().copied())
        .collect();
    let effects: Vec<u32> = order
        .iter()
        .copied()
        .filter(|i| effect[*i as usize])
        .collect();
    assert!(
        effects.windows(2).all(|pair| pair[0] < pair[1]),
        "effects out of byte order: {effects:?}"
    );
    let mut by_local: HashMap<u32, Vec<(u32, bool)>> = HashMap::new();
    for &instruction in &order {
        if let Some((index, write)) = local[instruction as usize] {
            by_local
                .entry(index)
                .or_default()
                .push((instruction, write));
        }
    }
    for (index, accesses) in by_local {
        for (a, &(first, first_write)) in accesses.iter().enumerate() {
            for &(second, second_write) in &accesses[a + 1..] {
                assert!(
                    !(first_write || second_write) || first < second,
                    "local {index}: instruction {second} reads as before {first}"
                );
            }
        }
    }
    // Where a handler of this function would catch, a local write and
    // anything that can throw keep their byte order: the handler reads
    // the local as it was when control left.
    let guarded: Vec<u32> = order
        .iter()
        .copied()
        .filter(|i| {
            catching[*i as usize]
                && (throwing[*i as usize] || local[*i as usize].is_some_and(|(_, write)| write))
        })
        .collect();
    for (a, &first) in guarded.iter().enumerate() {
        for &second in &guarded[a + 1..] {
            if throwing[first as usize] != throwing[second as usize] {
                assert!(
                    first < second,
                    "instruction {second} reads as before {first} across a catching throw"
                );
            }
        }
    }
}

#[test]
fn typed_generated_modules_validate_and_keep_effect_order() {
    for seed in 0..2_000 {
        let wat = typed(seed);
        let bytes = wat::parse_str(&wat).unwrap();
        Validator::new_with_features(WasmFeatures::all())
            .validate_all(&bytes)
            .unwrap_or_else(|error| panic!("seed {seed} does not validate: {error}\n{wat}"));
        let directory = store(&bytes);
        let document: Value =
            serde_json::from_str(&pseudocode(directory.path(), "7", 4, 0, MAX_LINE_LIMIT).unwrap())
                .unwrap();
        assert_eq!(document["status"], "complete", "seed {seed}\n{wat}");
        assert_eq!(document["unknown_operands"], 0, "seed {seed}\n{wat}");
        let order = std::panic::catch_unwind(|| assert_effect_order(&bytes, 4));
        assert!(
            order.is_ok(),
            "seed {seed}\n{wat}\n{}",
            document["text"].as_str().unwrap()
        );
        assert_bytes_owned_once(&bytes, 4);
    }
}

/// Every place that assigns only part of the pending stack, with a
/// pending value below that conflicts with what it assigns. Each one
/// orders through spill_before or spill_forced (which add the effects of
/// what they mark) or assigns the whole frame (flush, spill_all); these
/// fixtures hold them to the guarantees.
#[test]
fn every_partial_assignment_keeps_the_guarantees() {
    let prelude = r#"(module (memory 1) (table 2 funcref) (global (mut i32) (i32.const 0)) (tag $e (param i32))
            (type $t (func (param i32) (result i32)))
            (func $f (param i32) (result i32) local.get 0) (func $g (result i32) i32.const 1)
            (func $h (param i32)) (func $two (result i32 i32) i32.const 1 i32.const 2)"#;
    let sites = [
        // br_if: a forced value writes a local read below it.
        "(func (param i32) (result i32) (local i32)
               block local.get 0 i32.const 3 local.tee 0 call $f i32.const 0 br_if 0 i32.add local.set 1 end local.get 1)",
        "(func (param i32) (result i32)
               block (result i32) local.get 0 i32.const 1 i32.add i32.const 9 local.tee 0 local.get 0 br_if 0 i32.add end)",
        "(func (param i32) (result i32) (local i32)
               block local.get 0 i32.const 0 local.tee 0 br_if 0 local.set 1 end local.get 1)",
        // br and br_table: carried values and the frame below them.
        "(func (param i32) (result i32)
               block (result i32) local.get 0 i32.const 4 local.tee 0 br 0 end local.get 0 i32.add)",
        "(func (param i32) (result i32)
               block (result i32) block (result i32) call $g local.get 0 i32.const 2 local.tee 0 br_table 0 1 1 end end)",
        "(func (param i32) (result i32)
               block $o try_table (catch_all $o)
                 call $g drop local.get 0 i32.const 1 local.tee 0 call $f br_table 0 1 end end local.get 0)",
        // return and tail calls.
        "(func (param i32) (result i32) local.get 0 i32.const 6 local.tee 0 i32.add return)",
        "(func (param i32) (result i32) local.get 0 global.get 0 drop i32.const 1 local.tee 0 i32.add return_call $f)",
        "(func (param i32) (result i32) call $g local.get 0 i32.const 7 local.tee 0 return_call_indirect (type $t))",
        // call_indirect and select operands.
        "(func (param i32) (result i32) local.get 0 i32.const 1 local.tee 0 local.get 0 call_indirect (type $t) i32.add)",
        "(func (param i32) (result i32) call $g global.get 0 local.get 0 i32.load select)",
        "(func (param i32) (result i32) local.get 0 i32.const 2 local.tee 0 local.get 0 select)",
        // A typed select is pure: it may read after a later global write,
        // and the checker must not count it as an effect.
        "(func (param i32) (result i32)
               local.get 0 i32.const 1 local.get 0 select (result i32) global.get 0 global.set 0)",
        // if entry: the condition writes a local read below it.
        "(func (param i32) (result i32) local.get 0 i32.const 5 local.tee 0 if (result i32) i32.const 1 else i32.const 2 end i32.add)",
        // try_table entry and end.
        "(func (param i32) (result i32) block $c (result i32) try_table (catch $e $c) local.get 0 call $f throw $e end i32.const 0 end)",
        "(func (param i32) (result i32) local.get 0 try_table (result i32) i32.const 8 local.tee 0 end i32.add)",
        // end: a carried block result and a loop result above a read.
        "(func (param i32) (result i32) local.get 0 block (result i32) i32.const 3 local.tee 0 end i32.add)",
        "(func (param i32) (result i32) local.get 0 loop (result i32) i32.const 3 local.tee 0 end i32.add)",
        "(func (param i32) (result i32) local.get 0 local.get 0 if (result i32) i32.const 1 local.tee 0 else i32.const 2 end i32.add)",
        // memory.grow between loads, and a multi-value call.
        "(func (param i32) (result i32) local.get 0 i32.load i32.const 1 memory.grow local.get 0 i32.load i32.add i32.add)",
        "(func (param i32) (result i32) (local i32 i32) call $two local.set 1 local.set 2 local.get 1 local.get 2 i32.sub)",
    ];
    for body in sites {
        let wat = format!("{prelude} {body})");
        let bytes = wat::parse_str(&wat).unwrap_or_else(|error| panic!("{error}: {body}"));
        Validator::new_with_features(WasmFeatures::all())
            .validate_all(&bytes)
            .unwrap_or_else(|error| panic!("{error}: {body}"));
        let document = lift_of(&wat, 4);
        assert_eq!(document["status"], "complete", "{body}");
        let order = std::panic::catch_unwind(|| assert_effect_order(&bytes, 4));
        assert!(
            order.is_ok(),
            "{body}\n{}",
            document["text"].as_str().unwrap()
        );
        assert_bytes_owned_once(&bytes, 4);
    }
}

#[test]
fn folding_keeps_effect_order_and_owns_every_byte_once() {
    let mut fixtures = vec![
        "(module (func $f (result i32) i32.const 1) (func $h (param i32))
              (func (param i32) block call $f local.get 0 br_if 0 call $h end))"
            .to_owned(),
        "(module (memory 1) (func (param i32) (result i32)
                local.get 0 i32.load local.get 0 i32.const 5 i32.store))"
            .to_owned(),
        "(module (import \"env\" \"f\" (func (result i32))) (global $g (mut i32) (i32.const 0))
                (func (param i32) (result i32)
                  call 0 i32.const 5 global.set $g local.get 0 i32.const 9 local.set 0 i32.add global.get $g i32.add))"
            .to_owned(),
    ];
    // Seeds 445, 1408, 1678, 4160 and 4959 found a br_if that moved a
    // local read past a write, so every seed below 5,000 runs.
    fixtures.extend((0..5_000).map(generated));
    for wat in &fixtures {
        let bytes = wat::parse_str(wat).unwrap_or_else(|error| panic!("{error}: {wat}"));
        let function = scan(&bytes, u32::MAX).unwrap().module.imported_functions() + {
            let mut count = 0u32;
            for payload in Parser::new(0).parse_all(&bytes) {
                if let Ok(Payload::CodeSectionEntry(_)) = payload {
                    count += 1;
                }
            }
            count - 1
        };
        assert_effect_order(&bytes, function);
        assert_bytes_owned_once(&bytes, function);
    }
}
