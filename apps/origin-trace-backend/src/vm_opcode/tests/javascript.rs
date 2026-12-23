//! JavaScript workspaces from static handler recovery: owned effects, the
//! bounded walk, fixture interpreters, handler ranges, operand widths and
//! selector proofs.
use super::*;

#[test]
fn owned_effects_bind_exact_sources_and_keep_observed_rows_inferred() {
    for source in [
        include_str!("../../../../../tools/fixtures/vm-workspace-effects/stack.js"),
        include_str!("../../../../../tools/fixtures/vm-workspace-effects/register.js"),
        include_str!("../../../../../tools/fixtures/native-vm-dispatch/stack-reference.js"),
        include_str!("../../../../../tools/fixtures/native-vm-dispatch/register-reference.js"),
    ] {
        let (_, _, document) = analyze(source, &[event(1)]);
        let rows = document["workspaces"][0]["handlers"].as_array().unwrap();
        assert_eq!(rows.len(), 8);
        assert!(
            rows.iter()
                .all(|row| row["effects"][0]["evidence_class"] == "inferred")
        );
        assert_eq!(rows[0]["state"], "observed");
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["evidence_class"], "guest-opcode-isa");
        if workspace["model"] == "stack" {
            assert_eq!(workspace["machine_state"]["stack_observed"], true);
        }
        if let Some(state) = workspace.get("machine_state") {
            assert!(state["register_count"].as_u64().unwrap_or(0) <= 65536);
        }
        assert_schema(&document);
        let (_, _, altered) = analyze(&format!("{source}\n"), &[event(1)]);
        assert!(
            altered["workspaces"][0]["handlers"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["effects"] == json!([]))
        );
        assert_eq!(
            altered["workspaces"][0]["evidence_class"],
            "handler-table-candidate"
        );
        assert!(altered["workspaces"][0].get("machine_state").is_none());
        assert_schema(&altered);
    }
}

#[test]
fn owned_byte_layout_characterizes_verified_snapshot_without_executing_source() {
    let source = include_str!("../../../../../tools/fixtures/vm-workspace-effects/stack.js");
    let (_, _, document) = analyze_with_snapshot(source, &[event(1)], Some(&[1, 7, 8]));
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["coverage"]["characterized_bytes"], 3);
    assert_eq!(workspace["coverage"]["retained_snapshot_bytes"], 3);
    assert_eq!(workspace["coverage"]["complete"], true);
    assert_eq!(
        workspace["samples"][0]["instruction_pointer_units"],
        "unknown"
    );
    assert_schema(&document);
}

#[test]
fn production_walk_retains_unknown_frontier_and_unreachable_bytes() {
    let source = include_str!("../../../../../tools/fixtures/vm-workspace-effects/stack.js");
    for (bytes, reason, characterized) in [
        (vec![1, 7, 255, 8], "unknown-opcode", 2),
        (vec![6, 99, 8], "past-snapshot", 2),
        (vec![1], "truncated-instruction", 0),
    ] {
        let (_, _, document) = analyze_with_snapshot(source, &[event(1)], Some(&bytes));
        let workspace = &document["workspaces"][0];
        assert_eq!(workspace["traversal"]["complete"], false);
        assert_eq!(workspace["traversal"]["frontier"][0]["reason"], reason);
        assert_eq!(workspace["coverage"]["complete"], false);
        assert_eq!(workspace["coverage"]["characterized_bytes"], characterized);
        assert_schema(&document);
    }
    let (_, _, document) = analyze_with_snapshot(source, &[event(1)], Some(&[8, 1, 7]));
    assert_eq!(document["workspaces"][0]["traversal"]["complete"], true);
    assert_eq!(
        document["workspaces"][0]["coverage"]["characterized_bytes"],
        1
    );
    assert_eq!(document["workspaces"][0]["coverage"]["complete"], false);
    assert_schema(&document);
}

