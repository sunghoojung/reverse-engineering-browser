//! Tests of the live Wasm engine: shared budget and identity between page
//! script and live calls, call outcomes, memory writes and stale documents,
//! sample windows, bounds refusals, and modules that are not attached.
use super::*;
use super::{
    client::{push_name, push_u32},
    engine::Inst,
    peer::{Parsed, Request, dispatch, perform},
};

fn engine() -> Engine {
    let bytes = wat::parse_str(FIXTURE_WAT).unwrap();
    Engine::load(
        &bytes,
        Attachment {
            instance_id: FIXTURE_INSTANCE,
            document_token_high: FIXTURE_DOCUMENT_HIGH,
            document_token_low: FIXTURE_DOCUMENT_LOW,
            document_epoch: FIXTURE_DOCUMENT_EPOCH,
        },
    )
    .unwrap()
}

#[test]
fn br_table_offset_is_the_real_opcode_byte() {
    let engine = engine();
    let index = engine.br_table_function().unwrap();
    let offset = engine.functions[index as usize]
        .ops
        .iter()
        .find_map(|op| match op {
            Inst::BrTable { offset, .. } => Some(*offset),
            _ => None,
        })
        .unwrap();
    assert_eq!(engine.byte_at(offset), Some(0x0e));
}

#[test]
fn page_script_and_live_call_share_budget_and_identity() {
    let mut engine = engine();
    let index = engine.br_table_function().unwrap();
    engine.run_page_script(index, &[Val::I32(1)]);
    let (status, entered, results, recorded) = engine.call(index, &[Val::I32(0)], Source::LiveCall);
    assert_eq!(status, Status::Ok);
    assert!(entered);
    assert_eq!(results.unwrap()[0], Val::I32(0));
    assert_eq!(recorded.samples, vec![1]);
    assert!(!recorded.gap);
    assert_eq!(engine.samples_used(), 2);
    let page = &engine.observations[0];
    let live = &engine.observations[1];
    assert_eq!(page["source"], "page_script");
    assert_eq!(live["source"], "live_call");
    assert_eq!(page["sample_index"], 0);
    assert_eq!(live["sample_index"], 1);
    assert_eq!(page["table_count"], 1);
    assert_eq!(live["table_count"], 1);
    assert!(page["reason"].is_null());
    assert!(live["reason"].is_null());
    for field in [
        "instance_id",
        "document_token_high",
        "document_token_low",
        "document_epoch",
        "function_index",
        "module_byte_offset",
    ] {
        assert_eq!(page[field], live[field], "{field}");
    }
    assert_eq!(page["module_byte_offset"], live["module_byte_offset"]);
    assert_eq!(
        engine.byte_at(page["module_byte_offset"].as_u64().unwrap() as u32),
        Some(0x0e)
    );
}

#[test]
fn signature_mismatch_does_not_enter_or_spend_a_sample() {
    let mut engine = engine();
    let index = engine.br_table_function().unwrap();
    engine.run_page_script(index, &[Val::I32(1)]);
    let before = engine.entries();
    let (status, entered, results, recorded) = engine.call(index, &[Val::I64(1)], Source::LiveCall);
    assert_eq!(status, Status::SignatureMismatch);
    assert!(!entered);
    assert!(results.is_none());
    assert!(recorded.samples.is_empty());
    assert_eq!(engine.entries(), before);
    assert_eq!(engine.samples_used(), 1);
    assert_eq!(engine.observations.len(), 1);
}

