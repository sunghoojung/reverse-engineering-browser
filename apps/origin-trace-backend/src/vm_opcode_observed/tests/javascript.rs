//! Observed claims from JavaScript dispatch samples and native JavaScript
//! dispatch rows, and native JavaScript nesting.
use super::*;
use crate::vm_opcode::{facts::over, native_js};

/// One native `vm_dispatch_sample` naming interpreter artifact `artifact`.
fn dispatch_sample(seq: u64, artifact: u64, opcode: u32, handler: u32) -> Value {
    let mut payload = vec![0u8; 128];
    payload[..4].copy_from_slice(&[1, 0, 128, 0]);
    put(&mut payload, 8, opcode.into(), 4);
    put(&mut payload, 12, handler.into(), 4);
    put(&mut payload, 16, seq, 4);
    put(&mut payload, 24, 1, 8);
    put(&mut payload, 32, 1, 8);
    put(&mut payload, 40, artifact, 8);
    let mut row = event("vm_dispatch_sample", seq, 0, artifact, &payload);
    row["protocol_version"] = json!(2);
    row
}

/// Owned synthetic interpreter. Its table is filled by a host callback
/// at runtime, so recovery sees only the three literal entries.
const RUNTIME_TABLE: &str = "function run(code,stack,install){var pc=0;var ops={1:function(){stack.push(code[pc++])},2:function(){stack.pop()},3:function(){pc=code.length}};install(ops);while(pc<code.length){ops[code[pc++]](stack);}return stack;}";

