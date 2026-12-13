//! Bounds the lift keeps: the line budget, cancellation, names cut at both
//! ends without breaking an escape, bounded validator messages, and named
//! refusals of oversized or invalid bodies.
use super::super::text::{bounded, identifier};
use super::*;
use std::fmt::Write as _;

#[test]
fn a_br_table_stops_at_the_line_budget_inside_its_cases() {
    let mut wat = String::from("(module (func (param i32)");
    for _ in 0..60 {
        wat.push_str(" block");
    }
    wat.push_str(" local.get 0 br_table");
    for depth in 0..60 {
        let _ = write!(wat, " {depth}");
    }
    wat.push_str(" 0");
    for _ in 0..60 {
        wat.push_str(" end");
    }
    wat.push_str("))");
    let bytes = wat::parse_str(&wat).unwrap();
    let budget = Budget {
        lines: 20,
        ..BUDGET
    };
    let (lift, _, _) = internal(&bytes, 0, &AtomicBool::new(false), budget);
    assert!(lift.lines.len() <= 20, "{} lines", lift.lines.len());
    assert!(lift.truncated_lines);
    assert!(
        lift.omissions[0].contains("inside the instruction"),
        "{:?}",
        lift.omissions
    );
}

#[test]
fn cancellation_holds_on_a_deep_operand_stack() {
    // Each statement orders itself against every pending value, so on a
    // 100,000-deep stack one statement visits 100,000 of them. Looked at
    // only every 1,024 instructions, a cancelled request would let 512
    // statements, 51 million visits, run past it; it is also looked at
    // every WORK_CHECK visits. Cancellation here is work, not time, so
    // the bound holds on a loaded machine.
    let mut wat = String::from("(module (func (param i32) (local i32)");
    for _ in 0..100_000 {
        wat.push_str(" i32.const 1");
    }
    for _ in 0..4_000 {
        wat.push_str(" local.get 0 local.set 1");
    }
    for _ in 0..100_000 {
        wat.push_str(" drop");
    }
    wat.push_str("))");
    let bytes = wat::parse_str(&wat).unwrap();
    let budget = Budget {
        work: Some(1_000_000),
        ..BUDGET
    };
    let (lift, _, _) = internal(&bytes, 0, &AtomicBool::new(false), budget);
    assert!(lift.cancelled, "the lift finished before it was cancelled");
    assert!(
        lift.work <= 1_000_000 + 65_536 + 2 * 100_001,
        "{} visits past cancellation at 1,000,000 visits",
        lift.work - 1_000_000
    );
}

#[test]
fn long_names_keep_their_start_and_end() {
    let stem = "std::__2::basic_string<char, std::__2::char_traits<char>, std::__2::allocator<char>>::__grow_by_and_replace_and_append";
    let wat = format!(
        r#"(module (func (export "{stem}_1")) (func (export "{stem}_2"))
                (func call 0 call 1))"#
    );
    let lines = exact(&wat, 2);
    let calls: Vec<&String> = lines.iter().filter(|line| line.ends_with("()")).collect();
    assert_eq!(calls.len(), 2, "{lines:?}");
    assert_ne!(calls[0], calls[1]);
    assert!(
        calls[0].starts_with("\"std::__2::basic_string") && calls[0].contains("..."),
        "{calls:?}"
    );
    assert!(
        calls[0].ends_with("append_1\"#0()") && calls[1].ends_with("append_2\"#1()"),
        "{calls:?}"
    );
    assert!(calls[0].len() <= MAX_NAME_BYTES + 8, "{}", calls[0].len());
}

/// A printed name is one quoted string with only whole escapes inside,
/// then at most `#index`: nothing in it can close the quotes early.
fn well_quoted(text: &str) -> bool {
    let mut characters = text.chars();
    if characters.next() != Some('"') {
        return false;
    }
    while let Some(character) = characters.next() {
        match character {
            '\\' => match characters.next() {
                Some('\\' | '"' | '\'' | 'n' | 'r' | 't' | '0') => {}
                Some('u') => {
                    if characters.next() != Some('{') {
                        return false;
                    }
                    let digits: String = characters.by_ref().take_while(|c| *c != '}').collect();
                    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
                        return false;
                    }
                }
                _ => return false,
            },
            '"' => {
                let rest: String = characters.collect();
                return rest.is_empty()
                    || rest.strip_prefix('#').is_some_and(|digits| {
                        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
                    });
            }
            _ => {}
        }
    }
    false
}

