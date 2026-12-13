//! Constant table matching: whole and partial tables, tables split across
//! segments, containment and suppression, references from code, planted
//! tables in random layouts, and the match caps.
use super::super::matches::{Match, Part};
use super::*;
use crate::wasm_constants::Encoding;
use std::collections::BTreeSet;

#[test]
fn a_cancelled_data_scan_stops_at_once() {
    let data = vec![0u8; 200_000];
    let scan = wasm_constants::scan_data(&data, &mut || true);
    assert!(scan.runs.is_empty() && scan.scanned == 0);
}

#[test]
fn a_table_repeated_across_a_segment_is_matched_whole_not_pairwise() {
    let quarter = raw::words(&wasm_constants::SHA256_K[..4]);
    let segment = quarter.repeat(32_000);
    let bytes = raw::module(&[raw::memory(8), raw::data(&[(1024, segment)])]);
    let started = Instant::now();
    let report = identify(&bytes, 0, 16).unwrap();
    // Pairwise merging of these runs took 28 s in a release build; the
    // bound leaves room for a debug build on a loaded machine.
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    // Every repetition is a counted match; the page lists the first few.
    assert_eq!(
        report["summary"]["constant_matches"], 32_000,
        "{:#}",
        report["summary"]
    );
    assert!(report["constants"]["matches"].as_array().unwrap().len() <= MAX_MATCHES);
    assert_eq!(report["coverage"]["data_scan_complete"], true);
    let omissions = report["omissions"].to_string();
    assert!(!omissions.contains("Data run limit"), "{omissions}");
    assert!(!omissions.contains("candidate limit"), "{omissions}");
}