#[test]
fn javascript_runtime_table_claims_are_observed_and_compared() {
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", RUNTIME_TABLE.as_bytes(), 0, 0);
    let other = artifact(root.path(), 9, "javascript", b"function other(){}", 0, 0);
    let mut stale = dispatch_sample(20, 1, 4, 4);
    stale["navigation_id"] = json!("8");
    let mut truncated = dispatch_sample(21, 1, 4, 4);
    truncated["payload_truncated"] = json!(true);
    let events = [
        dispatch_sample(10, 1, 1, 1),
        dispatch_sample(11, 1, 3, 7),
        dispatch_sample(12, 1, 3, 7),
        dispatch_sample(13, 1, 5, 5),
        // Never attached: another artifact, a stale navigation, a truncated record.
        dispatch_sample(14, 9, 4, 4),
        stale,
        truncated,
    ];
    let workspace = analyze(root.path(), &[source, other], &events);
    let claims = workspace["observed_claims"].as_array().unwrap();
    let states = claims
        .iter()
        .map(|c| {
            (
                c["opcode"].as_u64().unwrap(),
                c["handler"]["handler_index"].as_u64().unwrap(),
                c["sample_count"].as_u64().unwrap(),
                c["static_claim"]["state"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        states,
        [
            (1, 1, 1, "agrees"),
            (3, 7, 2, "disagrees"),
            (5, 5, 1, "absent")
        ]
    );
    for claim in claims {
        assert_eq!(claim["confidence"], "observed");
        assert_eq!(claim["stream"], "dispatch-sample");
        assert_eq!(claim["site_attribution"], "sole-interpreter-candidate");
        assert!(claim["selector"].is_null());
    }
    assert_eq!(
        claims[1]["events"],
        json!([{"session_id":"41","process_id":41,"sequence_number":"11"},{"session_id":"41","process_id":41,"sequence_number":"12"}])
    );
    // The static row is unchanged and still names its own handler.
    let three = workspace["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["opcode"] == 3)
        .unwrap();
    assert_eq!(three["handler_index"], 3);
    assert!(workspace["unknowns"].as_array().unwrap().iter().any(|u| {
        u.as_str()
            .unwrap()
            .starts_with("1 observed dispatch claim disagrees")
    }));
    assert_eq!(workspace["sample_count"], 4);
    // The viewer recomputes each comparison; a document cannot hide a contradiction.
    let mut forged = document(root.path());
    forged["workspaces"][0]["observed_claims"][1]["static_claim"]["state"] = json!("agrees");
    assert!(!ui_accepts(&forged));
}

/// A one-shot header switch is withheld by the gate; the loop's table is
/// built at runtime. Observed rows supply the claims and name the gap.
#[test]
fn withheld_static_claims_stay_withheld_beside_observed_claims() {
    let source = "function run(code,stack,build){var pc=0;var ops=build();switch(code[pc]){case 1:stack.push(1);break;case 2:stack.pop();break;case 3:stack.length=0;break;}pc++;while(pc<code.length){ops[code[pc++]](stack);}return stack;}";
    let root = tempfile::tempdir().unwrap();
    let js = artifact(root.path(), 1, "javascript", source.as_bytes(), 0, 0);
    let workspace = analyze(
        root.path(),
        &[js],
        &[dispatch_sample(10, 1, 2, 2), dispatch_sample(11, 1, 6, 6)],
    );
    assert!(
        omission(&workspace, "handler-withheld").is_some(),
        "{workspace:#}"
    );
    let claims = workspace["observed_claims"].as_array().unwrap();
    assert_eq!(
        claims[0]["static_claim"],
        json!({"state":"withheld","opcode":2,"handler_index":null,"byte_offset":null})
    );
    assert_eq!(claims[1]["static_claim"]["state"], "absent");
}

/// Owned two-level interpreter: an outer `switch` loop whose opcode 11
/// handler runs an inner `ops[code[ip++]](s)` loop, plus a one-shot router
/// that is not an interpreter. Opcode ranges are disjoint, so each site's
/// static claims are its own.
const TWO_LEVEL: &str = "function run(program,code,s){var pc=0;var ops=[function(t){t.acc+=1},function(t){t.acc*=2},function(t){t.halt=true}];function inner(){var ip=0;s.halt=false;while(!s.halt&&ip<code.length){ops[code[ip++]](s);}}while(pc<program.length){switch(program[pc++]){case 10:s.acc=0;break;case 11:inner();break;case 12:s.out.push(s.acc);break;case 13:return s.out;}}return s.out;}function name(k){switch(k){case 0:return 'a';case 1:return 'b';case 2:return 'c';}}";

fn utf16(source: &str, byte: usize) -> u32 {
    source[..byte].encode_utf16().count() as u32
}

/// V8's SharedFunctionInfo span of the `index`th `function(t)` of the
/// inner table: its parameter `(` to just after its `}`.
fn table_function(source: &str, index: usize) -> (u32, u32) {
    let start = source.match_indices("function(t)").nth(index).unwrap().0 + "function".len();
    let end = start + source[start..].find('}').unwrap() + 1;
    (utf16(source, start), utf16(source, end))
}

/// A native JavaScript dispatch record of `source` in the test scope.
#[allow(clippy::too_many_arguments)]
fn js_row(
    source: &str,
    seq: u64,
    anchor: usize,
    indexed: bool,
    selector: Option<u32>,
    handler: Option<(u32, u32)>,
    activation: u32,
    parent: u32,
    flags: u8,
) -> Value {
    let key = crate::vm_opcode::native_js::source_key(source.as_bytes()).unwrap();
    let mut payload = [0u8; 128];
    payload[..4].copy_from_slice(&[1, 0, 128, 0]);
    payload[4] = if indexed { 2 } else { 1 };
    payload[5] = if selector.is_some() { 1 } else { 3 };
    payload[7] = flags | if handler.is_some() { 8 } else { 0 };
    put(&mut payload, 8, 9, 4);
    put(&mut payload, 12, utf16(source, anchor).into(), 4);
    put(&mut payload, 16, key.length.into(), 4);
    put(&mut payload, 20, selector.unwrap_or(0).into(), 4);
    if let Some((start, end)) = handler {
        put(&mut payload, 24, 9, 4);
        put(&mut payload, 28, start.into(), 4);
        put(&mut payload, 32, end.into(), 4);
    }
    put(&mut payload, 36, activation.into(), 4);
    put(&mut payload, 40, parent.into(), 4);
    put(&mut payload, 46, seq % 256, 2);
    payload[48..80].copy_from_slice(&key.sha256);
    let mut row = event("js_dispatch_observation", seq, 0, 0, &payload);
    row["navigation_id"] = json!("0");
    row
}

fn two_level_sites() -> (usize, usize, usize) {
    (
        TWO_LEVEL.find("switch(program").unwrap(),
        TWO_LEVEL.find("ops[code").unwrap() + 3,
        TWO_LEVEL.find("switch(k)").unwrap(),
    )
}

#[test]
fn native_javascript_claims_are_site_scoped_and_nesting_links_through_the_parent() {
    let (outer, inner, router) = two_level_sites();
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", TWO_LEVEL.as_bytes(), 0, 0);
    let row = |seq, anchor, indexed, selector, handler, activation, parent, flags| {
        js_row(
            TWO_LEVEL, seq, anchor, indexed, selector, handler, activation, parent, flags,
        )
    };
    let (add, double, halt) = (
        table_function(TWO_LEVEL, 0),
        table_function(TWO_LEVEL, 1),
        table_function(TWO_LEVEL, 2),
    );
    let mut other = js_row("switch(z){}", 30, 0, false, Some(1), None, 9, 0, 1);
    other["sequence_number"] = json!("30");
    let events = [
        row(10, outer, false, Some(10), None, 1, 0, 1),
        row(11, outer, false, Some(11), None, 1, 0, 0),
        row(12, inner, true, Some(0), Some(add), 2, 1, 1),
        row(13, inner, true, Some(1), Some(double), 2, 1, 0),
        row(14, inner, true, Some(2), Some(halt), 2, 1, 0),
        // A runtime-replaced table entry: selector 1 ran the `add` handler.
        row(15, inner, true, Some(1), Some(add), 2, 1, 0),
        row(16, outer, false, Some(13), None, 1, 0, 0),
        // A non-interpreter router, a position that is no site, and a
        // string selector: retained and counted, never claimed.
        row(17, router, false, Some(0), None, 3, 0, 1),
        row(18, outer + 1, false, Some(10), None, 1, 0, 0),
        row(19, outer, false, None, None, 1, 0, 0),
        // Another script's record: not this workspace's evidence.
        other,
    ];
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
    assert_eq!(workspace["native_js_observation_count"], 10);
    let claims = workspace["observed_claims"].as_array().unwrap();
    let summary = claims
        .iter()
        .map(|claim| {
            (
                claim["site"]["anchor_offset"].as_u64().unwrap() as usize,
                claim["opcode"].as_u64().unwrap(),
                claim["handler"]["kind"].as_str().unwrap(),
                claim["sample_count"].as_u64().unwrap(),
                claim["static_claim"]["state"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        [
            (inner, 0, "handler-span", 1, "agrees"),
            // Keyed by handler span: the replaced entry ran `add`.
            (inner, 1, "handler-span", 1, "disagrees"),
            (inner, 1, "handler-span", 1, "agrees"),
            (inner, 2, "handler-span", 1, "agrees"),
            (outer, 10, "switch-case", 1, "agrees"),
            (outer, 11, "switch-case", 1, "agrees"),
            (outer, 13, "switch-case", 1, "agrees"),
        ]
    );
    for claim in claims {
        assert_eq!(claim["stream"], "native-js");
        assert_eq!(claim["site_attribution"], "exact");
        assert_eq!(claim["selector"], claim["opcode"]);
        assert!(claim["site"]["line"].is_u64());
    }
    assert!(workspace["unknowns"].as_array().unwrap().iter().any(|u| {
        u.as_str()
            .unwrap()
            .starts_with("1 observed dispatch claim disagrees")
    }));
    for reason in [
        "observed-claims-not-interpreter",
        "native-js-observation-unsited",
        "native-js-selector-not-integer",
    ] {
        assert!(omission(&workspace, reason).is_some(), "{reason}");
    }
    let nested = workspace["nested_guests"].as_array().unwrap();
    assert_eq!(nested.len(), 1);
    let guest = &nested[0];
    assert_eq!(guest["runtime"], "javascript");
    assert_eq!(guest["outer"]["activation_id"], 1);
    assert_eq!(guest["outer"]["selector"], 11);
    assert_eq!(guest["outer"]["dispatch_event"]["sequence_number"], "11");
    assert_eq!(guest["outer"]["basis"], "contiguous-sequence");
    assert_eq!(guest["outer"]["site"]["anchor_offset"], outer);
    assert_eq!(guest["inner"]["site"]["anchor_offset"], inner);
    assert_eq!(guest["inner"]["sample_count"], 4);
    assert_eq!(
        guest["inner"]["observed_opcodes"],
        json!([{"opcode":0,"sample_count":1},{"opcode":1,"sample_count":2},{"opcode":2,"sample_count":1}])
    );
    // The record of other text is visible at the analysis input.
    let analysis: Value = serde_json::from_slice(
        &fs::read(root.path().join("analysis/vm-analysis-v1.json")).unwrap(),
    )
    .unwrap();
    assert!(
        analysis["input_coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["reason"] == "native-js-observation-unmatched"
                && row["observed_records"] == 1)
    );
    // The arming export names the inner interpreter, not the router. The
    // outer switch has no operand or jump, so it is listed with its entry to
    // be armed by hand, as its rows above were.
    let arming = &workspace["js_dispatch_arming"];
    let anchors = arming["sites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|site| site["anchor_offset"].as_u64().unwrap() as usize)
        .collect::<Vec<_>>();
    assert_eq!(anchors, [inner]);
    let file = arming["file"].as_str().unwrap();
    let key = crate::vm_opcode::native_js::source_key(TWO_LEVEL.as_bytes()).unwrap();
    assert!(file.starts_with(&format!(
        "{{\"sites\":[{{\"anchor_offset\":{inner},\"artifact_id\":\"1\",\"artifact_sha256\":\"{}\",\"byte_offset\":",
        hex::encode(Sha256::digest(TWO_LEVEL.as_bytes()))
    )));
    assert!(file.contains(&format!(
        "\"shape\":\"indexed-call\",\"source_length\":{},\"source_sha256\":\"{}\"",
        key.length,
        hex::encode(key.sha256)
    )));
    assert!(file.ends_with("],\"version\":1}"));
    assert_eq!(
        arming["refused"],
        json!([{
            "byte_offset": outer,
            "instruction": "switch",
            "reason": "js-dispatch-switch-walks-in-order",
            "site": {
                "anchor_offset": outer,
                "artifact_id": "1",
                "artifact_sha256": hex::encode(Sha256::digest(TWO_LEVEL.as_bytes())),
                "byte_offset": outer,
                "shape": "switch",
                "source_length": key.length,
                "source_sha256": hex::encode(key.sha256),
            },
        }])
    );
}

/// More nested guests, inner opcodes, and intervening events than
/// producers before 2.21.0 kept (64 guests, 64 opcodes, and a 4096-event
/// window for a contiguous outer dispatch) are kept whole.
#[test]
fn native_javascript_nesting_keeps_every_guest_opcode_and_window() {
    let (outer, inner, _) = two_level_sites();
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", TWO_LEVEL.as_bytes(), 0, 0);
    let add = table_function(TWO_LEVEL, 0);
    let row = |seq, anchor, indexed, selector, handler, activation, parent, flags| {
        js_row(
            TWO_LEVEL, seq, anchor, indexed, selector, handler, activation, parent, flags,
        )
    };
    let mut seq = 10;
    let mut next = || {
        seq += 1;
        seq
    };
    let mut events = vec![row(next(), outer, false, Some(10), None, 1, 0, 1)];
    for guest in 0..70u32 {
        events.push(row(next(), outer, false, Some(11), None, 1, 0, 0));
        if guest == 69 {
            // Another module's VM records between the outer dispatch and
            // the inner activation keep the window contiguous.
            for _ in 0..5000 {
                events.push(event(
                    "wasm_dispatch_observation",
                    next(),
                    0,
                    999,
                    &[0; 128],
                ));
            }
        }
        let opcodes = if guest == 0 { 70 } else { 1 };
        for opcode in 0..opcodes {
            let flags = u8::from(opcode == 0);
            events.push(row(
                next(),
                inner,
                true,
                Some(opcode),
                Some(add),
                2 + guest,
                1,
                flags,
            ));
        }
    }
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
    let nested = workspace["nested_guests"].as_array().unwrap();
    assert_eq!(nested.len(), 70);
    let first = &nested[0]["inner"];
    assert_eq!(first["observed_opcodes"].as_array().unwrap().len(), 70);
    assert_eq!(first["omitted_opcode_count"], 0);
    assert_eq!(first["sample_count"], 70);
    assert_eq!(nested[69]["inner"]["activation_id"], 71);
    assert!(
        nested
            .iter()
            .all(|guest| guest["outer"]["basis"] == "contiguous-sequence")
    );
}

/// A script with more interpreter candidates than one site file arms, as
/// Turnstile's 32 do past 4 KiB, reaches the schema and the shipped UI
/// with its whole file: the 256 sites the record's slot allows, and the
/// rest refused at that limit.
#[test]
fn a_full_javascript_arming_export_is_accepted_whole() {
    let source = (0..=crate::vm_opcode::native_js::SITE_LIMIT - 1)
        .map(|n| format!("function more{n}(p){{var pc=0;while(pc<p.length){{switch(p[pc++]){{case 0:pc+=1;break;case 1:return pc;}}}}}}"))
        .fold(TWO_LEVEL.to_owned(), |text, more| text + &more);
    let root = tempfile::tempdir().unwrap();
    let artifact = artifact(root.path(), 1, "javascript", source.as_bytes(), 0, 0);
    let workspace = analyze(root.path(), std::slice::from_ref(&artifact), &[]);
    let arming = &workspace["js_dispatch_arming"];
    assert_eq!(
        arming["sites"].as_array().unwrap().len(),
        crate::vm_opcode::native_js::SITE_LIMIT
    );
    let refused = arming["refused"].as_array().unwrap();
    // The withheld outer switch of the first script takes no slot.
    assert_eq!(
        refused
            .iter()
            .map(|row| row["reason"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "js-dispatch-switch-walks-in-order",
            "js-dispatch-site-limit"
        ]
    );
    let file = arming["file"].as_str().unwrap();
    assert!(
        (64 * 1024..128 * 1024).contains(&file.len()),
        "{}",
        file.len()
    );
}

#[test]
fn native_javascript_nesting_refuses_unknown_parents_threads_and_reentry() {
    let (outer, inner, _) = two_level_sites();
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", TWO_LEVEL.as_bytes(), 0, 0);
    let add = table_function(TWO_LEVEL, 0);
    let row = |seq, anchor, indexed, selector, handler, activation, parent, flags| {
        js_row(
            TWO_LEVEL, seq, anchor, indexed, selector, handler, activation, parent, flags,
        )
    };
    let events = [
        row(10, outer, false, Some(11), None, 1, 0, 1),
        // parent unknown: never linked, not counted as unproven.
        row(11, inner, true, Some(0), Some(add), 2, 0, 1 | 2),
        // A reentrant activation at the outer site is not a nested guest.
        row(12, outer, false, Some(10), None, 3, 1, 1),
        // A parent that never dispatched in the retained rows.
        row(13, inner, true, Some(0), Some(add), 5, 4, 1),
    ];
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
    assert!(workspace.get("nested_guests").is_none());
    assert!(
        omission(&workspace, "nested-guest-unproven")
            .unwrap()
            .starts_with("1 native JavaScript activation names")
    );
    // A threaded handler cycle is one guest, so a parent there is unproven.
    let threaded =
        include_str!("../../../../../tools/fixtures/dispatch-shapes/threaded-interpreter.js");
    let roles = crate::vm::dispatch_roles("javascript", threaded.as_bytes()).unwrap();
    let sites = roles
        .js_sites()
        .iter()
        .filter(|site| site.kind == crate::vm::dispatch_shape::Kind::Threaded)
        .map(|site| site.anchors[0])
        .collect::<Vec<_>>();
    assert_eq!(sites.len(), 2);
    let rows = [(1, sites[0], 1, 0), (2, sites[1], 2, 1)]
        .map(|(seq, anchor, activation, parent)| {
            let event = js_row(
                threaded,
                seq,
                anchor,
                true,
                Some(0),
                None,
                activation,
                parent,
                1,
            );
            let artifact = json!({"kind":"javascript","session_id":"41","frame_id":"43"});
            over(&[event], |facts, again| {
                let text = threaded.as_bytes();
                native_js::collect(&artifact, text, &facts.javascript, again)
                    .unwrap()
                    .rows
            })
        })
        .concat();
    assert_eq!(rows.len(), 2);
    let derived = super::super::derive(super::super::Inputs {
        runtime: "javascript",
        roles: Some(&roles),
        classification: None,
        handlers: &[],
        withheld: &Default::default(),
        samples: &[],
        physical: &[],
        guest: &[],
        javascript: &rows,
        indirect: &[],
        tables: None,
        facts: &Default::default(),
    });
    assert!(derived.nested.is_empty());
    assert!(
        derived
            .omissions
            .iter()
            .any(|row| row["reason"] == "nested-guest-unproven")
    );
}

/// The same record from a dedicated worker with its own context.
fn in_worker(mut row: Value, context: &str) -> Value {
    let mut payload = hex::decode(row["payload"].as_str().unwrap()).unwrap();
    payload[0] = 4;
    payload[44..48].fill(0);
    payload[80] = 43;
    payload[88] = 2;
    row["payload"] = json!(hex::encode(payload));
    row["frame_id"] = json!(context);
    row
}

#[test]
fn native_javascript_nesting_keeps_two_workers_with_one_thread_id_apart() {
    let (outer, inner, _) = two_level_sites();
    let root = tempfile::tempdir().unwrap();
    // The worker's own artifact: no frame.
    let mut source = artifact(root.path(), 1, "javascript", TWO_LEVEL.as_bytes(), 0, 0);
    source["frame_id"] = json!("0");
    let add = table_function(TWO_LEVEL, 0);
    let first = js_row(TWO_LEVEL, 10, outer, false, Some(11), None, 1, 0, 1);
    let second = js_row(TWO_LEVEL, 11, inner, true, Some(0), Some(add), 2, 1, 1);
    let nested = |outer_context, inner_context| {
        let events = [
            in_worker(first.clone(), outer_context),
            in_worker(second.clone(), inner_context),
        ];
        let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
        assert_eq!(workspace["native_js_observation_count"], 2);
        // A worker's record needs no artifact of its own frame to be matched.
        let analysis = fs::read_to_string(root.path().join("analysis/vm-analysis-v1.json"));
        assert!(
            !analysis
                .unwrap()
                .contains("native-js-observation-unmatched")
        );
        workspace
            .get("nested_guests")
            .map(|rows| rows.as_array().unwrap().len())
    };
    // One worker links its inner interpreter. A later worker that was given
    // the ended one's thread ID counts activations from 1 again, so its
    // parent 1 is not the first worker's.
    assert_eq!(nested("77", "77"), Some(1));
    assert_eq!(nested("77", "78"), None);
}

/// A version 3 record of `source` for the shapes that version added.
fn read_row(
    source: &str,
    seq: u64,
    shape: u8,
    anchor: usize,
    selector: u32,
    handler: Option<(u32, u32)>,
    (activation, parent): (u32, u32),
) -> Value {
    let mut row = js_row(
        source,
        seq,
        anchor,
        true,
        Some(selector),
        handler,
        activation,
        parent,
        0,
    );
    let mut payload = hex::decode(row["payload"].as_str().unwrap()).unwrap();
    payload[0] = 3;
    payload[4] = shape;
    row["payload"] = json!(hex::encode(payload));
    row
}

/// The three interpreters whose handler is picked before the call: a
/// temporary called later, a self call whose handlers return the next one, and
/// an if ladder. Each record becomes a claim at its own static site.
const PICKED_FIRST: &str = "function run(code,s){var pc=0;var ops=[function(t){t.acc+=1},function(t){t.acc*=2},function(t){t.halt=true}];while(pc<code.length){const h=ops[code[pc++]];h(s);}return s;}\nfunction chain(code,s){let ip=0;const steps=[function(t){t.acc+=1;return steps[code[ip++]];},function(t){t.acc-=1;return steps[code[ip++]];},function(t){return null;}];let h=steps[code[ip++]];while(h){h=h(s);}return s;}\nfunction ladder(code,s){var at=0,op;while(at<code.length){op=code[at++];if(op===20){s.acc+=1}else if(op===21){s.acc-=1}else if(op===22){return s}else{at=code[at]}}}";

#[test]
fn handlers_picked_by_a_read_and_if_ladders_become_claims_at_their_sites() {
    let find = |needle: &str| PICKED_FIRST.find(needle).unwrap();
    let alias = find("ops[code") + 3;
    let reads = PICKED_FIRST
        .match_indices("steps[code")
        .map(|(at, _)| at + 5)
        .collect::<Vec<_>>();
    let test = find("op===20");
    let (add, double) = (
        table_function(PICKED_FIRST, 0),
        table_function(PICKED_FIRST, 1),
    );
    let (step, stop) = (
        table_function(PICKED_FIRST, 3),
        table_function(PICKED_FIRST, 5),
    );
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", PICKED_FIRST.as_bytes(), 0, 0);
    let row = |seq, shape, anchor, selector, handler, ids| {
        read_row(PICKED_FIRST, seq, shape, anchor, selector, handler, ids)
    };
    let events = [
        row(10, 3, alias, 0, Some(add), (1, 0)),
        // The entry was replaced at run time: selector 0 picked `double`.
        row(11, 3, alias, 0, Some(double), (1, 0)),
        // The loop reads the first handler; that handler's own activation reads
        // the next one, a child of the loop's, which is no nested guest.
        row(12, 3, reads[2], 0, Some(step), (2, 0)),
        row(13, 3, reads[0], 2, Some(stop), (3, 2)),
        row(14, 4, test, 20, None, (4, 0)),
        row(15, 4, test, 22, None, (4, 0)),
        // The anchor of another shape is no site.
        row(16, 4, alias, 0, None, (5, 0)),
    ];
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
    assert_eq!(workspace["native_js_observation_count"], 7);
    let claims = workspace["observed_claims"].as_array().unwrap();
    let mut summary = claims
        .iter()
        .map(|claim| {
            (
                claim["site"]["anchor_offset"].as_u64().unwrap() as usize,
                claim["site"]["byte_offset"].as_u64().unwrap() as usize,
                claim["opcode"].as_u64().unwrap(),
                claim["handler"]["kind"].as_str().unwrap(),
                claim["handler"]["byte_offset"].as_u64(),
            )
        })
        .collect::<Vec<_>>();
    summary.sort_unstable();
    let at = |span: (u32, u32)| Some(u64::from(span.0));
    let mut expected = [
        (alias, find("h(s);}return"), 0, "handler-span", at(add)),
        (alias, find("h(s);}return"), 0, "handler-span", at(double)),
        (reads[2], find("h=h(s)"), 0, "handler-span", at(step)),
        (reads[0], find("h=h(s)"), 2, "handler-span", at(stop)),
        (test, test, 20, "compare-case", None),
        (test, test, 22, "compare-case", None),
    ];
    expected.sort_unstable();
    assert_eq!(summary, expected);
    assert!(omission(&workspace, "native-js-observation-unsited").is_some());
    assert!(workspace["nested_guests"].is_null());
    assert!(omission(&workspace, "nested-guest-unproven").is_none());
    // Recovery names no handler for an if ladder.
    for claim in claims
        .iter()
        .filter(|c| c["handler"]["kind"] == "compare-case")
    {
        assert_ne!(claim["static_claim"]["state"], "agrees");
        assert_ne!(claim["static_claim"]["state"], "disagrees");
    }
    let shapes = workspace["js_dispatch_arming"]["sites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|site| site["shape"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        shapes,
        [
            "indexed-read",
            "indexed-read",
            "indexed-read",
            "indexed-read",
            "compare-chain"
        ]
    );
    // The viewer rebuilds each claim from its rows: one cannot be moved to
    // another read of the same self call.
    let mut forged = document(root.path());
    let claims = forged["workspaces"][0]["observed_claims"]
        .as_array_mut()
        .unwrap();
    let moved = claims
        .iter_mut()
        .find(|claim| claim["site"]["anchor_offset"] == reads[0])
        .unwrap();
    moved["site"]["anchor_offset"] = json!(reads[1]);
    assert!(!ui_accepts(&forged));
}

/// Two reads pick two handlers before either runs, and the first one is an
/// interpreter of its own. `prepare` is one that no read picked.
const PICKED_TWICE: &str = "function outer(code,s){var pc=0;var ops=[inner],more=[function(t){t.acc+=1},function(t){t.acc*=2}];while(pc<code.length){const h=ops[code[pc++]];const g=more[code[pc++]];h(s);g(s);}return s;}\nfunction inner(s){var at=0;while(at<s.code.length){switch(s.code[at++]){case 0:s.acc+=1;break;case 1:s.acc-=1;break;}}}\nfunction once(code,s){var ip=0;var set=[function(t){t.acc+=1},function(t){t.acc-=1}];while(ip<code.length){const f=set[code[ip++]];inner(s);f(s);}return s;}";

#[test]
fn a_handler_that_was_only_picked_is_never_named_as_the_one_that_drove_a_guest() {
    let find = |needle: &str| PICKED_TWICE.find(needle).unwrap();
    let (first, second) = (find("ops[code") + 3, find("more[code") + 4);
    let (inner, only) = (find("switch("), find("set[code") + 3);
    let handler = table_function(PICKED_TWICE, 1);
    let events = [
        // `h` and `g` are picked, then `h` runs the inner interpreter.
        read_row(PICKED_TWICE, 10, 3, first, 0, None, (1, 0)),
        read_row(PICKED_TWICE, 11, 3, second, 1, Some(handler), (1, 0)),
        js_row(PICKED_TWICE, 12, inner, false, Some(1), None, 2, 1, 1),
        // `f` is picked, then `inner` runs, and only then is `f` called.
        read_row(PICKED_TWICE, 20, 3, only, 1, Some(handler), (3, 0)),
        js_row(PICKED_TWICE, 21, inner, false, Some(0), None, 4, 3, 1),
    ];
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", PICKED_TWICE.as_bytes(), 0, 0);
    let workspace = analyze(root.path(), &[source], &events);
    assert_eq!(workspace["native_js_observation_count"], 5);
    assert!(workspace["nested_guests"].is_null());
    let detail = omission(&workspace, "nested-guest-unproven").unwrap();
    assert!(detail.starts_with("2 native JavaScript activations name"));
    assert!(detail.contains("picks its handlers before it calls them"));

    // The viewer refuses a document that names one anyway.
    let rows = workspace["native_js_observations"].as_array().unwrap();
    let at = |anchor: usize| {
        let site = |rows: &Value, anchor: u64| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|site| site["location"]["anchor_offset"] == anchor)
                .unwrap()["location"]
                .clone()
        };
        let location = site(
            &workspace["dispatch_classification"]["sites"],
            anchor as u64,
        );
        json!({"function_index":null,"byte_offset":location["byte_offset"],"line":location["line"],
            "column":location["column"],"anchor_offset":anchor})
    };
    let mut forged = document(root.path());
    forged["workspaces"][0]["nested_guests"] = json!([{
        "confidence":"observed","runtime":"javascript",
        "outer":{"activation_id":3,"site":at(only),"dispatch_event":rows[3]["event"],"selector":1,
            "selector_kind":"integer","handler":{"kind":"handler-span","byte_offset":rows[3]["handler"]["byte_offset"],"byte_size":rows[3]["handler"]["byte_size"]},"basis":"contiguous-sequence"},
        "inner":{"activation_id":4,"site":at(inner),"first_event":rows[4]["event"],"sample_count":1,
            "events":[rows[4]["event"]],"observed_opcodes":[{"opcode":0,"sample_count":1}],"omitted_opcode_count":0},
    }]);
    assert!(!ui_accepts(&forged));
}

/// The call reads its temporary before its arguments run, so the read in them
/// picks a later call's handler: the site has no anchor, and the viewer keeps
/// the document.
#[test]
fn a_read_inside_its_own_call_leaves_a_document_the_viewer_accepts() {
    let text = format!(
        "{PICKED_FIRST}\nfunction late(c,t,s){{var p=0,h;while(p<c.length){{h(s,h=t[c[p++]]);}}}}"
    );
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", text.as_bytes(), 0, 0);
    let workspace = analyze(root.path(), &[source], &[]);
    let arming = &workspace["js_dispatch_arming"];
    assert_eq!(arming["sites"].as_array().unwrap().len(), 5);
    assert_eq!(arming["refused"][0]["instruction"], "aliased call");
    assert_eq!(
        arming["refused"][0]["reason"],
        "js-dispatch-shape-unobservable"
    );
    assert!(ui_accepts(&document(root.path())));
}

/// The workspace of an armed text names the contexts that compiled it and say
/// nothing about one of its sites.
#[test]
fn an_armed_workspace_names_the_contexts_that_stayed_quiet() {
    use crate::js_dispatch_quiet::tests::{arm, compiled, place};
    let (outer, inner, _) = two_level_sites();
    let root = tempfile::tempdir().unwrap();
    let source = artifact(root.path(), 1, "javascript", TWO_LEVEL.as_bytes(), 0, 0);
    let scoped = |mut row: Value| {
        row["session_id"] = json!("41");
        row
    };
    let store = root.path().join("events.jsonl");
    let bytes = TWO_LEVEL.as_bytes();
    arm(
        &store,
        &[
            (TWO_LEVEL, bytes, utf16(TWO_LEVEL, outer)),
            (TWO_LEVEL, bytes, utf16(TWO_LEVEL, inner)),
        ],
    );
    let events = [
        js_row(TWO_LEVEL, 10, outer, false, Some(10), None, 1, 0, 1),
        scoped(compiled(11, TWO_LEVEL, place(43, 5, 1))),
        scoped(compiled(12, TWO_LEVEL, place(77, 6, 2))),
    ];
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events);
    let omissions = workspace["coverage"]["omissions"].as_array().unwrap();
    let quiet = omissions
        .iter()
        .find(|omission| omission["reason"] == "native-js-dispatch-quiet")
        .unwrap();
    let detail = quiet["detail"].as_str().unwrap();
    assert!(
        detail.ends_with(" document 43 site 1, worker or worklet 77 sites 0 1"),
        "{detail}"
    );
    // Without one sample, the armed text is not told to arm its sites again.
    let workspace = analyze(root.path(), std::slice::from_ref(&source), &events[1..]);
    let missing = workspace["coverage"]["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|omission| omission["reason"] == "sampler-unavailable")
        .unwrap()["detail"]
        .clone();
    assert!(
        missing
            .as_str()
            .unwrap()
            .contains("were armed in this session"),
        "{missing}"
    );
}
