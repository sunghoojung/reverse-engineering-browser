//! Which JavaScript if ladders are interpreter candidates, and which switches
//! are armed, checked through the analyzer a researcher runs, on
//! repository-owned sources. A ladder or switch that may be ordinary code over
//! a buffer must not reach the arming export: an armed site records the value
//! it selects on every pass.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const ARMS: &str = "if (o === 1) out.a++; else if (o === 2) out.b++; else if (o === 3) out.c++;";
const WALKS: Option<&str> = Some("js-dispatch-ladder-walks-in-order");
const SCANS: Option<&str> = Some("js-dispatch-ladder-scans-ahead");

/// Ordinary loops over data, each with the reason it is left out.
fn ordinary() -> Vec<(String, Option<&'static str>)> {
    let walk = |head: &str, tail: &str| format!("function f(d, out, s) {{ {head} {ARMS} {tail} }}");
    vec![
        (walk("for (let i = 0; i < d.length; i++) { const o = d[i];", "}"), WALKS),
        (walk("for (let i = 0; i < d.length; i += 2) { const o = d[i];", "}"), WALKS),
        (walk("let i = 0; while (i < d.length) { const o = d[i++];", "}"), WALKS),
        (walk("let i = 0; while (i < d.length) { const o = d[i];", "i += 1; }"), WALKS),
        (walk("let i = 0; do { const o = d[i];", "i = i + 1; } while (i < d.length);"), WALKS),
        (walk("while (s.i < d.length) { const o = d[s.i];", "s.i++; }"), WALKS),
        (walk("let i = 0; const next = () => d[i++]; while (i < d.length) { const o = next();", "}"), WALKS),
        // A position that never advances in the step was never a candidate.
        ("function f(d, out) { let i = 0; function step() { const o = d[i]; if (o === 1) out.a++; else if (o === 2) out.b++; else if (o === 3) out.c++; } for (; i < d.length; i++) step(); }".into(), None),
        // Each branch repeats the loop's only step.
        ("function f(d, out) { let i = 0; while (i < d.length) { const o = d[i]; if (o === 1) { out.a++; i++; } else if (o === 2) { out.b++; i++; } else if (o === 3) { out.c++; i++; } else i++; } }".into(), WALKS),
        // A CSV reader skips the second quote of a pair by looking ahead.
        ("function f(d) { let t = ''; for (let i = 0; i < d.length; i++) { const c = d[i]; if (c === 34) { if (d[i + 1] === 34) { t += '\"'; i++; } } else if (c === 44) t += ';'; else if (c === 10) t += '|'; } return t; }".into(), SCANS),
        // A tokenizer that reads a number in an inner loop.
        ("function f(d, out) { for (let i = 0; i < d.length;) { const c = d[i++]; if (c === 43) out.push(1); else if (c === 45) out.push(2); else if (c === 42) out.push(3); else { let n = c; while (i < d.length && d[i] >= 48) n = n * 10 + d[i++]; out.push(n); } } }".into(), SCANS),
        // The same with the character test behind a call.
        ("function f(d, out) { let i = 0; while (i < d.length) { const c = d[i]; if (c === 40) i++; else if (c === 41) i++; else if (c === 34) { i++; while (part(d[i])) out.push(d[i++]); } else i++; } }".into(), SCANS),
        // A state counter in a member is no read of a buffer.
        (walk("while (s.n < 9) { const o = s.n; s.n++;", "}"), Some("js-dispatch-ladder-position-unknown")),
    ]
}

