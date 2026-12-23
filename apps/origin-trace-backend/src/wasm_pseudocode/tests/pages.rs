//! Every page fits the MCP inline limit, compact and pretty, with scattered
//! byte ranges and with researcher names at their limits.
use super::*;
use std::fmt::Write as _;

/// The MCP server inlines a result only when its compact and its pretty
/// JSON are both at most 131,072 bytes.
fn assert_pages_fit(bytes: &[u8], function: u32, line_limit: usize) -> usize {
    assert_named_pages_fit(bytes, function, line_limit, None, &|_| {})
}
/// [`assert_pages_fit`] with researcher names joined as the route joins
/// them; `each` checks every page.
fn assert_named_pages_fit(
    bytes: &[u8],
    function: u32,
    line_limit: usize,
    analyst: Option<&crate::wasm_annotations::Names>,
    each: &dyn Fn(&Value),
) -> usize {
    let directory = store(bytes);
    let mut offset = 0;
    let mut pages = 0;
    let mut seen = 0;
    loop {
        let text = pseudocode_named(
            directory.path(),
            "7",
            Target::Function(function),
            Window {
                line_offset: Some(offset),
                line_limit,
                text_only: false,
            },
            analyst,
            &AtomicBool::new(false),
        )
        .unwrap();
        let document: Value = serde_json::from_str(&text).unwrap();
        let pretty = serde_json::to_string_pretty(&document).unwrap();
        assert!(
            text.len() <= 131_072 && pretty.len() <= 131_072,
            "page at {offset}: {} compact, {} pretty",
            text.len(),
            pretty.len()
        );
        each(&document);
        let lines = document["window"]["lines"].as_u64().unwrap() as usize;
        assert!(lines >= 1);
        seen += lines;
        pages += 1;
        match document["window"]["next_line_offset"].as_u64() {
            Some(next) => {
                assert_eq!(next as usize, offset + lines, "windows are contiguous");
                offset = next as usize;
            }
            None => {
                assert_eq!(seen, document["line_count"].as_u64().unwrap() as usize);
                return pages;
            }
        }
    }
}

#[test]
fn one_line_with_scattered_bytes_still_fits_a_page() {
    // A return of 1,000 values, each a sum with nops between its terms:
    // the return line owns thousands of instructions that never touch.
    let mut wat = String::from("(module (func (result");
    for _ in 0..1_000 {
        wat.push_str(" i32");
    }
    wat.push(')');
    for _ in 0..1_000 {
        wat.push_str(" i32.const 1");
        for term in 0..12 {
            let _ = write!(wat, " nop i32.const {term} nop i32.add");
        }
    }
    wat.push_str(" return))");
    let bytes = wat::parse_str(&wat).unwrap();
    let directory = store(&bytes);
    let first: Value =
        serde_json::from_str(&pseudocode(directory.path(), "7", 0, 0, 1).unwrap()).unwrap();
    // The return line is the last but one; read the window that ends there.
    let last = first["line_count"].as_u64().unwrap() as usize - 2;
    let text = pseudocode(directory.path(), "7", 0, last, 2).unwrap();
    let document: Value = serde_json::from_str(&text).unwrap();
    let pretty = serde_json::to_string_pretty(&document).unwrap();
    assert!(
        text.len() <= 131_072 && pretty.len() <= 131_072,
        "{} compact, {} pretty",
        text.len(),
        pretty.len()
    );
    assert!(
        document["text"]
            .as_str()
            .unwrap()
            .trim_start()
            .starts_with("return "),
        "{}",
        document["text"]
    );
    assert_eq!(document["truncation"]["merged_ranges"], 1);
    let ranges = document["lines"][0][3].as_array().unwrap();
    assert_eq!(ranges.len(), MAX_LINE_RANGES);
    // The covering span ends where the line's last instruction does.
    let end = ranges[MAX_LINE_RANGES - 1][1].as_u64().unwrap();
    assert!(end <= document["byte_end"].as_u64().unwrap());
}

