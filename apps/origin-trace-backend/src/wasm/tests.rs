//! Tests of the instruction index: hand-built modules paged in order, byte
//! offset lookup, section narrowing, branch tables, find, cancellation and
//! malformed input.
use super::find::TALLY_RUN;
use super::*;

fn section(out: &mut Vec<u8>, id: u8, body: &[u8]) {
    out.push(id);
    leb(out, body.len() as u64);
    out.extend(body);
}
fn leb(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// A module with `functions` bodies of `body_ops` `i32.const 7; drop` pairs,
/// one export and one data segment.
fn module(functions: u32, body_ops: u32) -> Vec<u8> {
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    section(&mut bytes, 1, &[1, 0x60, 0, 0]);
    let mut declarations = Vec::new();
    leb(&mut declarations, functions.into());
    declarations.extend(std::iter::repeat_n(0, functions as usize));
    section(&mut bytes, 3, &declarations);
    section(&mut bytes, 5, &[1, 0, 1]);
    section(&mut bytes, 7, &[1, 3, b'r', b'u', b'n', 0, 0]);
    let mut code = Vec::new();
    leb(&mut code, functions.into());
    for _ in 0..functions {
        let mut body = vec![0];
        for _ in 0..body_ops {
            body.extend([0x41, 7, 0x1a]);
        }
        body.push(0x0b);
        leb(&mut code, body.len() as u64);
        code.extend(body);
    }
    section(&mut bytes, 10, &code);
    section(&mut bytes, 11, &[1, 0, 0x41, 0, 0x0b, 3, 1, 2, 3]);
    bytes
}

fn all(inspection: &Inspection, bytes: &[u8]) -> Vec<Value> {
    let mut rows = Vec::new();
    while (rows.len() as u64) < inspection.total_rows {
        let page = inspection
            .rows(bytes, rows.len() as u64, 7, &AtomicBool::new(false))
            .unwrap();
        assert!(!page.is_empty());
        rows.extend(page);
    }
    rows
}

#[test]
fn every_row_of_a_large_module_is_indexed_and_paged_in_order() {
    let bytes = module(20_000, 5);
    let inspection = index(&bytes, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(inspection.summary["status"], "decoded");
    assert_eq!(inspection.summary["defined_functions"], 20_000);
    assert_eq!(inspection.summary["instructions"], 20_000 * 11);
    // Sections, the type, declarations, memory, export, bodies with their
    // instructions, and the data segment.
    let rows = 6 + 1 + 20_000 + 1 + 1 + 20_000 * 12 + 1;
    assert_eq!(inspection.total_rows, rows);
    let small = module(3, 2);
    let small_index = index(&small, None, &AtomicBool::new(false)).unwrap();
    let listed = all(&small_index, &small);
    assert_eq!(listed.len() as u64, small_index.total_rows);
    let offsets = listed
        .iter()
        .map(|row| row["byte_offset"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
    let kinds = listed
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(&kinds[..4], ["section", "type", "section", "declaration"]);
    assert!(listed.iter().any(|row| {
        row["kind"] == "data"
            && row["text"]
                .as_str()
                .unwrap()
                .ends_with("3 bytes - hex 010203")
    }));
    // A window that starts inside a body continues across later units.
    let page = small_index
        .rows(&small, 9, 4, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(page, listed[9..13]);
}

#[test]
fn a_byte_offset_finds_its_row_and_a_row_between_rows_finds_the_one_before() {
    let bytes = module(3, 2);
    let inspection = index(&bytes, None, &AtomicBool::new(false)).unwrap();
    let rows = all(&inspection, &bytes);
    let running = AtomicBool::new(false);
    for (at, row) in rows.iter().enumerate() {
        let offset = row["byte_offset"].as_u64().unwrap() as usize;
        let found = inspection.locate(&bytes, offset, &running).unwrap() as usize;
        assert_eq!(rows[found]["byte_offset"], row["byte_offset"]);
        assert!(found <= at, "the first row at a byte wins");
    }
    let instruction = rows
        .iter()
        .position(|r| r["kind"] == "instruction")
        .unwrap();
    let inside = rows[instruction]["byte_offset"].as_u64().unwrap() as usize + 1;
    assert_eq!(
        inspection.locate(&bytes, inside, &running).unwrap() as usize,
        instruction
    );
    assert_eq!(
        inspection.locate(&bytes, 0, &running).unwrap_err().status,
        400
    );
    assert_eq!(
        inspection
            .locate(&bytes, bytes.len(), &running)
            .unwrap_err()
            .status,
        400
    );
}

#[test]
fn a_section_request_narrows_rows_but_not_the_traversal() {
    let bytes = module(4, 1);
    let ids = requested_sections("export,function").unwrap();
    let inspection = index(&bytes, Some(&ids), &AtomicBool::new(false)).unwrap();
    let rows = all(&inspection, &bytes);
    assert_eq!(inspection.summary["status"], "partial");
    assert_eq!(inspection.summary["instructions"], 0);
    assert_eq!(inspection.summary["defined_functions"], 4);
    assert_eq!(
        rows.iter().filter(|r| r["kind"] == "declaration").count(),
        4
    );
    assert_eq!(rows.iter().filter(|r| r["kind"] == "export").count(), 1);
    assert!(
        rows.iter()
            .all(|r| ["section", "declaration", "export"].contains(&r["kind"].as_str().unwrap()))
    );
    assert_eq!(
        inspection.summary["coverage"]["excluded_sections"],
        json!(["type", "memory", "code", "data"])
    );
}

#[test]
fn a_branch_table_lists_every_target() {
    let mut body = vec![0, 0x02, 0x40, 0x41, 0, 0x0e];
    leb(&mut body, 140);
    body.extend(std::iter::repeat_n(0, 141));
    body.extend([0x0b, 0x0b]);
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    section(&mut bytes, 1, &[1, 0x60, 0, 0]);
    section(&mut bytes, 3, &[1, 0]);
    let mut code = vec![1];
    leb(&mut code, body.len() as u64);
    code.extend(body);
    section(&mut bytes, 10, &code);
    let inspection = index(&bytes, None, &AtomicBool::new(false)).unwrap();
    let rows = all(&inspection, &bytes);
    let table = rows
        .iter()
        .find(|r| r["text"].as_str().unwrap().starts_with("br_table"))
        .unwrap();
    let text = table["text"].as_str().unwrap();
    assert_eq!(text.matches(", ").count(), 139, "{text}");
    assert!(!text.contains("limited"));
}

#[test]
fn find_counts_every_match_and_pages_them_by_unit() {
    let bytes = module(50, 3);
    let inspection = index(&bytes, None, &AtomicBool::new(false)).unwrap();
    let running = AtomicBool::new(false);
    let found = tally(&inspection, &bytes, &needle("I32.CONST").unwrap(), &running).unwrap();
    assert_eq!(found.total, 150);
    let none = tally(
        &inspection,
        &bytes,
        &needle("no such text").unwrap(),
        &running,
    )
    .unwrap();
    assert_eq!(none.total, 0);
    // Runs of segments are counted on different workers; each segment's
    // start is what counting them one after another gives.
    let many = module(1000, 3);
    let inspection = index(&many, None, &running).unwrap();
    assert!(inspection.segments.len() > 8 * TALLY_RUN);
    let counted = tally(&inspection, &many, "i32.const", &running).unwrap();
    assert_eq!(counted.total, 3000);
    assert_eq!(counted.starts.len(), inspection.segments.len());
    let (mut total, mut scratch) = (0, String::new());
    for (segment, start) in inspection.segments.iter().zip(&counted.starts) {
        assert_eq!(*start, total);
        decode(&many, &segment.unit, &mut |_, text| {
            occurrences(&text(), "i32.const", &mut scratch, &mut |_, _| {
                total += 1;
                Ok(true)
            })
        })
        .unwrap();
    }
    assert_eq!(total, 3000);
    let mut columns = Vec::new();
    occurrences(
        "aXa xa ÄXa",
        "xa",
        &mut String::new(),
        &mut |column, length| {
            columns.push((column, length));
            Ok(true)
        },
    )
    .unwrap();
    assert_eq!(columns, [(1, 2), (4, 2), (8, 2)]);
    columns.clear();
    occurrences(
        "\u{1F600}Ä",
        "ä",
        &mut String::new(),
        &mut |column, length| {
            columns.push((column, length));
            Ok(true)
        },
    )
    .unwrap();
    assert_eq!(columns, [(2, 1)], "columns count UTF-16 units");
    assert!(needle("").is_err() && needle("a\nb").is_err());
}

#[test]
fn every_pass_stops_when_the_request_is_cancelled() {
    let bytes = module(200, 50);
    let cancelled = AtomicBool::new(true);
    assert_eq!(index(&bytes, None, &cancelled).err().unwrap().status, 499);
    let inspection = index(&bytes, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(
        inspection
            .rows(&bytes, 0, 10, &cancelled)
            .unwrap_err()
            .status,
        499
    );
    assert_eq!(
        tally(&inspection, &bytes, "i32", &cancelled)
            .err()
            .unwrap()
            .status,
        499
    );
}

#[test]
fn malformed_modules_fail_instead_of_paging() {
    let running = AtomicBool::new(false);
    for malformed in [
        vec![],
        vec![0, 97, 115, 109],
        b"\0asm\x01\0\0\0\x0a\x02\x01\x7f".to_vec(),
    ] {
        assert_eq!(index(&malformed, None, &running).err().unwrap().status, 422);
    }
    let mut trailing = module(1, 1);
    trailing.push(0xff);
    assert_eq!(index(&trailing, None, &running).err().unwrap().status, 422);
    let empty = index(b"\0asm\x01\0\0\0", None, &running).unwrap();
    assert_eq!(
        (empty.summary["status"].as_str(), empty.total_rows),
        (Some("decoded"), 0)
    );
}

/// The element rows as `[kind, table, offset or slot, function or holds]`.
fn element_rows(text: &str) -> Vec<Value> {
    let bytes = wat::parse_str(text).unwrap();
    let wanted = requested_sections("element").unwrap();
    let inspection = index(&bytes, Some(&wanted), &AtomicBool::new(false)).unwrap();
    all(&inspection, &bytes)
        .into_iter()
        .filter(|row| row["kind"] != "section")
        .collect()
}

#[test]
fn element_segments_list_their_functions_with_table_and_slot() {
    let rows = element_rows(
        r#"(module
          (import "env" "base" (global $base i32))
          (global $two i32 (i32.const 2))
          (global $changes (mut i32) (i32.const 1))
          (table 8 funcref)
          (table $second 4 funcref)
          (func $a) (func $b)
          (elem (i32.const 1) func $a $b)
          (elem (table $second) (global.get $two) func $b)
          (elem (global.get $base) func $a)
          (elem (global.get $changes) func $a)
          (elem func $b)
          (elem declare func $a)
          (elem (i32.const 3) funcref (ref.func $b) (ref.null func) (global.get 3))
          (global $f funcref (ref.null func))
          (elem (i32.const 7) func $a $b)
          (elem (i32.const 0) func $a))"#,
    );
    let segments: Vec<Value> = rows
        .iter()
        .filter(|row| row["kind"] == "element")
        .map(|row| {
            json!([
                row["mode"],
                row["placement"],
                row["table"],
                row["offset"],
                row["items"]
            ])
        })
        .collect();
    assert_eq!(
        segments,
        vec![
            json!(["active", "placed", 0, 1, 2]),
            json!(["active", "placed", 1, 2, 1]),
            json!(["active", "relative", 0, null, 1]),
            json!(["active", "unresolved", 0, null, 1]),
            json!(["passive", "passive", null, null, 1]),
            json!(["declared", "declared", null, null, 1]),
            json!(["active", "placed", 0, 3, 3]),
            json!(["active", "out-of-range", 0, 7, 2]),
            json!(["active", "unreached", 0, 0, 1]),
        ]
    );
    let relative = rows
        .iter()
        .find(|row| row["placement"] == "relative")
        .unwrap();
    assert_eq!(relative["offset_global"], 0);
    let items: Vec<Value> = rows
        .iter()
        .filter(|row| row["kind"] == "element_item")
        .map(|row| {
            json!([
                row["segment"],
                row["item"],
                row["slot"],
                row["holds"],
                row["target_function_index"]
            ])
        })
        .collect();
    assert_eq!(
        items,
        vec![
            json!([0, 0, 1, "function", 0]),
            json!([0, 1, 2, "function", 1]),
            json!([1, 0, 2, "function", 1]),
            json!([2, 0, null, "function", 0]),
            json!([3, 0, null, "function", 0]),
            json!([4, 0, null, "function", 1]),
            json!([5, 0, null, "function", 0]),
            json!([6, 0, 3, "function", 1]),
            json!([6, 1, 4, "null", null]),
            json!([6, 2, 5, "not_resolved", null]),
            json!([7, 0, null, "function", 0]),
            json!([7, 1, null, "function", 1]),
            json!([8, 0, null, "function", 0]),
        ]
    );
    let offsets: Vec<u64> = rows
        .iter()
        .map(|row| row["byte_offset"].as_u64().unwrap())
        .collect();
    assert!(offsets.windows(2).all(|pair| pair[0] <= pair[1]));
}

#[test]
fn a_huge_element_segment_pages_and_a_broken_one_fails() {
    // 50,000 items: a page from the middle reads the right slots.
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    section(&mut bytes, 1, &[1, 0x60, 0, 0]);
    section(&mut bytes, 3, &[1, 0]);
    let mut table = vec![1, 0x70, 0];
    leb(&mut table, 50_000);
    section(&mut bytes, 4, &table);
    let mut segment = vec![1, 0, 0x41, 0, 0x0b];
    leb(&mut segment, 50_000);
    segment.extend(std::iter::repeat_n(0, 50_000));
    let mut whole = bytes.clone();
    section(&mut whole, 9, &segment);
    section(&mut whole, 10, &[1, 2, 0, 0x0b]);
    let wanted = requested_sections("element").unwrap();
    let cancelled = AtomicBool::new(false);
    let inspection = index(&whole, Some(&wanted), &cancelled).unwrap();
    // The other sections keep their rows; the segment's follow the element one's.
    let page = inspection.rows(&whole, 30_000, 3, &cancelled).unwrap();
    let first = page[0]["item"].as_u64().unwrap();
    assert_eq!(page[0]["slot"], first);
    assert_eq!(page[2]["item"], first + 2);
    assert_eq!(page[2]["slot"], first + 2);
    // A count past the bytes that are there.
    let mut short = vec![1, 0, 0x41, 0, 0x0b];
    leb(&mut short, u32::MAX.into());
    short.push(0);
    section(&mut bytes, 9, &short);
    assert!(index(&bytes, Some(&wanted), &cancelled).is_err());
}
