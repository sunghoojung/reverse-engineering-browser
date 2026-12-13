//! The opcode-claim gate: classification never changes tier or score, and
//! opcode handlers come only from classified interpreter-candidate sites.
use super::*;
use crate::vm_opcode::gate::GATE_DISABLED;

fn tier_and_score(bytes: &[u8], kind: &str, gate: bool) -> (Value, Value) {
    GATE_DISABLED.with(|disabled| disabled.set(!gate));
    let (_, analysis, _) = analyze_artifact(bytes, kind, &[]);
    GATE_DISABLED.with(|disabled| disabled.set(false));
    let result = &analysis["results"][0];
    (result["tier"].clone(), result["vm_score"].clone())
}

/// Differential invariant: on every owned input, tier and score with the
/// opcode-claim gate equal those of the unchanged base recovery path,
/// which is the same pipeline with the gate off. Two analyses of each of
/// 90-odd inputs ran over a minute as one unoptimized test, the longest in
/// the suite, so the inputs are split by index into shards the test runner
/// runs at once. The shards together cover every input.
fn classification_never_changes_tier_or_score_in_shard(shard: usize) {
    let inputs = vm::review_inputs::differential_inputs();
    assert!(inputs.len() >= 90, "{} differential inputs", inputs.len());
    let mut differences = Vec::new();
    for (name, bytes, kind) in inputs.iter().skip(shard).step_by(CLASSIFICATION_SHARDS) {
        let gated = tier_and_score(bytes, kind, true);
        let base = tier_and_score(bytes, kind, false);
        if gated != base {
            differences.push(format!("{name}: gated {gated:?}, base {base:?}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

const CLASSIFICATION_SHARDS: usize = 8;

macro_rules! classification_shards {
    ($($name:ident = $shard:literal),+ $(,)?) => {
        $(
            #[test]
            fn $name() {
                classification_never_changes_tier_or_score_in_shard($shard);
            }
        )+

        #[test]
        fn classification_shards_cover_every_input() {
            assert_eq!(vec![$($shard),+], (0..CLASSIFICATION_SHARDS).collect::<Vec<usize>>());
        }
    };
}

classification_shards! {
    classification_never_changes_tier_or_score_on_any_owned_input_0 = 0,
    classification_never_changes_tier_or_score_on_any_owned_input_1 = 1,
    classification_never_changes_tier_or_score_on_any_owned_input_2 = 2,
    classification_never_changes_tier_or_score_on_any_owned_input_3 = 3,
    classification_never_changes_tier_or_score_on_any_owned_input_4 = 4,
    classification_never_changes_tier_or_score_on_any_owned_input_5 = 5,
    classification_never_changes_tier_or_score_on_any_owned_input_6 = 6,
    classification_never_changes_tier_or_score_on_any_owned_input_7 = 7,
}

fn first_site(classification: &Value, instruction: &str) -> Value {
    classification["sites"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|site| site["instruction"] == instruction)
        .cloned()
        .unwrap()
}

/// Third review: a frame slot whose advancing write follows thousands of
/// constant writes is still found, never cut by a silent prefix.
#[test]
fn slot_advance_has_no_silent_prefix_cut() {
    let bytes = vm::review_inputs::slot_writes(4096);
    let (_, analysis, _) = analyze_artifact(&bytes, "wasm", &[]);
    let classification = &analysis["results"][0]["frontend"]["dispatch_classification"];
    let site = first_site(classification, "br_table");
    let limited = classification["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|omission| omission["reason"] == "classification-trace-limit");
    assert!(
        site["role"] == "interpreter-candidate"
            || (site["selector_source"] == "unknown" && limited),
        "{site}"
    );
}

/// Function-array tables, rotated loops, aliases, fetch helpers and
/// threaded handlers claim exactly their statically bound handlers; each
/// look-alike claims none. The canonical fixtures also keep likely-vm.
#[test]
fn static_shapes_claim_only_their_bound_handlers() {
    let claims = |source: &[u8]| {
        let (_, analysis, document) =
            analyze_artifact_with_snapshot(source, "javascript", &[], None);
        let opcodes = document["workspaces"]
            .as_array()
            .unwrap()
            .first()
            .map_or_else(Vec::new, |_| handler_opcodes(&document));
        (analysis["results"][0]["tier"].clone(), opcodes)
    };
    for (name, source, expected) in vm::review_inputs::STATIC_SHAPES {
        assert_eq!(claims(source.as_bytes()).1, *expected, "{name}");
    }
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/dispatch-shapes");
    for (fixture, expected) in [
        ("handler-array-interpreter.js", vec![0, 1, 2]),
        ("rotated-loop.js", vec![1, 2, 3]),
        ("threaded-interpreter.js", vec![0, 1, 2]),
    ] {
        let (tier, opcodes) = claims(&fs::read(root.join(fixture)).unwrap());
        assert_eq!((tier, opcodes), (json!("likely-vm"), expected), "{fixture}");
    }
}

/// Third review: tables bind by declaring scope. A nested `ops` that an
/// inner cursor loop dispatches does not tie the outer `ops` handlers.
#[test]
fn handler_tables_bind_to_their_declaring_scope() {
    for (name, source) in [
        ("shadowed", vm::review_inputs::SHADOWED_TABLE_VM),
        ("control", vm::review_inputs::SHADOW_CONTROL_VM),
    ] {
        let (_, analysis, document) = analyze(source, &[]);
        assert_eq!(analysis["results"][0]["tier"], "likely-vm", "{name}");
        assert_eq!(handler_opcodes(&document), vec![1, 2, 3], "{name}");
    }
}

/// Third review: strong sites are classified before trivial noise, in a
/// JavaScript region and across Wasm functions.
#[test]
fn trivial_noise_never_starves_the_interpreter() {
    let (_, analysis, document) = analyze(&vm::review_inputs::starve(4200, 5000), &[]);
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    assert_eq!(handler_opcodes(&document), [0, 1, 2]);
    let bytes = vm::review_inputs::wasm_starve(4200, 5000);
    let (_, analysis, _) = analyze_artifact(&bytes, "wasm", &[]);
    let classification = &analysis["results"][0]["frontend"]["dispatch_classification"];
    assert_eq!(classification["role_counts"]["interpreter-candidate"], 1);
}

/// Third review: a handler table no indexed call dispatches is withheld
/// as unclassified, not as "not a cursor-advancing loop". A temporary
/// written twice is not an alias of the table read.
#[test]
fn a_table_without_a_dispatch_site_is_withheld_as_unclassified() {
    let source = "function run(code,stack){var pc=0;var handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()}};while(pc<code.length){var fn=handlers[code[pc++]];fn=fn||handlers[1];fn(stack);}return stack;}";
    let start = source.find('{').unwrap() + 1;
    let (handlers, _, unknowns) = classified_handlers(source, start, source.len() - 1);
    assert!(handlers.is_empty());
    assert!(
        !unknowns
            .iter()
            .any(|s| s.contains("not a cursor-advancing loop")),
        "{unknowns:?}"
    );
    assert!(
        unknowns
            .iter()
            .any(|s| s.contains("no structural classification")),
        "{unknowns:?}"
    );
}

/// Second review, blockers: tier and score are the unchanged base
/// recovery's. A table dispatched in a nested function keeps base's
/// likely-vm, and a loop dispatch beside a router stays a candidate.
#[test]
fn nested_and_loop_body_dispatch_keep_base_tiers() {
    let (_, analysis, _) = analyze(vm::review_inputs::NESTED_TABLE_VM, &[]);
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    assert_eq!(analysis["results"][0]["vm_score"], 65);
    let (_, analysis, _) = analyze(vm::review_inputs::LOOP_BODY_ROUTER_VM, &[]);
    assert_eq!(analysis["results"][0]["tier"], "candidate");
    assert_eq!(analysis["results"][0]["vm_score"], 80);
}

fn handler_opcodes(document: &Value) -> Vec<u64> {
    document["workspaces"][0]["handlers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|handler| handler["opcode"].as_u64())
        .collect()
}

/// Regular-expression literals, template substitutions and lone carriage
/// returns are lexed, not read as quotes or comments that blank code: the
/// region tree, case labels and function-array positions survive them.
#[test]
fn literals_and_line_ends_keep_handlers_and_array_positions() {
    const SWITCH: &str = "while(pc<code.length){switch(code[pc++]){case 1:stack.push(code[pc++]);break;case 2:stack.pop();break;case 3:return stack;}}}";
    for (name, prefix) in [
        ("regex quote", "var quote=/'/g;"),
        ("substitution", "var label=`${'`'}`;"),
        ("carriage return", "// fetch\r"),
    ] {
        let source = format!("function vm(code,stack){{var pc=0;{prefix}{SWITCH}\n");
        let (_, analysis, document) = analyze_artifact(source.as_bytes(), "javascript", &[]);
        assert_eq!(analysis["results"][0]["tier"], "likely-vm", "{name}");
        assert_eq!(handler_opcodes(&document), [1, 2, 3], "{name}");
    }
    let source = "function vm(code,s){var pc=0,ops=[function(){s.push(code[pc++])},()=>s.push(/[\\]]/.test(code)),function(){pc=code.length}];while(pc<code.length){ops[code[pc++]]();}return s;}\n";
    let (_, _, document) = analyze_artifact(source.as_bytes(), "javascript", &[]);
    assert_eq!(handler_opcodes(&document), [0, 1, 2]);
}

/// Second review: the gate reads the full classification, not the 256
/// listed sites, and an interpreter region is never starved of budget
/// by larger noise regions.
#[test]
fn listing_and_budget_never_starve_the_interpreter() {
    for name in ["s2_listing", "s1b_budget"] {
        let (_, analysis, document) = analyze(&vm::review_inputs::javascript_named(name), &[]);
        assert_eq!(analysis["results"][0]["tier"], "likely-vm", "{name}");
        assert_eq!(handler_opcodes(&document), [1, 2, 3], "{name}");
        assert!(
            !document["workspaces"][0]["unknowns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|unknown| unknown
                    .as_str()
                    .unwrap()
                    .contains("not a cursor-advancing loop")),
            "{name}"
        );
    }
}

/// Review regression: classification never changes a tier. Where the gate
/// withholds recovered handlers, the tier stays and a distinct omission
/// names the withholding; demotion still follows genuine recovery only.
#[test]
fn classification_never_changes_tier_and_names_withheld_handlers() {
    let statement_do = "function run(code, stack){var pc=0; do switch(code[pc++]){case 1: stack.push(code[pc++]); break; case 2: stack.pop(); break; case 3: return stack;} while(pc<code.length);}";
    let (_, analysis, document) = analyze(statement_do, &[]);
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    assert_eq!(
        document["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // A write to the bound index in the loop is a cursor signal, including
    // a helper-computed next position. Classification remains structural.
    let helper_step = "function run(code, stack){var pc=0; while(pc<code.length){switch(code[pc]){case 1: stack.push(code[pc+1]); break; case 2: stack.pop(); break; case 3: return stack;} pc=next(code,pc);}}";
    let (_, analysis, document) = analyze(helper_step, &[]);
    let result = &analysis["results"][0];
    let workspace = &document["workspaces"][0];
    assert_eq!(result["tier"], "likely-vm", "{}", result["coverage"]);
    assert_eq!(workspace["handlers"].as_array().unwrap().len(), 3);
    assert!(
        !workspace["coverage"]["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["reason"] == "handler-withheld")
    );
    assert_schema(&document);
}

/// Review regression: opcode handlers come only from a table or switch
/// tied to a classified interpreter-candidate site. A `.call` dispatch, a
/// temporary, a nested function or no dispatch at all yields none.
#[test]
fn opcode_handlers_require_a_classified_interpreter_table_or_switch() {
    for source in [
        "function route(k,code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()},3:function(){}};while(pc<code.length){stack.push(code[pc++]);}switch(k){case 9:break;}return handlers[k].call(null,stack);}",
        "function route(k,x,stack){const handlers={1:function(){stack.push(x)},2:function(){stack.pop()},3:function(){stack.length=0}};for(const v of x){switch(v.kind){case 1:log(v);break;}}return handlers[k].call(null,x);}",
        "function route(k,x,stack){const handlers={1:function(){stack.push(x)},2:function(){stack.pop()},3:function(){stack.length=0}};for(const v of x){log(v);}return handlers[k](x);}",
        "function run(code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()}};while(pc<code.length){let h=handlers[code[pc++]];h=h||handlers[1];h(stack);}}",
        "function run(code,stack){let pc=0;handlers[1]=function(){stack.push(code[pc++])};handlers[2]=function(){stack.pop()};while(pc<code.length){stack.push(code[pc++]);}}",
    ] {
        let start = source.find('{').unwrap() + 1;
        let end = source.rfind('}').unwrap();
        let (handlers, _, _) = classified_handlers(source, start, end);
        assert_eq!(handlers, Vec::<Value>::new(), "{source}");
    }
    let (_, analysis, document) = analyze(
        "function route(k,code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()},3:function(){}};while(pc<code.length){stack.push(code[pc++]);}switch(k){case 9:break;}return handlers[k].call(null,stack);}",
        &[],
    );
    assert_eq!(
        analysis["results"][0]["frontend"]["dispatch_classification"]["role_counts"]["interpreter-candidate"],
        0
    );
    if let Some(workspace) = document["workspaces"].as_array().unwrap().first() {
        assert_eq!(workspace["handlers"], json!([]));
    }
    // A nested dispatch or a temporary bound once to the indexed read
    // resolves the same statically bound table.
    for (source, expected) in [
        (
            "function run(code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()}};while(pc<code.length){const h=handlers[code[pc++]];h(stack);}}",
            2,
        ),
        (
            "function run(code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()}};while(pc<code.length){handlers[code[pc++]](stack);}}",
            2,
        ),
        (
            "function run(code,stack){let pc=0;const handlers={1:function(){stack.push(code[pc++])},2:function(){stack.pop()}};function inner(){while(pc<code.length){handlers[code[pc++]](stack);}}return inner;}",
            2,
        ),
    ] {
        let start = source.find('{').unwrap() + 1;
        let (handlers, _, _) = classified_handlers(source, start, source.len() - 1);
        assert_eq!(handlers.len(), expected, "{source}");
    }
}

/// Review regression: per-region truncation must rank interpreter
/// candidates first and count every classified site.
#[test]
fn many_ordinary_calls_never_hide_an_interpreter_switch() {
    let calls = (0..300).map(|i| format!("t[n{i}](x);")).collect::<String>();
    let source = format!(
        "function run(code, stack, t, x){{var pc=0; {calls} while(pc<code.length){{switch(code[pc++]){{case 1: stack.push(code[pc++]); break; case 2: stack.pop(); break; case 3: return stack;}}}}}}"
    );
    let (_, analysis, document) = analyze(&source, &[]);
    let classification = &analysis["results"][0]["frontend"]["dispatch_classification"];
    assert_eq!(classification["site_count"], 301);
    // Producers before 1.13.0 listed 256 of them.
    assert_eq!(classification["sites"].as_array().unwrap().len(), 301);
    assert_eq!(classification["omitted_site_count"], 0);
    assert_eq!(classification["role_counts"]["interpreter-candidate"], 1);
    assert!(
        classification["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|site| site["instruction"] == "switch" && site["role"] == "interpreter-candidate")
    );
    assert_eq!(analysis["results"][0]["tier"], "likely-vm");
    assert_eq!(
        document["workspaces"][0]["handlers"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

/// Case values become opcode handlers only at a cursor-loop interpreter
/// candidate. A one-shot fetch and a router on an argument claim none.
#[test]
fn loopless_and_router_dispatch_claim_no_opcode_handlers() {
    let source = "let pc=0;switch(program[pc++]){case 1: stack.push(1); break; case 2: break;}";
    let (handlers, _, unknowns) = classified_handlers(source, 0, source.len());
    assert!(handlers.is_empty());
    assert!(
        unknowns
            .iter()
            .any(|s| s.contains("not a cursor-advancing loop"))
    );
    // Recovery itself finds nothing for a switch on an argument; the
    // classification names it a router.
    let source = "function route(k,x){switch(k){case 1: return a(x); case 2: return b(x); case 3: return c(x);}}";
    let start = source.find('{').unwrap() + 1;
    let (handlers, _, _) = classified_handlers(source, start, source.len() - 1);
    assert!(handlers.is_empty());
    assert_eq!(
        vm::javascript_classification(source)["role_counts"]["multiplexer"],
        1
    );
    let source = "let pc=0;while(pc<program.length){switch(program[pc++]){case 1: stack.push(1); break; case 2: break;}}";
    assert_eq!(classified_handlers(source, 0, source.len()).0.len(), 2);
}
