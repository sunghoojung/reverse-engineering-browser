//! Region selection: the analysis unit a requested byte range resolves to,
//! and what a report says about the syntax it skipped.
use super::*;

/// A minified bundle shape: one glue IIFE with thousands of declarations,
/// with one named callable to select inside it.
fn bundle() -> String {
    let mut glue = String::new();
    for i in 0..4200 {
        glue.push_str(&format!("function pad{i}(){{var p{i}=1;return p{i};}}"));
    }
    format!(
        "(function(){{var shared=1;{glue}function target(seed){{var local=seed+shared;return local;}}}})();"
    )
}
#[test]
fn a_whole_bundle_and_one_of_its_callables_are_both_analyzed() {
    let source = bundle();
    let whole = facts(&source);
    assert_eq!(whole["ok"], true);
    assert_eq!(whole["coverage"]["diagnostics"], json!([]));
    assert_eq!(
        whole["coverage"]["analyzed_range"],
        json!({"start":0,"end":source.len()})
    );
    // Every declaration of the glue resolves: 4,200 functions, each with
    // one local, plus `shared`, `target`, `seed` and `local`.
    assert_eq!(whole["bindings"].as_array().unwrap().len(), 2 * 4200 + 4);
    assert_eq!(whole["callables"].as_array().unwrap().len(), 4200 + 2);
    let read = |name: &str| {
        ops(&whole, "read")
            .into_iter()
            .filter(|o| o["detail"]["target"]["name"] == name)
            .map(|o| {
                o["detail"]["target"]["resolution"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(read("shared"), vec!["lexical-only"]);
    assert_eq!(read("p4199"), vec!["lexical-only"]);

    let cursor = source.find("var local").unwrap() as u32;
    let out = region_facts(&source, cursor, cursor);
    assert_eq!(out["ok"], true);
    assert_eq!(out["coverage"]["status"], "partial");
    assert!(
        out["coverage"]["diagnostics"]
            .as_array()
            .unwrap()
            .contains(&json!(SCOPED))
    );
    let analyzed = slice(&source, &out["coverage"]["analyzed_range"]);
    assert_eq!(analyzed, "{var local=seed+shared;return local;}");
    assert!(reasons(&out).contains(&"outside-analyzed-region"));
    let names = out["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"local") && names.contains(&"seed"));
    assert!(!names.iter().any(|name| name.starts_with("pad")));
    let resolutions = |name: &str| {
        ops(&out, "read")
            .iter()
            .filter(|o| o["detail"]["target"]["name"] == name)
            .map(|o| {
                o["detail"]["target"]["resolution"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>()
    };
    // The selected body owns a closed table, so its own names resolve.
    assert_eq!(resolutions("seed"), vec!["lexical-only"]);
    assert_eq!(resolutions("local"), vec!["lexical-only"]);
    // `shared` is declared in the skipped part of the glue scope.
    assert_eq!(resolutions("shared"), vec!["outside-analyzed-region"]);
    // Every emitted region or operation nests with the analysis unit: it is
    // either inside it or one of the enclosing nodes that reaches it. A
    // skipped sibling can never contribute one.
    let bounds = |row: &Value| (row["start"].as_u64().unwrap(), row["end"].as_u64().unwrap());
    let unit = bounds(&out["coverage"]["analyzed_range"]);
    let nested = |row: &Value| {
        let range = bounds(&row["range"]);
        (range.0 >= unit.0 && range.1 <= unit.1) || (range.0 <= unit.0 && range.1 >= unit.1)
    };
    assert!(
        out["operations"]
            .as_array()
            .unwrap()
            .iter()
            .chain(out["regions"].as_array().unwrap())
            .all(nested)
    );
}
/// Dense minified glue at real minifier density, past every bound the
/// analysis used to have on input bytes, syntax nodes and facts.
fn dense_bundle() -> String {
    let mut glue = String::new();
    let mut index = 0usize;
    while glue.len() < 6 * 1024 * 1024 {
        glue.push_str(&format!(
            "function p{index}(a,b){{var c=(a|0)+(b>>>2),d=a?b:c;\
             return c>3?(a+b)*c-d:({{k:a,v:[b,c,a&b]}}).v[(c%3)|0];}}"
        ));
        index += 1;
    }
    format!(
        "(function(){{var shared=1;{glue}\
         function target(seed){{var local=seed+shared;return local;}}}})();"
    )
}

#[test]
fn a_dense_six_megabyte_bundle_is_analyzed_whole() {
    let source = dense_bundle();
    let functions = source.matches("function p").count();
    let whole = facts(&source);
    assert_eq!(whole["ok"], true);
    assert_eq!(whole["coverage"]["diagnostics"], json!([]));
    // Two parameters and two locals per glue function, all resolved.
    assert_eq!(whole["callables"].as_array().unwrap().len(), functions + 2);
    assert_eq!(
        whole["bindings"].as_array().unwrap().len(),
        5 * functions + 4
    );
    assert!(whole["operations"].as_array().unwrap().len() > 16384 * 16);

    let cursor = source.find("var local").unwrap() as u32;
    let out = region_facts(&source, cursor, cursor);
    assert_eq!(out["ok"], true);
    assert_eq!(out["coverage"]["status"], "partial");
    assert_eq!(
        slice(&source, &out["coverage"]["analyzed_range"]),
        "{var local=seed+shared;return local;}"
    );
    let names = out["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"local") && names.contains(&"seed"));
    assert!(!names.iter().any(|name| name.starts_with('p')));
    // The glue's own declarations stay unknown rather than guessed at.
    assert!(reasons(&out).contains(&"outside-analyzed-region"));
}

#[test]
fn a_region_in_a_large_callable_analyzes_that_whole_callable() {
    let source = bundle();
    let cursor = source.find("var shared").unwrap() as u32;
    let out = region_facts(&source, cursor, cursor);
    assert_eq!(out["coverage"]["status"], "partial");
    assert_eq!(out["coverage"]["diagnostics"], json!([SCOPED]));
    assert!(slice(&source, &out["coverage"]["analyzed_range"]).starts_with("{var shared=1;"));
    assert!(out["callables"].as_array().unwrap().len() > 4200);
}
#[test]
fn an_open_declaration_table_never_resolves_or_looks_external() {
    let source = "var outer=1; function target(p){ return p + outer + globalThis; }";
    let cursor = source.find("outer +").unwrap() as u32;
    let out = region_facts(source, cursor, cursor);
    let target = |name: &str| {
        ops(&out, "read")
            .iter()
            .find(|o| o["detail"]["target"]["name"] == name)
            .unwrap()["detail"]["target"]
            .clone()
    };
    assert_eq!(target("p")["kind"], "binding");
    assert_eq!(target("p")["resolution"], "lexical-only");
    assert_eq!(target("outer")["kind"], "unresolved");
    assert_eq!(target("outer")["resolution"], "outside-analyzed-region");
    // An unanalyzed sibling could declare any name, so a miss in an open
    // scope is not reported as an external or implicit global either.
    assert_eq!(
        target("globalThis")["resolution"],
        "outside-analyzed-region"
    );
    assert!(
        out["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["name"] != "outer")
    );
    let frontiers = out["coverage"]["frontiers"].as_array().unwrap().clone();
    let outside = frontiers
        .iter()
        .filter(|f| f["reason"] == "outside-analyzed-region")
        .map(|f| slice(source, &f["range"]))
        .collect::<Vec<_>>();
    // The skipped prefix is one frontier; the selected body reaches the end
    // of the source, so there is no suffix frontier to report.
    assert_eq!(
        outside,
        vec!["var outer=1; function target(p)", "outer", "globalThis"]
    );
    // Unscoped, the same bytes keep the stronger distinction: a closed table
    // resolves `outer` and names the remaining global as external.
    let whole = facts(source);
    let resolution = |out: &Value, name: &str| {
        ops(out, "read")
            .iter()
            .find(|o| o["detail"]["target"]["name"] == name)
            .unwrap()["detail"]["target"]["resolution"]
            .clone()
    };
    assert_eq!(resolution(&whole, "outer"), "lexical-only");
    assert_eq!(resolution(&whole, "globalThis"), "external-or-implicit");
    assert_eq!(
        whole["coverage"]["analyzed_range"],
        json!({"start":0,"end":source.len()})
    );
}
#[test]
fn selecting_one_method_skips_its_siblings_in_the_same_class() {
    // A class body is not a statement or expression position, so callables
    // are gated there too; otherwise an enclosing class would contribute
    // every sibling method's declarations to a selected method's report.
    let source = "class C { chosen(a){ return a; } other(b){ return b; } }";
    let cursor = source.find("return a").unwrap() as u32;
    let out = region_facts(source, cursor, cursor);
    assert_eq!(
        slice(source, &out["coverage"]["analyzed_range"]),
        "{ return a; }"
    );
    assert_eq!(
        out["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["C", "a"]
    );
    let callables = out["callables"].as_array().unwrap();
    assert_eq!(callables.len(), 1);
    assert_eq!(slice(source, &callables[0]["body_range"]), "{ return a; }");
    // Class evaluation stays the frontier it already was.
    assert!(reasons(&out).contains(&"class-initialization-effects"));
}
#[test]
fn a_region_outside_every_callable_analyzes_the_whole_program() {
    let source = "var a=1; a;";
    let out = region_facts(source, 0, 1);
    assert_eq!(out["coverage"]["status"], "complete");
    assert_eq!(out["coverage"]["diagnostics"], json!([]));
    assert_eq!(
        out["coverage"]["analyzed_range"],
        json!({"start":0,"end":source.len()})
    );
    assert_eq!(
        ops(&out, "read")[0]["detail"]["target"]["resolution"],
        "lexical-only"
    );
    assert_eq!(out, facts(source));
}
#[test]
fn every_cursor_offset_keeps_one_consistent_report() {
    // Region selection and the three pruned traversals index the same span
    // maps. Sweeping every admissible cursor over awkward syntax proves they
    // cannot disagree about which nodes a report contains.
    for source in [
        "class C { m(a){ try { return a; } catch (e) { return e; } } }",
        "var a=1; function f(b){ return (c) => { for (var d of [b,c]) a+=d; return a; }; } f(a)(2);",
        "const o={m(){return this.x;},get g(){return 1;}}; async function* h(){ yield o.m(); }",
        "var x; with(obj) { x; } function g(){ eval(''); return x; } g();",
        "let 雪 = () => { const t = `${雪}`; return t?.length; };",
    ] {
        for cursor in 0..=source.len() {
            if !source.is_char_boundary(cursor) {
                continue;
            }
            let out = region_facts(source, cursor as u32, cursor as u32);
            assert_eq!(out["ok"], true, "{source} at {cursor}");
            let unit = &out["coverage"]["analyzed_range"];
            let (start, end) = (
                unit["start"].as_u64().unwrap(),
                unit["end"].as_u64().unwrap(),
            );
            assert!(start <= cursor as u64 && end >= cursor as u64);
            assert!(end <= source.len() as u64);
            assert!(source.is_char_boundary(start as usize));
            assert!(source.is_char_boundary(end as usize));
            if (start, end) != (0, source.len() as u64) {
                assert_ne!(out["coverage"]["status"], "complete");
            }
            // Enclosing structure that reaches the unit keeps its own facts,
            // so a fact range outside the unit is expected. Ownership is
            // what must hold: a region is inside its parent and an
            // operation is inside the region that owns it.
            let regions = out["regions"].as_array().unwrap();
            let bounds =
                |row: &Value| (row["start"].as_u64().unwrap(), row["end"].as_u64().unwrap());
            for (index, region) in regions.iter().enumerate() {
                let range = bounds(&region["range"]);
                match region["parent_id"].as_u64() {
                    None => assert_eq!(range, (0, source.len() as u64)),
                    Some(parent) => {
                        assert!((parent as usize) < index, "{source} at {cursor}");
                        let outer = bounds(&regions[parent as usize]["range"]);
                        assert!(
                            outer.0 <= range.0 && outer.1 >= range.1,
                            "{source} at {cursor}"
                        );
                    }
                }
            }
            for operation in out["operations"].as_array().unwrap() {
                let owner = operation["region_id"].as_u64().unwrap() as usize;
                let outer = bounds(&regions[owner]["range"]);
                let range = bounds(&operation["range"]);
                assert!(
                    outer.0 <= range.0 && outer.1 >= range.1,
                    "{source} at {cursor}"
                );
            }
            // A narrower unit is one real callable body in these facts. Its
            // effect region can still be absent, because a class or an
            // async body is a declared frontier in this profile.
            if (start, end) != (0, source.len() as u64) {
                assert_eq!(
                    out["callables"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|callable| bounds(&callable["body_range"]) == (start, end))
                        .count(),
                    1,
                    "{source} at {cursor}"
                );
            }
        }
    }
}
#[test]
fn a_region_is_admitted_only_as_an_original_byte_range() {
    let source = "let 雪=1; function f(){ return 雪; }";
    for (start, end) in [(6, 2), (0, 99), (5, 6), (4, 5)] {
        let out = region_facts(source, start, end);
        assert_eq!(out["coverage"]["status"], "unavailable");
        assert_eq!(out["ok"], false);
        assert_eq!(
            out["coverage"]["diagnostics"],
            json!(["requested region is not an original byte range"])
        );
    }
    let inside = source.find("return").unwrap() as u32;
    let out = region_facts(source, inside, inside + 6);
    assert_eq!(out["ok"], true);
    assert_eq!(
        slice(source, &out["coverage"]["analyzed_range"]),
        "{ return 雪; }"
    );
}