/// Ladders that interpret, one for each way the position can move.
fn interpreters() -> [&'static str; 10] {
    [
        // Operand read in an arm.
        "function f(c) { let a = 0; for (let p = 0; p < c.length;) { const o = c[p++]; if (o === 1) a += c[p++]; else if (o === 2) a--; else if (o === 3) a++; } return a; }",
        // Offset operand, then a fixed step in the same arm.
        "function f(c) { let p = 0, a = 0; while (p < c.length) { const o = c[p]; if (o === 1) { a += c[p + 1]; p += 2; } else if (o === 2) a--; else if (o === 3) a++; p++; } return a; }",
        // An arm passes over an operand it does not use.
        "function f(c) { let p = 0, a = 0; while (p < c.length) { const o = c[p++]; if (o === 1) p += 1; else if (o === 2) a--; else if (o === 3) a++; } return a; }",
        // A jump in an arm of a counting loop.
        "function f(c) { let a = 0; for (let p = 0; p < c.length; p++) { const o = c[p]; if (o === 1) a++; else if (o === 2) a--; else if (o === 3) p = 0; } return a; }",
        // Minified, with a sentinel in the loop's own test.
        "function r(c){for(var p=0,a=0,o;c[p]!==0;){o=c[p++];if(o===1)a+=c[p++];else if(o===2)a--;else if(o===3)p=c[p]}return a}",
        // A jump through a helper.
        "function f(c) { let p = 0, a = 0; function jump(t) { p = t; } while (p < c.length) { const o = c[p]; p += 1; if (o === 1) a++; else if (o === 2) a--; else if (o === 3) jump(a); } return a; }",
        // Fetch and operands through a helper.
        "function f(c) { let p = 0, a = 0; function next() { return c[p++]; } while (p < c.length) { const o = next(); if (o === 1) a += next(); else if (o === 2) a--; else if (o === 3) a++; } return a; }",
        // The ladder inside a step function the loop calls.
        "function f(c) { let p = 0, a = 0; function step() { const o = c[p++]; if (o === 1) a += c[p++]; else if (o === 2) a--; else if (o === 3) p = 0; } while (p < c.length) step(); return a; }",
        // Operands read and jumps made only by methods the arms call.
        "class V { run() { while (this.pc < this.code.length) { const o = this.code[this.pc++]; if (o === 1) this.push(); else if (o === 2) this.add(); else if (o === 3) this.add(); } } push() { this.stack.push(this.code[this.pc++]); } add() { this.sum++; } }",
        "class V { run() { while (this.pc < this.code.length) { const o = this.code[this.pc++]; if (o === 1) this.jump(); else if (o === 2) this.add(); else if (o === 3) this.add(); } } jump() { this.pc = this.stack.pop(); } add() { this.sum++; } }",
    ]
}