#[test]
fn stack_and_register_fixtures_produce_bounded_workspaces() {
    let (_, stack_analysis, stack) = analyze(&fixture("stack-vm.js"), &[event(80)]);
    assert_eq!(stack_analysis["summary"]["likely_vm_count"], 1);
    assert_eq!(stack["summary"]["workspace_count"], 1);
    assert_eq!(stack["workspaces"][0]["model"], "stack");
    assert_eq!(
        stack["workspaces"][0]["handlers"].as_array().unwrap().len(),
        4
    );
    let push = stack["workspaces"][0]["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|handler| handler["opcode"] == 80)
        .expect("push handler");
    assert_eq!(push["state"], "observed");
    assert_eq!(push["sample_count"], 1);
    let start = push["source"]["byte_offset"].as_u64().unwrap() as usize;
    let size = push["source"]["byte_size"].as_u64().unwrap() as usize;
    let cited = &fixture("stack-vm.js")[start..start + size];
    assert!(cited.starts_with("case 80:"));
    assert!(cited.contains("stack.push(program[pc++] - 48)"));
    assert!(!cited.contains("case 81:"));
    assert_eq!(push["operand_width"], 1);
    assert_eq!(
        stack["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["opcode"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [80, 81, 82, 83]
    );
    assert_schema(&stack);

    let (_, register_analysis, register) = analyze(&fixture("register-vm.js"), &[]);
    assert_eq!(register_analysis["summary"]["likely_vm_count"], 1);
    assert_eq!(register["workspaces"][0]["model"], "register");
    assert_eq!(
        register["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| (
                h["opcode"].as_u64().unwrap(),
                h["operand_width"].as_u64().unwrap()
            ))
            .collect::<Vec<_>>(),
        [(16, 2), (17, 2), (18, 1), (19, 0)]
    );
    assert!(
        register["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|handler| handler["state"] == "inferred")
    );
    assert!(
        register["workspaces"][0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "sampler-unavailable")
    );
    assert_schema(&register);
}

#[test]
fn javascript_dispatch_without_a_handler_table_stays_a_candidate() {
    let source = "function run(code, pc, stack, table) {\nwhile (pc < code.length) { const opcode = code[pc++]; table[opcode](stack); stack.push(1); }\n}";
    let (_, analysis, workspace) = analyze(source, &[]);
    let result = &analysis["results"][0];
    assert_eq!(result["runtime"], "javascript");
    assert_eq!(result["tier"], "candidate");
    assert_eq!(result["vm_score"], 75);
    assert_eq!(result["status"], "partial");
    assert_eq!(result["coverage"]["complete"], false);
    assert_eq!(
        result["coverage"]["omissions"],
        json!([{
            "reason": "handler-unavailable",
            "detail": "The dispatch pattern did not yield a static handler table, so this artifact stays a candidate."
        }])
    );
    assert_eq!(analysis["summary"]["candidate_count"], 1);
    assert_eq!(analysis["summary"]["likely_vm_count"], 0);
    assert_eq!(workspace["summary"]["workspace_count"], 1);
    assert!(
        workspace["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        workspace["workspaces"][0]["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|omission| omission["reason"] == "handler-unavailable")
    );
    assert_schema(&workspace);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../../protocol/vm-analysis-v1.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&analysis)
        .expect("handler-less JavaScript analysis");
}

#[test]
fn packed_long_switch_does_not_create_a_workspace() {
    let (_, analysis, workspace) = analyze(&fixture("packed-non-vm.js"), &[]);
    assert_eq!(analysis["summary"]["likely_vm_count"], 0);
    assert_eq!(workspace["summary"]["workspace_count"], 0);
    assert_eq!(workspace["summary"]["empty_reason"], "no-interpreter-found");
    assert_schema(&workspace);
}

#[test]
fn an_empty_document_says_what_it_could_not_read() {
    let (root, _, workspace) = analyze(&fixture("packed-non-vm.js"), &[]);
    let reason = || {
        crate::vm::store(root.path(), &root.path().join("events.jsonl")).unwrap();
        let path = root.path().join("analysis/vm-opcode-workspace-v2.json");
        let document: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(document["workspaces"], json!([]));
        assert_schema(&document);
        assert_ui_accepts(root.path());
        document["summary"]["empty_reason"].clone()
    };
    assert_eq!(reason(), workspace["summary"]["empty_reason"]);

    // A record of the manifest that does not parse may name a script.
    let manifest = root.path().join("manifest.jsonl");
    let whole = fs::read(&manifest).unwrap();
    fs::write(&manifest, [whole.as_slice(), b"{\n"].concat()).unwrap();
    assert_eq!(reason(), "not-analyzed");

    // A script whose bytes are gone was not analyzed either.
    fs::write(&manifest, whole).unwrap();
    for blob in fs::read_dir(root.path().join("blobs")).unwrap() {
        fs::remove_file(blob.unwrap().path()).unwrap();
    }
    assert_eq!(reason(), "not-analyzed");

    fs::write(&manifest, "").unwrap();
    assert_eq!(reason(), "nothing-recorded");
}

#[test]
fn computed_handler_names_stay_unknown() {
    let source = "while(pc<program.length){handlers[key]=function(){};handlers[7]=function(){};handlers[program[pc++]]();}";
    let (handlers, _, unknowns) = static_handlers(source, 0, source.len());
    assert_eq!(handlers.len(), 1);
    assert_eq!(handlers[0]["opcode"], 7);
    assert!(unknowns.iter().any(|unknown| unknown.contains("computed")));
}

#[test]
fn numeric_object_map_entries_are_handler_candidates() {
    let source = "const table={1:function(){},0x2:()=>{}};while(pc<program.length){stack.push(table[program[pc++]]());}";
    let (handlers, model, _) = static_handlers(source, 0, source.len());
    assert_eq!(model, "stack");
    assert_eq!(
        handlers
            .iter()
            .map(|handler| handler["opcode"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(
        handlers
            .iter()
            .all(|handler| handler["handler_index"] == handler["opcode"])
    );
}
#[test]
fn handler_ranges_include_nested_helpers_and_exclude_neighbor_cases() {
    let source = "/*é*/ function setup(){handlers[7]=function(){function helper(){return 5;}stack.push(program[pc++]);};} while(pc<program.length){handlers[program[pc++]]();}";
    let start = source.find("function setup").unwrap();
    let (handlers, _, _) = static_handlers(source, start, source.len());
    assert_eq!(handlers.len(), 1);
    let handler = &handlers[0];
    let offset = handler["source"]["byte_offset"].as_u64().unwrap() as usize;
    let size = handler["source"]["byte_size"].as_u64().unwrap() as usize;
    assert_eq!(
        &source[offset..offset + size],
        "handlers[7]=function(){function helper(){return 5;}stack.push(program[pc++]);}"
    );
    assert_eq!(handler["operand_width"], 1);

    let source = "while(pc<program.length){switch(program[pc++]){case 1: switch(state){case 99: break;} break; case 2: return; default: throw 0;}}";
    let (handlers, _, _) = static_handlers(source, 0, source.len());
    assert_eq!(
        handlers
            .iter()
            .map(|h| h["opcode"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let end = handlers[0]["source"]["byte_offset"].as_u64().unwrap()
        + handlers[0]["source"]["byte_size"].as_u64().unwrap();
    assert_eq!(end as usize, source.find("case 2:").unwrap());
}

#[test]
fn operand_guesses_are_bounded_adjacent_and_explicit_when_unknown() {
    for (body, expected) in [
        ("stack.push(program[pc++]);", 1),
        ("stack.push(program[pc++] | program[pc++] << 8);", 2),
        (
            "return bytes[ip] | bytes[ip+1] << 8 | bytes[ip+2] << 16 | bytes[ip+3] << 24;",
            4,
        ),
        ("return bytes[ip] + bytes[ip+2];", 0),
        ("return bytes[ip++] + bytes[ip++] + bytes[ip++];", 0),
        ("if(state) return bytes[ip++];", 0),
        ("let a=bytes[ip++]; ip+=8; return a+bytes[ip++];", 0),
        ("return stack.pop();", 0),
        ("program[pc++] = 1;", 0),
        ("bytes[ip] += 1;", 0),
        ("++bytes[ip];", 0),
        ("let a=bytes[ip++]; ++ip; return a+bytes[ip++];", 0),
        ("function helper(){return bytes[ip++];} return helper();", 0),
    ] {
        // Operand widths are read only for tables an interpreter loop uses.
        let source = format!(
            "handlers[1]=function(){{{body}}};while(pc<program.length){{handlers[program[pc++]]();}}"
        );
        let (handlers, _, _) = static_handlers(&source, 0, source.len());
        assert_eq!(handlers[0]["operand_width"], expected, "{body}");
        assert!(
            handlers[0]["notes"]
                .as_str()
                .unwrap()
                .contains(if expected == 0 {
                    "unknown"
                } else {
                    "static guess"
                })
        );
    }
}

#[test]
fn position_and_saved_state_selectors_do_not_invent_opcodes() {
    for expression in [
        "program[pc++] ^ pc",
        "program[pc++] + state",
        "decode(program[pc++])",
        "mapping[program[pc++]]",
    ] {
        for dispatch in [
            "switch(selector){case 7:stack.push(1);break;}",
            "handlers[selector]();",
        ] {
            let source =
                format!("handlers[7]=function(){{}}; const selector={expression}; {dispatch}");
            let (handlers, _, unknowns) = classified_handlers(&source, 0, source.len());
            // A literal table that no interpreter-candidate dispatch uses
            // supplies no opcodes, whatever the switch beside it does.
            assert!(handlers.is_empty(), "{source}");
            assert!(
                unknowns
                    .iter()
                    .any(|s| s.contains("no proven fixed opcode mapping"))
            );
        }
    }
    let source = "let opcode=program[pc++]; opcode ^= saved; switch(opcode){case 9:break;}";
    assert!(classified_handlers(source, 0, source.len()).0.is_empty());
    let source = "let pc=0;while(pc<program.length){const opcode=program[pc++];const alias=opcode;switch(alias){case 9:break;}}";
    assert_eq!(
        classified_handlers(source, 0, source.len()).0[0]["opcode"],
        9
    );
}

#[test]
fn computed_objects_and_expression_arrows_do_not_borrow_other_bodies() {
    let source = "const handlers={[key]:()=>{},7(){return program[pc++];},a8:()=>{},9:()=>{const nested={99:()=>{}};}};while(pc<program.length){handlers[program[pc++]]();}";
    let (handlers, _, unknowns) = static_handlers(source, 0, source.len());
    assert_eq!(
        handlers
            .iter()
            .map(|h| h["opcode"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [7, 9]
    );
    assert!(unknowns.iter().any(|s| s.contains("computed")));
    let source =
        "handlers[1]=x=>x,handlers[2]=()=>{};while(pc<program.length){handlers[program[pc++]]();}";
    let (handlers, _, _) = static_handlers(source, 0, source.len());
    assert_eq!(handlers.len(), 1);
    assert_eq!(handlers[0]["opcode"], 2);
    // Without a dispatch that uses the table, it supplies no opcodes.
    let source = "handlers[1]=x=>x,handlers[2]=()=>{};";
    assert!(classified_handlers(source, 0, source.len()).0.is_empty());
}

#[test]
fn every_distinct_opcode_candidate_is_kept() {
    // Producers before 2.21.0 kept the first 1024 and named the rest
    // `handler-limit`.
    let mut source = (0..1500)
        .map(|i| format!("handlers[{i}]=function(){{}};"))
        .collect::<String>();
    source.push_str("while(pc<program.length){handlers[program[pc++]]();}");
    let (handlers, _, _) = static_handlers(&source, 0, source.len());
    assert_eq!(handlers.len(), 1500);
    assert_eq!(handlers.last().unwrap()["opcode"], 1499);
}

/// An interpreter with more cases, unreported opcodes, and observed claims
/// than producers before 2.21.0 kept (1024 handlers, 256 unknowns, 256
/// claims) is kept whole, and the schema and shipped viewer accept it.
#[test]
fn large_javascript_interpreter_keeps_every_handler_unknown_and_claim() {
    let cases = (1000..2100)
        .map(|n| format!("      case {n}:\n        stack.push({n});\n        break;\n"))
        .collect::<String>();
    let stack = fixture("stack-vm.js");
    let source = stack.replacen("      case 83:", &format!("{cases}      case 83:"), 1);
    assert_ne!(source, stack);
    let events = (0..300u32)
        .map(|n| {
            let mut sample = event(5000 + n);
            let mut payload = hex::decode(sample["payload"].as_str().unwrap()).unwrap();
            payload[16..20].copy_from_slice(&(10 + n).to_le_bytes());
            sample["payload"] = json!(hex::encode(payload));
            sample["sequence_number"] = json!((10 + n).to_string());
            sample
        })
        .collect::<Vec<_>>();
    let (root, _, document) = analyze(&source, &events);
    let workspace = &document["workspaces"][0];
    assert_eq!(workspace["handlers"].as_array().unwrap().len(), 1104);
    assert_eq!(workspace["sample_count"], 300);
    let unknowns = workspace["unknowns"].as_array().unwrap();
    for n in [5000, 5299] {
        assert!(
            unknowns
                .iter()
                .any(|row| row.as_str().unwrap().contains(&format!("opcode {n} "))),
            "{unknowns:?}"
        );
    }
    assert!(unknowns.len() >= 300, "{}", unknowns.len());
    assert_eq!(workspace["observed_claims"].as_array().unwrap().len(), 300);
    let omissions = workspace["coverage"]["omissions"].as_array().unwrap();
    assert!(
        !omissions.iter().any(
            |row| ["handler-limit", "unknown-limit", "observed-claim-limit"]
                .contains(&row["reason"].as_str().unwrap())
        ),
        "{omissions:?}"
    );
    assert_schema(&document);
    assert_ui_accepts(root.path());
}

#[test]
fn mutable_and_late_selectors_stay_unknown_and_fallthrough_cites_shared_body() {
    for source in [
        "let opcode=program[pc++]; ++opcode; switch(opcode){case 9:break;}",
        "let opcode=program[pc++]; opcode <<= 1; switch(opcode){case 9:break;}",
        "switch(opcode){case 9:break;} const opcode=program[pc++];",
        "const alias=opcode;const opcode=program[pc++];switch(alias){case 9:break;}",
    ] {
        assert!(
            classified_handlers(source, 0, source.len()).0.is_empty(),
            "{source}"
        );
    }
    let source = "let pc=0;while(pc<program.length){switch(program[pc++]){case 1: case 2: stack.push(program[pc++]);break;default:break;}}";
    let (handlers, _, _) = classified_handlers(source, 0, source.len());
    assert_eq!(handlers.len(), 2);
    for handler in handlers {
        let offset = handler["source"]["byte_offset"].as_u64().unwrap() as usize;
        let size = handler["source"]["byte_size"].as_u64().unwrap() as usize;
        assert!(source[offset..offset + size].contains("stack.push"));
        assert_eq!(handler["operand_width"], 1);
    }
}