#[test]
fn every_page_fits_the_inline_limit_compact_and_pretty() {
    // Demangled C++ names, quote-heavy export names, and many calls.
    let mut wat = String::from("(module");
    for index in 0..300 {
        let _ = write!(
            wat,
            r#" (func (export "std::__2::basic_string<char, \"traits\"<char>>::__grow_by_and_replace_{index}") (param i32) (result i32) local.get 0)"#
        );
    }
    wat.push_str(" (func (param i32) (result i32)");
    for index in 0..1_200 {
        let _ = write!(wat, " local.get 0 call {} local.set 0", index % 300);
    }
    wat.push_str(" local.get 0))");
    let bytes = wat::parse_str(&wat).unwrap();
    assert!(assert_pages_fit(&bytes, 300, 400) > 1);
    assert!(assert_pages_fit(&bytes, 300, MAX_LINE_LIMIT) > 1);
    // Plain straight-line code at the largest window: structure alone
    // pretty-prints to several times its compact size.
    let mut wat = String::from("(module (func (param i32)");
    for index in 0..4_000 {
        let _ = write!(wat, " local.get 0 i32.const {index} i32.add local.set 0");
    }
    wat.push_str("))");
    let bytes = wat::parse_str(&wat).unwrap();
    assert!(assert_pages_fit(&bytes, 0, MAX_LINE_LIMIT) > 2);
}

#[test]
fn every_page_fits_with_researcher_names_and_comments_at_their_limits() {
    use crate::{
        wasm_annotations::{
            Function, MAX_COMMENT_BYTES, MAX_INSTRUCTION_COMMENT_BYTES, Module, Names,
        },
        wasm_names,
    };
    use sha2::{Digest, Sha256};
    // 520 functions with quote-heavy export names and a caller of every
    // one, so each window lists many quoted lines and callees.
    const CALLEES: u32 = 520;
    let mut wat = String::from("(module");
    for index in 0..CALLEES {
        let _ = write!(
            wat,
            r#" (func (export "std::__2::basic_string<char, \"traits\"<char>>::__grow_by_and_replace_{index}") (param i32) (result i32) local.get 0)"#
        );
    }
    wat.push_str(r#" (func (export "run") (param i32) (result i32)"#);
    for index in 0..1_200 {
        let _ = write!(wat, " local.get 0 call {} local.set 0", index % CALLEES);
    }
    wat.push_str(" local.get 0))");
    let bytes = wat::parse_str(&wat).unwrap();
    let sha = hex::encode(Sha256::digest(&bytes));
    // Every function is named and the caller is commented as far as the
    // bounds allow, all of it quotes, which JSON escapes to two bytes.
    let mut module = Module::default();
    for index in 0..=CALLEES {
        module.functions.insert(
            index,
            Function {
                name: Some("\"".repeat(wasm_names::MAX_CHARACTERS)),
                ..Function::default()
            },
        );
    }
    let caller = module.functions.get_mut(&CALLEES).unwrap();
    caller.comment = Some("\"".repeat(MAX_COMMENT_BYTES));
    for at in 0..MAX_INSTRUCTION_COMMENT_BYTES / MAX_COMMENT_BYTES {
        caller
            .instructions
            .insert(at as u64, "\"".repeat(MAX_COMMENT_BYTES));
    }
    let analyst = Names::of(vec![(sha.clone(), module)]);
    let cut = std::cell::Cell::new(0);
    let each = |document: &Value| {
        assert_eq!(document["name"], "run", "the module's name stays");
        assert!(document["analyst_name"].is_string());
        let names = &document["analyst_names"];
        assert_eq!(names["status"], "ready");
        assert_eq!(names["module_sha256"], sha.as_str());
        assert_eq!(names["total"], CALLEES + 1);
        assert!(!names["functions"].as_array().unwrap().is_empty());
        let comments = &document["analyst_comments"];
        let shown = comments["instructions"].as_array().unwrap().len();
        assert_eq!(
            shown as u64 + comments["omitted_instructions"].as_u64().unwrap(),
            10,
            "a comment that does not fit is counted"
        );
        if document["truncation"]["window_bytes"] == true {
            cut.set(cut.get() + 1);
        }
    };
    for line_limit in [DEFAULT_LINE_LIMIT, MAX_LINE_LIMIT] {
        assert!(assert_named_pages_fit(&bytes, CALLEES, line_limit, Some(&analyst), &each) > 1);
    }
    assert!(cut.get() > 0, "the names are measured into some window");
}