#[test]
fn a_shortened_name_never_cuts_an_escape_and_carries_its_index() {
    let keep = MAX_NAME_BYTES - 3;
    let head = keep * 3 / 5;
    // Cuts that once landed inside an escape: just after a quote's
    // backslash, at the start of the tail, and on a lone backslash.
    let mut quote_at_head = "A".repeat(head - 1);
    quote_at_head.push('"');
    quote_at_head.push_str(&"B".repeat(200));
    quote_at_head.push_str("\"); g0 = 1; (\"");
    let mut quote_in_tail = "C".repeat(200);
    quote_in_tail.push_str("\"); g0 = 1; x(");
    quote_in_tail.push_str(&"D".repeat(keep - head - 14));
    let backslashes = "\\".repeat(300);
    let controls = "\u{1}\u{2}\n".repeat(80);
    let multibyte = "\u{e9}".repeat(200);
    for name in [
        &quote_at_head,
        &quote_in_tail,
        &backslashes,
        &controls,
        &multibyte,
    ] {
        let shown = identifier(name, 42);
        assert!(well_quoted(&shown), "{shown}");
        assert!(shown.ends_with("\"#42"), "{shown}");
        assert!(
            shown.len() <= MAX_NAME_BYTES + 8,
            "{} bytes: {shown}",
            shown.len()
        );
    }
    // A name that fits is printed whole, without an index.
    assert_eq!(identifier("a\"b", 7), "\"a\\\"b\"");
    // Two names that differ only in a long middle no longer collide.
    let head_text = "std::__2::__function::__func<std::__2::__bind<void (Engine::*)(";
    let tail_text = "), Engine*>, std::__2::allocator<...>, void ()>::operator()()";
    let first = identifier(
        &bounded(&format!(
            "{head_text}Texture const&, Shader const&{tail_text}"
        )),
        11,
    );
    let second = identifier(
        &bounded(&format!(
            "{head_text}Mesh const&, Material const&{tail_text}"
        )),
        12,
    );
    assert_ne!(first, second);
    assert!(
        first.ends_with("#11") && second.ends_with("#12"),
        "{first} {second}"
    );
}

#[test]
fn a_validator_message_quoting_captured_text_is_bounded() {
    // A duplicate export name is quoted in the validator's message; a
    // 99,000-byte one (in two-byte characters) must not come back whole.
    let name = "\u{e9}".repeat(49_500);
    let wat = format!(r#"(module (func) (export "{name}" (func 0)) (export "{name}" (func 0)))"#);
    let bytes = wat::parse_str(&wat).unwrap();
    let directory = store(&bytes);
    let error = pseudocode(directory.path(), "7", 0, 0, 10).unwrap_err();
    assert_eq!(error.status, 422);
    assert!(
        error.message.starts_with("WASM module does not validate: "),
        "{}",
        &error.message[..80]
    );
    assert!(error.message.len() <= 600, "{} bytes", error.message.len());
    assert!(error.message.ends_with(" [text limited]"));
}

#[test]
fn one_oversized_body_makes_every_function_of_its_module_refused() {
    // Two functions, the second past the body limit web engines enforce.
    // Validation reads every body's size, so both requests get a 422.
    fn leb(out: &mut Vec<u8>, mut value: usize) {
        loop {
            let byte = (value & 127) as u8;
            value >>= 7;
            out.push(byte | if value > 0 { 128 } else { 0 });
            if value == 0 {
                break;
            }
        }
    }
    fn section(module: &mut Vec<u8>, id: u8, data: &[u8]) {
        module.push(id);
        leb(module, data.len());
        module.extend_from_slice(data);
    }
    let mut large = vec![0u8];
    large.resize(wasm_graph::MAX_BODY_BYTES + 2, 0x01);
    large.push(0x0b);
    let mut code = vec![2u8, 2, 0, 0x0b];
    leb(&mut code, large.len());
    code.extend_from_slice(&large);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    section(&mut module, 1, &[1, 0x60, 0, 0]);
    section(&mut module, 3, &[2, 0, 0]);
    section(&mut module, 10, &code);
    let directory = store(&module);
    for function in [0, 1] {
        let error = pseudocode(directory.path(), "7", function, 0, 10).unwrap_err();
        assert_eq!(error.status, 422, "function {function}: {}", error.message);
        assert!(
            error.message.starts_with("WASM module does not validate"),
            "{}",
            error.message
        );
        assert!(error.message.contains("size"), "{}", error.message);
    }
}

#[test]
fn an_invalid_body_gets_a_named_error_instead_of_a_listing() {
    // A label past the open frames, a branch missing its value, and a
    // read of an undeclared local would each lift as plausible junk.
    for (wat, expected) in [
        (
            "(module (func (param i32) block local.get 0 br_table 0 7 0 end))",
            "unknown label",
        ),
        (
            "(module (func (result i32) block (result i32) br 0 end))",
            "type mismatch",
        ),
        ("(module (func local.get 3 drop))", "unknown local"),
    ] {
        let bytes = wat::parse_str(wat).unwrap();
        let directory = store(&bytes);
        let error = pseudocode(directory.path(), "7", 0, 0, 10).unwrap_err();
        assert_eq!(error.status, 422, "{wat}");
        assert!(
            error
                .message
                .starts_with("WASM function 0 does not validate"),
            "{}",
            error.message
        );
        assert!(error.message.contains(expected), "{}", error.message);
    }
    // A module whose sections do not validate is refused as a module.
    let bytes =
        wat::parse_str("(module (func) (export \"a\" (func 0)) (export \"a\" (func 0)))").unwrap();
    let directory = store(&bytes);
    let error = pseudocode(directory.path(), "7", 0, 0, 10).unwrap_err();
    assert_eq!(error.status, 422);
    assert!(
        error.message.starts_with("WASM module does not validate"),
        "{}",
        error.message
    );
}