#[test]
fn export_call_returns_a_result_or_a_trap_or_did_not_return() {
    let mut engine = engine();
    let add = engine
        .functions
        .iter()
        .position(|func| func.export_name.as_deref() == Some("add"))
        .unwrap() as u32;
    let (status, entered, results, _) =
        engine.call(add, &[Val::I32(20), Val::I32(22)], Source::LiveCall);
    assert_eq!(
        (status, entered, results.unwrap()[0]),
        (Status::Ok, true, Val::I32(42))
    );
    let trap = engine
        .functions
        .iter()
        .position(|func| func.export_name.as_deref() == Some("trap"))
        .unwrap() as u32;
    let (status, entered, results, _) = engine.call(trap, &[], Source::LiveCall);
    assert_eq!(status, Status::Trap);
    assert!(entered && results.is_none());
    let hang = engine
        .functions
        .iter()
        .position(|func| func.export_name.as_deref() == Some("hang"))
        .unwrap() as u32;
    let (status, entered, results, _) = engine.call(hang, &[Val::I32(1)], Source::LiveCall);
    assert_eq!(status, Status::DidNotReturn);
    assert!(entered && results.is_none());
    let (status, entered, _, _) = engine.call(hang, &[], Source::LiveCall);
    assert_eq!(status, Status::SignatureMismatch);
    assert!(!entered);
}

#[test]
fn write_is_visible_to_a_later_read_and_a_stale_document_is_not() {
    let mut engine = engine();
    let parsed = Parsed::Write {
        name: "memory".into(),
        offset: 8,
        bytes: vec![1, 2, 255],
    };
    let (status, _, _, memory, _, _, _) = perform(&mut engine, parsed);
    assert_eq!(status, Status::Ok);
    assert_eq!(memory["bytes"], json!([1, 2, 255]));
    let (status, _, _, memory, _, _, _) = perform(
        &mut engine,
        Parsed::Read {
            name: "memory".into(),
            offset: 8,
            length: 3,
        },
    );
    assert_eq!(status, Status::Ok);
    assert_eq!(memory["bytes"], json!([1, 2, 255]));
    let before = engine.memory("memory").unwrap();
    engine.navigate();
    let request = Request {
        id: 1,
        op: OP_WRITE,
        instance: FIXTURE_INSTANCE,
        high: FIXTURE_DOCUMENT_HIGH,
        low: FIXTURE_DOCUMENT_LOW,
        epoch: FIXTURE_DOCUMENT_EPOCH,
        payload_len: 0,
    };
    let mut payload = Vec::new();
    push_name(&mut payload, "memory").unwrap();
    push_u32(&mut payload, 8);
    push_u32(&mut payload, 1);
    payload.push(9);
    let (status, entered, _, _) = dispatch(&mut engine, &request, &payload);
    assert_eq!(status, Status::StaleDocument);
    assert!(!entered);
    assert_eq!(engine.memory("memory").unwrap(), before);
    let mut wrong = request;
    wrong.epoch = engine.attachment.document_epoch;
    wrong.instance = FIXTURE_INSTANCE + 1;
    let (status, _, _, _) = dispatch(&mut engine, &wrong, &payload);
    assert_eq!(status, Status::InstanceMismatch);
    assert_eq!(engine.memory("memory").unwrap(), before);
    // A wrong document wins over a wrong instance. Neither is a write.
    let mut both = wrong;
    both.epoch = FIXTURE_DOCUMENT_EPOCH;
    both.instance = FIXTURE_INSTANCE + 1;
    let (status, entered, _, _) = dispatch(&mut engine, &both, &payload);
    assert_eq!(status, Status::StaleDocument);
    assert!(!entered);
    assert_eq!(engine.memory("memory").unwrap(), before);
}