fn analyze(root: &Path, sources: &[String]) -> (Value, Value) {
    fs::create_dir(root.join("blobs")).unwrap();
    let mut manifest = String::new();
    for (index, source) in sources.iter().enumerate() {
        let hash = hex::encode(Sha256::digest(source));
        fs::write(root.join(format!("blobs/{hash}.bin")), source).unwrap();
        let row = json!({"protocol_version":1,"artifact_id":(index + 1).to_string(),"session_id":"2",
            "navigation_id":"3","frame_id":"4","parent_artifact_id":"0","creator_event_id":"0",
            "execution_context_id":"1","capture_origin":"network_response","kind":"javascript",
            "mime_type":"text/javascript","url":format!("fixture://owned/{index}.js"),
            "byte_size":source.len(),"sha256":hash,"sensitive":false,
            "content_path":format!("blobs/{hash}.bin")});
        manifest.push_str(&format!("{row}\n"));
    }
    fs::write(root.join("manifest.jsonl"), manifest).unwrap();
    fs::write(root.join("events.jsonl"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_origin-trace-vm"))
        .arg("--artifacts")
        .arg(root)
        .arg("--events")
        .arg(root.join("events.jsonl"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let read = |name: &str| {
        serde_json::from_slice(&fs::read(root.join("analysis").join(name)).unwrap()).unwrap()
    };
    (
        read("vm-analysis-v1.json"),
        read("vm-opcode-workspace-v2.json"),
    )
}

/// The one if ladder of each artifact, in artifact order.
fn ladders(analysis: &Value, count: usize) -> Vec<Value> {
    let validator = jsonschema::validator_for(
        &serde_json::from_str(include_str!(
            "../../../protocol/vm-dispatch-classification-v1.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let results = analysis["results"].as_array().unwrap();
    (1..=count)
        .map(|artifact| {
            let classification = results
                .iter()
                .map(|result| &result["frontend"]["dispatch_classification"])
                .find(|c| c["sites"][0]["artifact_id"].as_str() == Some(&artifact.to_string()))
                .unwrap_or_else(|| panic!("artifact {artifact} has no classification"));
            assert!(validator.is_valid(classification), "{classification}");
            let found = classification["sites"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|site| site["instruction"] == "if ladder")
                .collect::<Vec<_>>();
            assert_eq!(found.len(), 1, "artifact {artifact}");
            found[0].clone()
        })
        .collect()
}

#[test]
fn a_ladder_is_a_candidate_only_when_its_position_moves_like_a_program_counter() {
    let ordinary = ordinary();
    let interpreters = interpreters();
    let sources = ordinary
        .iter()
        .map(|(source, _)| source.clone())
        .chain(interpreters.iter().map(|source| source.to_string()))
        .collect::<Vec<_>>();
    let root = tempfile::tempdir().unwrap();
    let (analysis, _) = analyze(root.path(), &sources);
    let sites = ladders(&analysis, sources.len());
    for ((source, reason), site) in ordinary.iter().zip(&sites) {
        assert_ne!(site["role"], "interpreter-candidate", "{source}");
        assert_eq!(
            site["selector"]["ladder_left_out"].as_str(),
            *reason,
            "{source}"
        );
    }
    for (source, site) in interpreters.iter().zip(&sites[ordinary.len()..]) {
        assert_eq!(site["role"], "interpreter-candidate", "{source}\n{site}");
        assert_eq!(site["selector"].get("ladder_left_out"), None, "{source}");
    }
}

/// The shipped viewer's own validator, which refuses a role or a reason it
/// does not know.
fn viewer_accepts(analysis: &Value, workspace: &Value) {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("../research-ui");
    let index = fs::read_to_string(ui.join("index.html")).unwrap();
    let mut script = String::new();
    for part in index.split("<script src=\"").skip(1) {
        let name = &part[..part.find('"').unwrap()];
        if name.starts_with("evidence_models") {
            script.push_str(&fs::read_to_string(ui.join(name)).unwrap());
            script.push('\n');
        }
    }
    script.push_str(&format!(
        "const assert=require('node:assert/strict');\n\
         assert(isVmAnalysisDocument({analysis}));\n\
         assert(isVmOpcodeWorkspaceDocument({workspace}));\n"
    ));
    let mut node = Command::new("node")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    node.stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let result = node.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn the_arming_export_leaves_an_ordinary_ladder_out_and_says_why() {
    // One bundle: an interpreter, which gives the file a workspace, beside the
    // status ladder of an ordinary page.
    let bundle = format!(
        "{}\nfunction count(statuses) {{ let ok = 0, missing = 0, failed = 0; \
         for (let i = 0; i < statuses.length; i++) {{ const o = statuses[i]; \
         if (o === 200) ok++; else if (o === 404) missing++; else if (o === 500) failed++; }} \
         return [ok, missing, failed]; }}\n",
        include_str!("../../../tools/fixtures/dispatch-shapes/handler-array-interpreter.js")
    );
    let root = tempfile::tempdir().unwrap();
    let (analysis, workspace) = analyze(root.path(), &[bundle]);
    let arming = &workspace["workspaces"][0]["js_dispatch_arming"];
    let shapes = arming["sites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|site| site["shape"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(shapes, ["indexed-call"], "{arming}");
    assert_eq!(arming["refused"].as_array().unwrap().len(), 1, "{arming}");
    assert_eq!(arming["refused"][0]["instruction"], "if ladder");
    assert_eq!(
        arming["refused"][0]["reason"],
        "js-dispatch-ladder-walks-in-order"
    );
    viewer_accepts(&analysis, &workspace);
}

const IN_ORDER: &str = "js-dispatch-switch-walks-in-order";
const SCANNING: &str = "js-dispatch-switch-scans-ahead";
const CASES: &str = "case 1: out.a++; break; case 2: out.b++; break; case 3: out.c++; break;";

/// Every owned switch interpreter, and the shapes the measurement over the
/// repository and its npm packages found, each with why it is not armed by
/// itself, or None when it is.
fn switches() -> Vec<(String, Option<&'static str>)> {
    let walk = |head: &str, tail: &str| {
        format!("function f(d, out) {{ {head} switch (o) {{ {CASES} }} {tail} }}")
    };
    let mut rows: Vec<(String, Option<&'static str>)> = vec![
        // The issue's status walk.
        ("function f(statuses) { let ok = 0; for (let i = 0; i < statuses.length; i++) { const o = statuses[i]; switch (o) { case 200: ok++; break; case 404: break; case 500: break; } } return ok; }".into(), Some(IN_ORDER)),
        (walk("for (let i = 0; i < d.length; i += 2) { const o = d[i];", "}"), Some(IN_ORDER)),
        (walk("let i = 0; while (i < d.length) { const o = d[i++];", "}"), Some(IN_ORDER)),
        // A line splitter keeps its own counter and branches that only step it.
        ("function f(buffer, out) { let position = 0; while (position < buffer.length) { switch (buffer[position]) { case 13: out.r++; position++; break; case 10: out.n++; position++; break; default: position++; } } }".into(), Some(IN_ORDER)),
        // A tree loader tests the element after its cursor.
        ("function f(array, out) { let i = 0; while (i < array.length) { const kind = array[i++]; switch (kind) { case 1: out.push(array[i++]); break; case 2: while (typeof array[i] === 'string') out.push(array[i++]); break; case 3: out.pop(); break; } } }".into(), Some(SCANNING)),
        // Interpreters: an operand, an offset operand, a jump, a jump in a method.
        ("function f(c) { let p = 0, a = 0; while (p < c.length) { switch (c[p++]) { case 1: a += c[p++]; break; case 2: a--; break; case 3: a++; break; } } return a; }".into(), None),
        ("function f(c) { let p = 0, a = 0; while (p < c.length) { switch (c[p]) { case 1: a += c[p + 1]; p += 2; break; case 2: a--; break; case 3: a++; break; } p++; } return a; }".into(), None),
        ("function f(c) { let a = 0; for (let p = 0; p < c.length; p++) { switch (c[p]) { case 1: a++; break; case 2: a--; break; case 3: p = 0; break; } } return a; }".into(), None),
        ("class V { run() { while (this.pc < this.code.length) { switch (this.code[this.pc++]) { case 1: this.jump(); break; case 2: this.sum++; break; case 3: this.sum--; break; } } } jump() { this.pc = this.stack.pop(); } }".into(), None),
        // A state counter in a member is no walk of an array.
        ("function f(s, out) { while (s.n < 9) { switch (s.n) { case 1: out.a++; break; case 2: out.b++; break; case 3: out.c++; break; } s.n++; } }".into(), None),
    ];
    // The owned fixtures. The first three have no operand and no jump.
    for (source, reason) in [
        (
            include_str!("../../../tools/fixtures/dispatch-shapes/switch-interpreter.js"),
            Some(IN_ORDER),
        ),
        (
            include_str!("../../../tools/fixtures/dispatch-shapes/rotated-loop.js"),
            Some(IN_ORDER),
        ),
        (
            include_str!("../../../tools/fixtures/dispatch-shapes/fetch-helper-interpreter.js"),
            Some(IN_ORDER),
        ),
        (
            include_str!("../../../tools/fixtures/dispatch-shapes/minified.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/native-js-dispatch/two-level-vm.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/native-vm-dispatch/register-reference.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/native-vm-dispatch/stack-reference.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/vm-dynamic-debug/register-vm.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/vm-dynamic-debug/stack-vm.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/vm-dynamic-debug/xor-decoded/source.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/vm-workspace-effects/register.js"),
            None,
        ),
        (
            include_str!("../../../tools/fixtures/vm-workspace-effects/stack.js"),
            None,
        ),
        (
            include_str!("../../../tests/fixtures/runtime-buffer-vm.js"),
            None,
        ),
    ] {
        rows.push((source.to_owned(), reason));
    }
    rows
}

#[test]
fn a_switch_over_an_ordinary_walk_stays_a_candidate_but_is_not_armed() {
    let switches = switches();
    let sources = switches
        .iter()
        .map(|(source, _)| source.clone())
        .collect::<Vec<_>>();
    let root = tempfile::tempdir().unwrap();
    let (analysis, _) = analyze(root.path(), &sources);
    let results = analysis["results"].as_array().unwrap();
    for (artifact, (source, reason)) in (1..).zip(&switches) {
        let site = results
            .iter()
            .flat_map(|result| {
                result["frontend"]["dispatch_classification"]["sites"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .find(|site| {
                site["artifact_id"].as_str() == Some(&artifact.to_string())
                    && site["instruction"] == "switch"
                    && site["role"] == "interpreter-candidate"
            })
            .unwrap_or_else(|| panic!("no switch candidate in {source}"));
        assert_eq!(
            site["selector"]["arming_withheld"].as_str(),
            *reason,
            "{source}"
        );
    }
}

#[test]
fn a_withheld_switch_is_exported_with_the_entry_that_arms_it_by_hand() {
    let bundle = format!(
        "{}\n{}\n",
        include_str!("../../../tools/fixtures/dispatch-shapes/handler-array-interpreter.js"),
        switches()[0].0
    );
    let root = tempfile::tempdir().unwrap();
    let (analysis, workspace) = analyze(root.path(), std::slice::from_ref(&bundle));
    let arming = &workspace["workspaces"][0]["js_dispatch_arming"];
    assert_eq!(arming["sites"].as_array().unwrap().len(), 1, "{arming}");
    let row = &arming["refused"][0];
    assert_eq!(row["instruction"], "switch", "{arming}");
    assert_eq!(row["reason"], IN_ORDER);
    assert_eq!(row["site"]["shape"], "switch");
    let at = row["site"]["anchor_offset"].as_u64().unwrap() as usize;
    let units = bundle.encode_utf16().collect::<Vec<_>>();
    assert_eq!(String::from_utf16_lossy(&units[at..at + 6]), "switch");
    // The entry, alone or added to the file, is a site file the browser takes.
    let schema = jsonschema::validator_for(
        &serde_json::from_str(include_str!(
            "../../../protocol/native-js-dispatch-sites-v1.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut file: Value = serde_json::from_str(arming["file"].as_str().unwrap()).unwrap();
    file["sites"]
        .as_array_mut()
        .unwrap()
        .push(row["site"].clone());
    for file in [file, json!({"sites":[row["site"]],"version":1})] {
        assert!(schema.is_valid(&file), "{file}");
    }
    viewer_accepts(&analysis, &workspace);
}
