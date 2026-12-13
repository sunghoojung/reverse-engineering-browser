//! Lexical facts, effect order, frontiers and refusals of whole programs.
mod regions;

use super::*;
/// Runs on the stack the worker sizes for this source, as `serve` does.
fn run(source: &str, region: Option<Region>) -> Value {
    let request = Request {
        operation: "source_facts".into(),
        source: source.into(),
        region,
    };
    stacker::grow(crate::stack_for(source), || {
        serde_json::to_value(analyze(request)).unwrap()
    })
}
fn facts(source: &str) -> Value {
    run(source, None)
}
fn region_facts(source: &str, start: u32, end: u32) -> Value {
    run(source, Some(Region { start, end }))
}
fn ops(v: &Value, kind: &str) -> Vec<Value> {
    v["operations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["kind"] == kind)
        .cloned()
        .collect()
}
fn slice<'a>(source: &'a str, v: &Value) -> &'a str {
    &source[v["start"].as_u64().unwrap() as usize..v["end"].as_u64().unwrap() as usize]
}
fn reasons(v: &Value) -> Vec<&str> {
    v["coverage"]["frontiers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["reason"].as_str().unwrap())
        .collect()
}
#[test]
fn super_assignment_frontiers_cover_omitted_keys_and_rhs() {
    let source = "const o={m(){super.x=rhs(); super.x++; super[key()]+=rhs();}};";
    let out = facts(source);
    assert!(ops(&out, "call").is_empty());
    assert!(
        ops(&out, "write")
            .iter()
            .all(|op| op["detail"]["target"]["kind"] != "property")
    );
    let frontier_texts = out["coverage"]["frontiers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["reason"] == "super-reference-effects")
        .map(|f| slice(source, &f["range"]))
        .collect::<Vec<_>>();
    assert_eq!(
        frontier_texts,
        vec!["super.x=rhs()", "super.x++", "super[key()]+=rhs()"]
    );
}
#[test]
fn super_calls_are_not_ordinary_method_receivers() {
    let out = facts("const o={m(){super.m();}};");
    assert!(ops(&out, "call").is_empty());
    assert!(reasons(&out).contains(&"super-reference-effects"));
}
#[test]
fn duplicate_declarations_list_every_candidate() {
    let source = format!("{}{}", "var x;".repeat(300), "x;".repeat(300));
    let out = facts(&source);
    let reads = ops(&out, "read");
    assert_eq!(reads.len(), 300);
    assert!(reads.iter().all(|o| {
        o["detail"]["target"]["kind"] == "ambiguous"
            && o["detail"]["target"]["binding_ids"]
                .as_array()
                .unwrap()
                .len()
                == 300
    }));
}
#[test]
fn module_exports_keep_local_callable_facts_without_linking_claims() {
    let out = facts(
        "import input from 'external'; export function f(x){ return x + input; } export default (y) => f(y);",
    );
    assert_eq!(out["ok"], true);
    assert_eq!(out["callables"].as_array().unwrap().len(), 2);
    assert!(
        ops(&out, "read")
            .iter()
            .any(|o| o["detail"]["target"]["name"] == "input"
                && o["detail"]["target"]["kind"] == "binding")
    );
    assert_eq!(ops(&out, "call").len(), 1);
    assert!(reasons(&out).contains(&"module-linking-and-evaluation"));
}
#[test]
fn implicit_arguments_shadows_outer_bindings_but_arrows_inherit() {
    let out = facts(
        "let arguments=1; function f(){ arguments; return () => arguments; } const a=()=>arguments; function g(arguments){ return arguments; }",
    );
    let reads = ops(&out, "read")
        .into_iter()
        .filter(|o| o["detail"]["target"]["name"] == "arguments")
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 4);
    assert_eq!(
        reads[0]["detail"]["target"]["resolution"],
        "implicit-arguments-environment"
    );
    assert_eq!(
        reads[1]["detail"]["target"]["resolution"],
        "implicit-arguments-environment"
    );
    assert_eq!(reads[2]["detail"]["target"]["binding_ids"][0], 0);
    assert_eq!(reads[3]["detail"]["target"]["kind"], "binding");
}
#[test]
fn resolves_hoisting_shadows_and_closures_without_value_claims() {
    let source =
        "let x = 0; function f(a) { x; var y; { let x = 1; x++; } return () => x + y + a; }";
    let out = facts(source);
    assert_eq!(out["ok"], true);
    let xs = out["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["name"] == "x")
        .collect::<Vec<_>>();
    assert_eq!(xs.len(), 2);
    assert_ne!(xs[0]["scope_id"], xs[1]["scope_id"]);
    let reads = ops(&out, "read")
        .into_iter()
        .filter(|o| o["detail"]["target"]["name"] == "x")
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 3);
    assert_eq!(reads[0]["detail"]["target"]["binding_ids"][0], xs[0]["id"]);
    assert_eq!(reads[1]["detail"]["target"]["binding_ids"][0], xs[1]["id"]);
    assert_eq!(reads[2]["detail"]["target"]["binding_ids"][0], xs[0]["id"]);
    assert_eq!(out["callables"].as_array().unwrap().len(), 2);
    assert!(
        ops(&out, "write")
            .iter()
            .all(|o| slice(source, &o["range"]) != "y")
    );
}
#[test]
fn parameters_names_and_forward_var_refs_have_distinct_identities() {
    let source =
        "var a; function f(a) { y; var y = a; return function inner(a) { return inner(a); }; }";
    let out = facts(source);
    let ys = ops(&out, "read")
        .into_iter()
        .find(|o| o["detail"]["target"]["name"] == "y")
        .unwrap();
    assert_eq!(ys["detail"]["target"]["kind"], "binding");
    let bindings = out["bindings"].as_array().unwrap();
    assert_eq!(bindings.iter().filter(|b| b["name"] == "a").count(), 3);
    let call = ops(&out, "call").pop().unwrap();
    assert_eq!(call["detail"]["target"]["kind"], "binding");
    assert_eq!(call["detail"]["call_target"], "unknown");
}
#[test]
fn duplicate_and_dynamic_environments_remain_unresolved() {
    let duplicate = facts("var x; var x; x;");
    let read = ops(&duplicate, "read").pop().unwrap();
    assert_eq!(read["detail"]["target"]["kind"], "ambiguous");
    assert_eq!(
        read["detail"]["target"]["binding_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    for source in [
        "var x; function f(){ eval(''); x; } x;",
        "var x; with(obj) { x; } x;",
    ] {
        let out = facts(source);
        assert!(reasons(&out).contains(&"dynamic-scope"));
        assert!(
            ops(&out, "read")
                .iter()
                .filter(|o| o["detail"]["target"]["name"] == "x")
                .all(|o| o["detail"]["target"]["kind"] == "unresolved")
        );
    }
    let params = facts("let x; function f(a = x) { var x; return x; }");
    assert!(reasons(&params).contains(&"parameter-default-or-destructuring-effects"));
    assert!(
        ops(&params, "read")
            .iter()
            .filter(|o| o["detail"]["target"]["name"] == "x")
            .all(|o| o["detail"]["target"]["resolution"] == "unsupported-environment")
    );
    let block = facts("if (flag) { function f() {} } f();");
    assert!(reasons(&block).contains(&"unsupported-binding-environment"));
}
#[test]
fn property_assignment_and_postfix_preserve_reference_value_order() {
    let source = "let i = 0; obj[key()] += rhs(); array[i++]; ++i;";
    let out = facts(source);
    let operations = out["operations"].as_array().unwrap();
    let index = |kind: &str, text: &str| {
        operations
            .iter()
            .position(|o| o["kind"] == kind && slice(source, &o["range"]) == text)
            .unwrap()
    };
    assert!(index("read", "obj") < index("call", "key()"));
    assert!(index("call", "key()") < index("read", "obj[key()]"));
    assert!(index("read", "obj[key()]") < index("call", "rhs()"));
    assert!(index("call", "rhs()") < index("write", "obj[key()]"));
    let updates = ops(&out, "write")
        .into_iter()
        .filter(|o| o["detail"]["value"]["kind"] == "update")
        .collect::<Vec<_>>();
    assert_eq!(updates[0]["detail"]["value"]["expression_result"], "old");
    assert_eq!(updates[1]["detail"]["value"]["expression_result"], "new");
    assert!(reasons(&out).contains(&"property-read-getter-proxy-or-throw"));
}
#[test]
fn eager_arguments_are_distinct_from_conditional_regions_and_receivers() {
    let source = "function f(a,b){return a && b;} f(false, mark()); false && mark(); obj.m(); (0,obj.m)(); (obj.m)();";
    let out = facts(source);
    let calls = ops(&out, "call");
    let marks = calls
        .iter()
        .filter(|o| slice(source, &o["range"]) == "mark()")
        .collect::<Vec<_>>();
    assert_eq!(marks.len(), 2);
    let region_kind = |op: &Value| {
        out["regions"][op["region_id"].as_u64().unwrap() as usize]["kind"]
            .as_str()
            .unwrap()
    };
    assert_eq!(region_kind(marks[0]), "eager-argument");
    assert_eq!(region_kind(marks[1]), "short-circuit-right");
    let receiver = |text: &str| {
        calls
            .iter()
            .find(|o| slice(source, &o["range"]) == text)
            .unwrap()["detail"]["receiver"]["kind"]
            .as_str()
            .unwrap()
    };
    assert_eq!(receiver("obj.m()"), "method");
    assert_eq!(receiver("(0,obj.m)()"), "detached");
    assert_eq!(receiver("(obj.m)()"), "method");
}
#[test]
fn logical_assignment_write_is_conditional_and_for_update_repeats() {
    let out = facts("let x; x &&= rhs(); for (let i=0; i<3; i++) { x=i; continue; }");
    let writes = ops(&out, "write");
    let assignment = writes
        .iter()
        .find(|o| o["detail"]["value"]["operator"] == "&&=")
        .unwrap();
    assert_eq!(
        out["regions"][assignment["region_id"].as_u64().unwrap() as usize]["kind"],
        "short-circuit-right"
    );
    for kind in ["repeated-test", "repeated-body", "repeated-update"] {
        assert!(
            out["regions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["kind"] == kind)
        );
    }
    assert!(reasons(&out).contains(&"abrupt-completion-no-cfg"));
}
#[test]
fn unsupported_constructs_are_frontiers_not_eager_facts() {
    let out = facts(
        "let x; obj?.[side()]?.(arg()); try { x=1; } finally { x=2; } async function f(){await g();} function* h(){yield 1;} const a = tag`raw`; for (x of xs) run(x);",
    );
    for reason in [
        "optional-chain-effects",
        "try-catch-finally-effects",
        "async-or-generator-execution",
        "tagged-template-call-effects",
        "enumeration-or-iterator-effects",
    ] {
        assert!(reasons(&out).contains(&reason), "{reason}");
    }
    assert!(ops(&out, "call").is_empty());
    assert_eq!(out["coverage"]["status"], "partial");
}
#[test]
fn comments_regex_and_template_text_are_inert_with_utf8_ranges() {
    let source = "// function fake(){eval('x')}\nconst 雪='😀'; const regex=/call\\(vm\\)/; const value=`eval('fake') ${雪}`; function 真(参){ return 参; }";
    let out = facts(source);
    assert_eq!(out["ok"], true);
    assert_eq!(out["callables"].as_array().unwrap().len(), 1);
    assert!(ops(&out, "call").is_empty());
    for key in ["scopes", "bindings", "callables", "regions", "operations"] {
        for fact in out[key].as_array().unwrap() {
            let r = &fact["range"];
            let start = r["start"].as_u64().unwrap() as usize;
            let end = r["end"].as_u64().unwrap() as usize;
            assert!(
                start <= end
                    && end <= source.len()
                    && source.is_char_boundary(start)
                    && source.is_char_boundary(end)
            );
        }
    }
    assert_eq!(
        ops(&out, "read")
            .iter()
            .filter(|o| o["detail"]["target"]["name"] == "雪")
            .count(),
        1
    );
}
#[test]
fn only_malformed_syntax_is_refused_and_reports_are_deterministic() {
    assert_eq!(facts("let = ;")["coverage"]["status"], "unavailable");
    assert_eq!(facts(&format!("{}0", "!".repeat(20_000)))["ok"], true);
    let statements = facts(&"0;".repeat(200_000));
    assert_eq!(statements["coverage"]["status"], "complete");
    assert_eq!(statements["operations"].as_array().unwrap().len(), 200_000);
    // Every frontier is reported, however many there are.
    let source = "let x=0; x++;".repeat(1500);
    let out = facts(&source);
    assert_eq!(ops(&out, "write").len(), 1500 * 2);
    assert!(out["coverage"]["frontiers"].as_array().unwrap().len() >= 1500);
    let small = "let a=1; function f(x){return x+a;} f(a);";
    assert_eq!(facts(small), facts(small));
    // Nested sequence expressions used to be refused for parser memory.
    // They are parsed on a stack sized from their nesting.
    let mut nested = "(a,".repeat(196_608);
    nested.push('a');
    nested.push_str(&")".repeat(196_608));
    nested.push(';');
    let deep = facts(&nested);
    assert_eq!(deep["ok"], true);
    assert_eq!(ops(&deep, "read").len(), 196_608 + 1);
}
#[test]
fn rejected_source_facts_do_not_desynchronize_the_worker() {
    let requests = [
        json!({"operation":"source_facts","source":"let x=;"}),
        json!({"operation":"source_facts","source":"let 雪=1; 雪++;"}),
        json!({"source":"const n=1+2;"}),
    ];
    let input = requests
        .into_iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
    let mut output = Vec::new();
    crate::serve(&mut std::io::Cursor::new(input), &mut output).unwrap();
    let rows = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["ok"], false);
    assert_eq!(rows[1]["ok"], true);
    assert_eq!(rows[2]["ok"], true);
    assert_eq!(rows[2]["schema"], "reb-deobfuscator-worker-v1");
}