#[test]
fn a_spent_window_is_a_gap_for_either_source_and_the_next_window_records() {
    let mut engine = engine();
    let index = engine.br_table_function().unwrap();
    for _ in 0..SAMPLES_PER_FUNCTION {
        engine.run_page_script(index, &[Val::I32(0)]);
    }
    assert_eq!(engine.samples_used(), SAMPLES_PER_FUNCTION);
    let (status, entered, _, recorded) = engine.call(index, &[Val::I32(0)], Source::LiveCall);
    assert_eq!(status, Status::Ok);
    assert!(entered);
    assert!(recorded.samples.is_empty() && recorded.gap);
    assert_eq!(engine.samples_used(), SAMPLES_PER_FUNCTION);
    assert!(engine.observations.iter().any(|row| {
        row["kind"] == "gap"
            && row["source"] == "live_call"
            && row["reason"] == "native_wasm_dispatch_function_budget_incomplete"
            && row["sample_index"].is_null()
    }));
    // A second later the function records again, and its index is the
    // attachment's next ordinal, not a restarted slot.
    engine.window_started = engine
        .window_started
        .and_then(|started| started.checked_sub(SAMPLE_WINDOW));
    let (_, _, _, recorded) = engine.call(index, &[Val::I32(0)], Source::LiveCall);
    assert_eq!(recorded.samples, vec![SAMPLES_PER_FUNCTION]);
    assert!(!recorded.gap);
    // A full window refuses every function, before any allowance.
    engine.window_samples = DISPATCH_BUDGET;
    let (_, _, _, recorded) = engine.call(index, &[Val::I32(0)], Source::PageScript);
    assert!(recorded.samples.is_empty() && recorded.gap);
    assert_eq!(
        engine.observations.last().unwrap()["reason"],
        "native_wasm_dispatch_budget_incomplete"
    );
    crate::validation::schema("LiveWasmState", &engine.state_json(), 500).unwrap();
}

#[test]
fn br_table_sample_requires_the_real_opcode_and_arm_count() {
    let bytes = wat::parse_str(FIXTURE_WAT).unwrap();
    let offsets = bytes
        .iter()
        .enumerate()
        .filter_map(|(index, byte)| (*byte == 0x0e).then_some(index))
        .collect::<Vec<_>>();
    assert_eq!(offsets.len(), 1);
    let offset = offsets[0];
    assert!(offset >= 8);
    assert_eq!(&bytes[offset..offset + 4], &[0x0e, 0x01, 0x00, 0x01]);
    let mut patched = bytes.clone();
    patched[offset + 1] = 2;
    assert!(
        Engine::load(&patched, fixture_attachment()).is_err(),
        "a br_table whose arm count immediate was rewritten must not attach"
    );
}

#[test]
fn out_of_bounds_is_refused_without_clipping_or_writing() {
    let mut engine = engine();
    let before = engine.memory("memory").unwrap();
    assert_eq!(before.len(), 65_536);
    let (status, entered, _, memory, _, _, _) = perform(
        &mut engine,
        Parsed::Read {
            name: "memory".into(),
            offset: 65_535,
            length: 2,
        },
    );
    assert_eq!(status, Status::OutOfBounds);
    assert!(!entered);
    assert!(memory.is_null());
    let (status, _, _, memory, _, _, _) = perform(
        &mut engine,
        Parsed::Write {
            name: "memory".into(),
            offset: 65_535,
            bytes: vec![9, 9],
        },
    );
    assert_eq!(status, Status::OutOfBounds);
    assert!(memory.is_null());
    assert_eq!(engine.memory("memory").unwrap(), before);
    assert_eq!(engine.writes(), 0);
    let (status, _, _, memory, _, _, _) = perform(
        &mut engine,
        Parsed::Read {
            name: "memory".into(),
            offset: 65_535,
            length: 1,
        },
    );
    assert_eq!(status, Status::Ok);
    assert_eq!(memory["bytes"], json!([0]));
    let (status, _, _, memory, _, _, _) = perform(
        &mut engine,
        Parsed::Read {
            name: "other".into(),
            offset: 0,
            length: 1,
        },
    );
    assert_eq!(status, Status::UnknownMemory);
    assert!(memory.is_null());
}