#[test]
fn only_a_table_start_or_a_load_inside_it_is_a_reference() {
    let sbox = wasm_constants::aes_sbox().to_vec();
    let mut body = raw::i32_const(1100);
    body.extend(raw::i32_const(1024));
    body.extend([0x41, 0, 0x2d, 0, 0xd0, 0x08, 0x1a]); // i32.load8_u offset=1104
    let mut sections = raw::functions(1, &body);
    sections.insert(2, raw::memory(1));
    sections.push(raw::data(&[(1024, sbox)]));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let sbox = &constant(&report, "aes_sbox")[0];
    let vias = sbox["referenced_by"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["via"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    // 1100 is inside the table but names no start: a loop bound or a size.
    assert_eq!(vias, ["address_immediate", "load_offset"], "{sbox:#}");
}

#[test]
fn a_table_split_across_adjacent_segments_is_one_match() {
    let table = crc_bytes();
    let split = raw::module(&[
        raw::memory(1),
        raw::data(&[(1024, table[..512].to_vec()), (1536, table[512..].to_vec())]),
    ]);
    let report = identify(&split, 0, 16).unwrap();
    let crc = constant(&report, "crc32_table");
    assert_eq!(crc.len(), 1, "{report:#}");
    assert_eq!(
        (crc[0]["match"].as_str(), crc[0]["matched"].as_u64()),
        (Some("complete"), Some(256))
    );
    assert_eq!(crc[0]["data_segments"], json!([0, 1]));
    // Not adjacent in memory: two partial matches stay two.
    let apart = raw::module(&[
        raw::memory(1),
        raw::data(&[(1024, table[..512].to_vec()), (4096, table[512..].to_vec())]),
    ]);
    assert_eq!(
        constant(&identify(&apart, 0, 16).unwrap(), "crc32_table").len(),
        2
    );
}

#[test]
fn sha512_initial_values_as_i32_halves_are_sha512() {
    let mut body = Vec::new();
    for value in &wasm_constants::SHA512_H[..4] {
        body.extend(raw::i32_const((value >> 32) as u32));
        body.extend(raw::i32_const(*value as u32));
    }
    let report = identify(&raw::module(&raw::functions(1, &body)), 0, 16).unwrap();
    let wide = constant(&report, "sha512_h");
    assert_eq!(wide.len(), 1, "{report:#}");
    assert_eq!(
        (
            wide[0]["matched"].as_u64(),
            wide[0]["sites"][0]["operator"].as_str()
        ),
        (Some(4), Some("i32.const pair"))
    );
    assert!(constant(&report, "sha256_h").is_empty(), "{report:#}");
}

#[test]
fn one_missing_element_makes_a_table_partial() {
    let table = crc_bytes();
    let full = identify(
        &raw::module(&[raw::memory(1), raw::data(&[(1024, table.clone())])]),
        0,
        16,
    )
    .unwrap();
    assert_eq!(constant(&full, "crc32_table")[0]["match"], "complete");
    let cut = raw::module(&[
        raw::memory(1),
        raw::data(&[(1024, table[..table.len() - 4].to_vec())]),
    ]);
    let report = identify(&cut, 0, 16).unwrap();
    let crc = &constant(&report, "crc32_table")[0];
    assert_eq!(
        (
            crc["match"].as_str(),
            crc["matched"].as_u64(),
            crc["total"].as_u64()
        ),
        (Some("partial"), Some(255), Some(256))
    );
    assert_eq!(report["summary"]["complete_constant_matches"], 0);
}

fn synthetic(set: &str, parts: &[(usize, usize)], segments: Vec<u32>, elements: usize) -> Match {
    let catalog = wasm_constants::catalog();
    let set = catalog.iter().position(|known| known.id == set).unwrap();
    let mut entry = Match {
        set,
        location: "data",
        covered: [0; 4],
        first: 0,
        end_index: elements,
        byte_offset: parts[0].0,
        byte_end: parts[parts.len() - 1].1,
        preview_end: parts[0].1,
        segments,
        encoding: Some(Encoding::U32Le),
        runs: parts.len(),
        parts: parts
            .iter()
            .map(|(start, end)| Part {
                start: *start,
                end: *end,
                address: None,
            })
            .collect(),
        address: None,
        address_end: None,
        references: Vec::new(),
        reference_count: 0,
        function: None,
        sites: Vec::new(),
        site_count: 0,
        values: BTreeSet::new(),
    };
    entry.cover(0, elements);
    entry
}

#[test]
fn a_match_is_contained_only_by_a_run_of_another() {
    let running = AtomicBool::new(false);
    // A span bridging two runs, merged or clustered, holds nothing in its gap.
    let merged = synthetic("crc32_table", &[(0, 512), (1500, 2000)], vec![0, 1], 256);
    let inside = synthetic("md5_h", &[(600, 616)], vec![1], 4);
    let kept = suppress_data(vec![merged, inside], &running).unwrap();
    assert_eq!(
        kept.len(),
        2,
        "a bridged gap suppressed a match it does not explain"
    );
    // One run of a larger match explains what it holds.
    let container = synthetic("sha1_h", &[(600, 620)], vec![1], 5);
    let inside = synthetic("md5_h", &[(600, 616)], vec![1], 4);
    assert_eq!(
        suppress_data(vec![container, inside], &running)
            .unwrap()
            .len(),
        1
    );
    // A second run of a larger match explains too.
    let container = synthetic("base64_standard", &[(0, 40), (100, 164)], vec![0], 64);
    let inside = synthetic("base62_alphanumeric", &[(100, 162)], vec![0], 62);
    assert_eq!(
        suppress_data(vec![container, inside], &running)
            .unwrap()
            .len(),
        1
    );
}

/// CRC-32 elements 0 to 16, a complete SHA-256 K table, then CRC-32
/// elements 40 to 56, in one segment at 1024.
fn sandwich() -> Vec<u8> {
    let crc = wasm_constants::crc_table(0xedb8_8320, true);
    [
        raw::words(&crc[..16]),
        raw::words(&wasm_constants::SHA256_K),
        raw::words(&crc[40..56]),
    ]
    .concat()
}

#[test]
fn a_partial_table_on_both_sides_never_hides_a_complete_one() {
    // A load at 1096 reads the SHA-256 table (1088 to 1344), not the CRC
    // runs on either side of it.
    let mut body = vec![0x41, 0];
    body.extend([0x28, 2]);
    body.extend(raw::leb(1096));
    body.push(0x1a);
    let mut sections = raw::functions(1, &body);
    sections.insert(2, raw::memory(1));
    sections.push(raw::data(&[(1024, sandwich())]));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let sha = constant(&report, "sha256_k");
    assert_eq!(sha.len(), 1, "{report:#}");
    assert_eq!(sha[0]["match"], "complete");
    assert_eq!(
        sha[0]["referenced_by"][0]["via"], "load_offset",
        "{report:#}"
    );
    let crc = constant(&report, "crc32_table");
    assert_eq!(crc[0]["match"], "partial");
    assert_eq!(crc[0]["reference_count"], 0, "{report:#}");
}

/// A small xorshift generator, so the property cases are reproducible.
struct Seeded(u64);
impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

/// The review's merge fuzzer, bounded: whole tables, tables split in
/// order across consecutive segments, and tables sandwiched between two
/// runs of the other table are always reported complete, and no match
/// runs backward.
#[test]
fn planted_tables_are_found_complete_in_random_layouts() {
    let crc = raw::words(&wasm_constants::crc_table(0xedb8_8320, true));
    let k = raw::words(&wasm_constants::SHA256_K);
    let tables = [("crc32_table", &crc), ("sha256_k", &k)];
    let mut random = Seeded(0x9e37_79b9_7f4a_7c15);
    for case in 0..150 {
        let mut segments = Vec::new();
        let mut planted = Vec::new();
        let mut address = 1024u32;
        for _ in 0..1 + random.below(3) {
            let which = random.below(2);
            let (id, table) = tables[which];
            let other = tables[1 - which].1;
            match random.below(3) {
                0 => {
                    segments.push((address, table.to_vec()));
                    address += table.len() as u32 + [0, 4, 64][random.below(3)];
                }
                1 => {
                    let words = table.len() / 4;
                    let cut = 8 + random.below(words - 16);
                    segments.push((address, table[..cut * 4].to_vec()));
                    segments.push((address + cut as u32 * 4, table[cut * 4..].to_vec()));
                    address += table.len() as u32 + 64;
                }
                _ => {
                    let start = random.below(other.len() / 4 - 40);
                    let bytes = [
                        &other[start * 4..(start + 12) * 4],
                        table.as_slice(),
                        &other[(start + 20) * 4..(start + 32) * 4],
                    ]
                    .concat();
                    address += bytes.len() as u32 + 64;
                    segments.push((address - bytes.len() as u32 - 64, bytes));
                }
            }
            planted.push(id);
        }
        let report =
            identify(&raw::module(&[raw::memory(4), raw::data(&segments)]), 0, 16).unwrap();
        for entry in report["constants"]["matches"].as_array().unwrap() {
            assert!(
                entry["byte_offset"].as_u64() <= entry["byte_end"].as_u64(),
                "case {case}: {entry}"
            );
        }
        for id in planted {
            assert!(
                constant(&report, id)
                    .iter()
                    .any(|entry| entry["match"] == "complete"),
                "case {case}: {id} not complete\n{report:#}"
            );
        }
    }
}

#[test]
fn a_match_holds_at_most_32_runs() {
    // Runs of one match cover disjoint, increasing element ranges of at
    // least the set's minimum run, which bounds their number without a cap.
    let most = wasm_constants::catalog()
        .iter()
        .filter(|set| set.data_min_run > 0)
        .map(|set| set.total() / set.data_min_run)
        .max()
        .unwrap();
    assert_eq!(most, 32);
    // A CRC-32 table in 32 runs of 8, each broken from the next by one
    // inserted word, is one match of 32 runs.
    let mut words = wasm_constants::crc_table(0xedb8_8320, true);
    for run in 1..32 {
        words.insert(run * 9 - 1, 0);
    }
    let report = identify(
        &raw::module(&[raw::memory(1), raw::data(&[(1024, raw::words(&words))])]),
        0,
        16,
    )
    .unwrap();
    let crc = constant(&report, "crc32_table");
    assert_eq!(
        (
            crc.len(),
            crc[0]["runs"].as_u64(),
            crc[0]["matched"].as_u64()
        ),
        (1, Some(32), Some(256)),
        "{report:#}"
    );
}

#[test]
fn segments_merge_only_forward_and_consecutive() {
    let table = crc_bytes();
    // The second half first in the file: two forward parts, no merged span.
    let reversed = raw::module(&[
        raw::memory(1),
        raw::data(&[(1536, table[512..].to_vec()), (1024, table[..512].to_vec())]),
    ]);
    let report = identify(&reversed, 0, 16).unwrap();
    let parts = constant(&report, "crc32_table");
    assert_eq!(parts.len(), 2, "{report:#}");
    for part in &parts {
        assert!(
            part["byte_offset"].as_u64() < part["byte_end"].as_u64(),
            "{part}"
        );
    }
    // An unrelated segment between the halves: they stay apart, and the
    // complete SHA-256 table between them is still reported.
    let k = raw::words(&wasm_constants::SHA256_K);
    let sandwich = raw::module(&[
        raw::memory(1),
        raw::data(&[
            (1024, table[..512].to_vec()),
            (8192, k),
            (1536, table[512..].to_vec()),
        ]),
    ]);
    let report = identify(&sandwich, 0, 16).unwrap();
    assert_eq!(constant(&report, "crc32_table").len(), 2, "{report:#}");
    assert_eq!(
        constant(&report, "sha256_k")[0]["match"],
        "complete",
        "{report:#}"
    );
    // Past eight segments the rest is a separate match, and that is said.
    let parts = (0..10)
        .map(|part| {
            (
                1024 + part * 104,
                table[part as usize * 104..((part as usize + 1) * 104).min(1024)].to_vec(),
            )
        })
        .collect::<Vec<_>>();
    let report = identify(&raw::module(&[raw::memory(1), raw::data(&parts)]), 0, 16).unwrap();
    assert_eq!(constant(&report, "crc32_table").len(), 2, "{report:#}");
    assert!(
        report["omissions"]
            .to_string()
            .contains("spans more than 8 segments"),
        "{report:#}"
    );
}

#[test]
fn sha512_halves_stored_to_static_addresses_are_sha512() {
    let mut body = Vec::new();
    for (index, value) in wasm_constants::SHA512_H.iter().enumerate() {
        let address = 2048 + 8 * index as i64;
        for (half, offset) in [(*value as u32, 0u8), ((value >> 32) as u32, 4)] {
            body.push(0x41);
            body.extend(raw::sleb(address));
            body.push(0x41);
            body.extend(raw::sleb(i64::from(half as i32)));
            body.extend([0x36, 2, offset]);
        }
    }
    let mut sections = raw::functions(1, &body);
    sections.insert(2, raw::memory(1));
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let wide = constant(&report, "sha512_h");
    assert_eq!(
        (wide.len(), wide[0]["match"].as_str()),
        (1, Some("complete")),
        "{report:#}"
    );
    assert!(constant(&report, "sha256_h").is_empty(), "{report:#}");
}

#[test]
fn a_trimmed_page_states_how_many_matches_it_left_out() {
    // Long evidence for many toolchains and 100 referenced matches push
    // the fixed part past its budget, so the page is trimmed.
    let quarter = raw::words(&wasm_constants::SHA256_K[..16]);
    let mut segments = Vec::new();
    let mut body = Vec::new();
    for index in 0..100u32 {
        segments.push((4096 + index * 80, quarter.clone()));
        body.extend(raw::i32_const(4096 + index * 80));
    }
    let mut sections = raw::functions(40, &body);
    let prefixes = [
        "emscripten_",
        "__wbindgen_",
        "asyncify_",
        "~lib/",
        "mono_wasm_",
        "__wasi_",
        "runtime.",
        "dynCall_",
    ];
    let names = (0..40u32)
        .map(|index| {
            (
                index,
                format!("{}{}{index}", prefixes[index as usize % 8], "x".repeat(150)),
            )
        })
        .collect::<Vec<_>>();
    sections.insert(2, raw::memory(4));
    sections.push(raw::data(&segments));
    sections.push(raw::names(&names));
    for index in 0..40 {
        sections.push(custom(&format!("{}{index}", "c".repeat(120)), &[]));
    }
    let report = identify(&raw::module(&sections), 0, 16).unwrap();
    let lines = omission_lines(&report);
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Report trimmed to fit one page")),
        "{lines:#?}"
    );
    let listed = report["constants"]["matches"].as_array().unwrap().len();
    let total = report["summary"]["constant_matches"].as_u64().unwrap() as usize;
    assert!(listed < MAX_MATCHES);
    let expected = format!(
        "Constant match limit of {listed} reached; {} later matches are counted, not listed.",
        total - listed
    );
    assert!(lines.contains(&expected), "{expected}\n{lines:#?}");
}
