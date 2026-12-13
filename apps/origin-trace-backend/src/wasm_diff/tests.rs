//! Module diff tests, grouped by topic in the child files, with the report
//! helpers and modules they share, the checked-in fixture test and the
//! fixture writer `make wasm-diff-fixtures` runs.
mod budget;
mod contract;
mod fuzz;
mod matching;

use super::report::compare;
use super::*;

fn report(a: &str, b: &str) -> Report {
    report_with(a, b, Limits::DEFAULT)
}
fn report_with(a: &str, b: &str, limits: Limits) -> Report {
    let a = wat::parse_str(a).unwrap();
    let b = wat::parse_str(b).unwrap();
    compare_with(
        &a,
        &b,
        json!({"artifact_id":"1"}),
        json!({"artifact_id":"2"}),
        limits,
        &AtomicBool::new(false),
    )
    .unwrap()
}
type Found = (String, Option<String>, Option<u32>, Option<u32>);

fn rows(report: &Report) -> Vec<Found> {
    report
        .rows
        .iter()
        .map(|row| {
            (
                STATUSES[row.status as usize].to_owned(),
                row.method.map(|m| METHODS[m as usize].to_owned()),
                row.a,
                row.b,
            )
        })
        .collect()
}
fn row(status: &str, method: Option<&str>, a: Option<u32>, b: Option<u32>) -> Found {
    (status.into(), method.map(Into::into), a, b)
}
fn stop_in(step: &'static str) -> Limits {
    Limits {
        stop_in: Some((step, 0)),
        ..Limits::DEFAULT
    }
}

/// Minimal binary builders, so the bounded-work tests can make inputs far
/// larger than a wat string would comfortably hold.
mod bin {
    pub fn uleb(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }
    pub fn sleb(mut n: i64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            if (n == 0 && byte & 0x40 == 0) || (n == -1 && byte & 0x40 != 0) {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }
    pub fn vec(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = uleb(items.len() as u64);
        for item in items {
            out.extend(item);
        }
        out
    }
    pub fn section(id: u8, payload: Vec<u8>) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(uleb(payload.len() as u64));
        out.extend(payload);
        out
    }
    /// Types, one type index per function, bodies (each without its size
    /// prefix), and optional globals and exports.
    pub fn module(
        types: &[&[u8]],
        funcs: &[u32],
        bodies: &[Vec<u8>],
        globals: &[Vec<u8>],
        exports: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        out.extend(section(
            1,
            vec(&types.iter().map(|t| t.to_vec()).collect::<Vec<_>>()),
        ));
        out.extend(section(
            3,
            vec(&funcs
                .iter()
                .map(|t| uleb(u64::from(*t)))
                .collect::<Vec<_>>()),
        ));
        if !globals.is_empty() {
            out.extend(section(6, vec(globals)));
        }
        if !exports.is_empty() {
            out.extend(section(7, vec(exports)));
        }
        let sized = bodies
            .iter()
            .map(|b| {
                let mut v = uleb(b.len() as u64);
                v.extend(b);
                v
            })
            .collect::<Vec<_>>();
        out.extend(section(10, vec(&sized)));
        out
    }
    pub const VOID: &[u8] = b"\x60\x00\x00";
    pub const I32: &[u8] = b"\x60\x00\x01\x7f";
    pub fn body(code: &[u8]) -> Vec<u8> {
        let mut out = vec![0];
        out.extend(code);
        out.push(0x0b);
        out
    }
    pub fn export(name: &str, index: u32) -> Vec<u8> {
        let mut out = uleb(name.len() as u64);
        out.extend(name.as_bytes());
        out.push(0);
        out.extend(uleb(u64::from(index)));
        out
    }
}

fn fixtures() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/wasm-module-diff")
}
fn fixture_builds() -> Vec<Vec<u8>> {
    ["build-a", "build-b"]
        .iter()
        .map(|name| std::fs::read(fixtures().join(format!("{name}.wasm"))).unwrap())
        .collect()
}

/// The checked-in builds are exactly what the pinned assembler makes from
/// their sources, and they keep the rows their README lists. Run
/// `make wasm-diff-fixtures` after editing a `.wat`.
#[test]
fn checked_in_builds_match_their_sources_and_expected_rows() {
    let mut bytes = Vec::new();
    for name in ["build-a", "build-b"] {
        let built = wat::parse_file(fixtures().join(format!("{name}.wat"))).unwrap();
        wasmparser::Validator::new().validate_all(&built).unwrap();
        let checked_in = std::fs::read(fixtures().join(format!("{name}.wasm")))
            .unwrap_or_else(|_| panic!("{name}.wasm is missing; run make wasm-diff-fixtures"));
        assert!(
            built == checked_in,
            "{name}.wasm drifted; run make wasm-diff-fixtures"
        );
        bytes.push(checked_in);
    }
    let report = compare(&bytes[0], &bytes[1], json!({}), json!({})).unwrap();
    assert!(report.complete, "{:?}", report.omissions);
    assert_eq!(
        rows(&report),
        vec![
            row("changed", Some("call_graph"), Some(3), Some(4)),
            row("changed", Some("structural"), Some(8), Some(8)),
            row("added", None, None, Some(1)),
            row("added", None, None, Some(9)),
            row("removed", None, Some(5), None),
            row("ambiguous", Some("identical"), Some(6), None),
            row("ambiguous", Some("identical"), Some(7), None),
            row("ambiguous", Some("identical"), None, Some(6)),
            row("ambiguous", Some("identical"), None, Some(7)),
            row("renumbered", Some("normalized"), Some(2), Some(3)),
            row("renumbered", Some("normalized"), Some(4), Some(5)),
            row("identical", Some("import_name"), Some(0), Some(0)),
            row("identical", Some("identical"), Some(1), Some(2)),
        ]
    );
}

#[test]
#[ignore = "writes fixtures; run through make wasm-diff-fixtures"]
fn write_wasm_diff_fixtures() {
    for name in ["build-a", "build-b"] {
        let built = wat::parse_file(fixtures().join(format!("{name}.wat"))).unwrap();
        std::fs::write(fixtures().join(format!("{name}.wasm")), built).unwrap();
    }
}

/// Two A functions with B's shape: neither may be picked.
const TIE_A: &str = r#"(module (func i32.const 1 drop) (func i32.const 2 drop))"#;
const TIE_B: &str = r#"(module (func i32.const 3 drop))"#;

/// Two structural pairs of different signatures both call one A function,
/// whose two B counterparts differ.
const CONTESTED_A: &str = r#"(module
    (func i32.const 1 drop)
    (func (param i32) local.get 0 drop call 0 i32.const 11 drop i32.const 12 drop)
    (func (param i64) local.get 0 drop call 0 i64.const 21 drop i64.const 22 drop))"#;
const CONTESTED_B: &str = r#"(module
    (func i32.const 2 drop nop nop nop nop nop nop)
    (func i32.const 3 drop i32.const 4 drop i32.const 5 drop)
    (func (param i32) local.get 0 drop call 0 i32.const 13 drop i32.const 14 drop)
    (func (param i64) local.get 0 drop call 1 i64.const 23 drop i64.const 24 drop))"#;