#[test]
fn the_observation_window_drops_the_oldest_row_and_keeps_the_counters() {
    let mut engine = engine();
    let index = engine.br_table_function().unwrap();
    // 64 samples, then 17 refusals of the same window: 81 rows.
    for _ in 0..SAMPLES_PER_FUNCTION + 17 {
        engine.run_page_script(index, &[Val::I32(0)]);
    }
    assert_eq!(engine.samples_used(), SAMPLES_PER_FUNCTION);
    assert_eq!(engine.gaps, 17);
    let state = engine.state_json();
    assert_eq!(state["observations_truncated"], true);
    assert_eq!(state["dispatch_samples_used"], SAMPLES_PER_FUNCTION);
    assert_eq!(state["dispatch_gaps"], 17);
    let observations = state["observations"].as_array().unwrap();
    assert_eq!(observations.len(), OBSERVATION_WINDOW);
    assert_eq!(observations[0]["kind"], "sample");
    assert_eq!(observations[0]["sample_index"], 49);
    let last = observations.last().unwrap();
    assert_eq!(last["kind"], "gap");
    assert_eq!(
        last["reason"],
        "native_wasm_dispatch_function_budget_incomplete"
    );
    assert!(last["sample_index"].is_null());
    assert!(observations.iter().all(|row| match row["kind"].as_str() {
        Some("sample") => row["reason"].is_null() && row["sample_index"].as_u64().is_some(),
        Some("gap") => {
            row["reason"] == "native_wasm_dispatch_function_budget_incomplete"
                && row["sample_index"].is_null()
        }
        _ => false,
    }));
    assert!(observations.iter().all(|row| {
        row["sample_index"]
            .as_u64()
            .is_none_or(|index| index < u64::from(SAMPLES_PER_FUNCTION))
    }));
    crate::validation::schema("LiveWasmState", &state, 500).unwrap();
}

#[test]
fn loop_and_multi_result_branches_follow_the_label_types() {
    let mut engine = load_wat(
        r#"(module
                (func (export "spin") (result i32)
                  (loop (result i32)
                    br 0))
                (func (export "pair") (result i32 i64)
                  i32.const 3
                  i64.const 4
                  br 0)
              )"#,
    );
    let spin = export_index(&engine, "spin");
    let (status, entered, results, _) = engine.call(spin, &[], Source::LiveCall);
    assert_eq!(status, Status::DidNotReturn);
    assert!(entered);
    assert!(results.is_none());
    let pair = export_index(&engine, "pair");
    let (status, entered, results, _) = engine.call(pair, &[], Source::LiveCall);
    assert_eq!(status, Status::Ok);
    assert!(entered);
    assert_eq!(results.unwrap(), vec![Val::I32(3), Val::I64(4)]);
}

#[test]
fn an_import_or_an_unimplemented_body_is_not_entered() {
    let mut engine = load_wat(
        r#"(module
                (func (import "env" "f") (param i32) (result i32))
                (func (export "sub") (param i32 i32) (result i32)
                  local.get 0
                  local.get 1
                  i32.sub)
                (memory (export "memory") 1)
              )"#,
    );
    let before = engine.entries();
    let (status, entered, results, recorded) = engine.call(0, &[Val::I32(1)], Source::LiveCall);
    assert_eq!(status, Status::Unsupported);
    assert!(!entered);
    assert!(results.is_none());
    assert!(recorded.samples.is_empty());
    let sub = export_index(&engine, "sub");
    let (status, entered, _, _) = engine.call(sub, &[Val::I32(1), Val::I32(2)], Source::LiveCall);
    assert_eq!(status, Status::Unsupported);
    assert!(!entered);
    assert_eq!(engine.entries(), before);
    assert_eq!(engine.samples_used(), 0);
}

#[test]
fn a_data_segment_or_invalid_module_is_not_attached() {
    let data = wat::parse_str(
        r#"(module
                (memory (export "memory") 1)
                (data (i32.const 0) "hi"))"#,
    )
    .unwrap();
    assert!(Engine::load(&data, fixture_attachment()).is_err());
    assert!(Engine::load(&[0x00, 0x61, 0x73, 0x6d], fixture_attachment()).is_err());
}

fn fixture_attachment() -> Attachment {
    Attachment {
        instance_id: FIXTURE_INSTANCE,
        document_token_high: FIXTURE_DOCUMENT_HIGH,
        document_token_low: FIXTURE_DOCUMENT_LOW,
        document_epoch: FIXTURE_DOCUMENT_EPOCH,
    }
}

fn load_wat(text: &str) -> Engine {
    let bytes = wat::parse_str(text).unwrap();
    Engine::load(&bytes, fixture_attachment()).unwrap()
}

fn export_index(engine: &Engine, name: &str) -> u32 {
    engine
        .functions
        .iter()
        .position(|func| func.export_name.as_deref() == Some(name))
        .unwrap() as u32
}
