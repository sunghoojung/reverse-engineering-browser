use super::kinds::{VM_WORKSPACE_DOCUMENT, WASM_HEADER_BYTES};
use super::*;
use std::io::Write;

fn artifact(root: &Path, id: &str, kind: &str, bytes: &[u8]) -> Value {
    let hash = hex::encode(Sha256::digest(bytes));
    let path = root.join("blobs").join(format!("{hash}.bin"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    json!({"artifact_id":id,"session_id":"1","kind":kind,"sha256":hash,"byte_size":bytes.len(),
        "content_path":format!("blobs/{hash}.bin")})
}

fn run(root: &Path, artifact: &Value) -> Result<Value> {
    build(root, artifact, None, &AtomicBool::new(false))
}

fn decode(value: &Value) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(value.as_str().unwrap())
        .unwrap()
}

/// A deterministic noise source; Rust's std has no seeded generator.
fn noise(length: usize) -> Vec<u8> {
    let mut state = 0x1234_5678_u64;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

#[test]
fn grid_prefers_a_full_grid_and_never_shrinks_windows_below_the_minimum() {
    assert_eq!(grid(0), (0, 0));
    assert_eq!(grid(1), (1, 1));
    assert_eq!(grid(255), (1, 1));
    assert_eq!(grid(256), (1, 1));
    assert_eq!(grid(1023), (1, 1));
    assert_eq!(grid(1024), (2, 4));
    assert_eq!(grid(1 << 20), (64, 4096));
    assert_eq!(grid((1 << 20) + 1), (64, 4096));
    assert_eq!(grid(4 << 20), (128, 16384));
    for length in [256u64, 4096, 65536, 123_456, 1 << 20, 1 << 30] {
        let (side, cells) = grid(length);
        assert_eq!(cells, side * side);
        assert!(length / cells >= MIN_WINDOW_BYTES, "{length}");
        assert_eq!(boundary(0, cells, length), 0);
        assert_eq!(boundary(cells, cells, length), length);
    }
}

#[test]
fn four_byte_windows_cannot_exceed_two_bits_so_the_scale_requires_the_minimum() {
    let mut counts = [0u64; 256];
    for byte in 0..4u8 {
        counts[byte as usize] += 1;
    }
    assert_eq!(shannon(&counts, 4), 2.0);
    let mut uniform = [0u64; 256];
    uniform.fill(1);
    assert_eq!(shannon(&uniform, 256), 8.0);
    assert_eq!(shannon(&[0; 256], 0), 0.0);
}

#[test]
fn the_whole_artifact_is_covered_and_noise_is_marked_against_the_stated_threshold() {
    let root = tempfile::tempdir().unwrap();
    let mut bytes = vec![0u8; 8192];
    bytes.extend(noise(8192));
    let record = artifact(root.path(), "1", "other", &bytes);
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["version"], 1);
    assert_eq!(report["byte_length"], 16384);
    assert_eq!(report["grid"]["side"], 8);
    assert_eq!(report["grid"]["cell_count"], 64);
    assert_eq!(report["grid"]["window_bytes"], 256);
    let cells = decode(&report["entropy"]["cells"]);
    assert_eq!(cells.len(), 64);
    assert!(cells[..32].iter().all(|cell| *cell == 0));
    assert!(cells[32..].iter().all(|cell| *cell >= HIGH_UNITS));
    assert_eq!(report["high_entropy"]["threshold_bits"], 7.0);
    assert_eq!(report["high_entropy"]["windows"], 32);
    assert_eq!(report["high_entropy"]["bytes"], 8192);
    // Exact mean over the whole artifact is the bytes-weighted average.
    let mean = report["entropy"]["mean_bits"].as_f64().unwrap();
    assert!((3.5..4.0).contains(&mean), "{mean}");
    let ranges = report["highest_ranges"].as_array().unwrap();
    assert_eq!(ranges[0]["start"], 8192);
    assert_eq!(ranges[0]["end"], 16384);
    assert_eq!(ranges[0]["high"], true);
    assert_eq!(ranges.len(), 1, "no low-entropy filler beside a high range");
    assert_eq!(report["facts"]["source"], "none");
}

#[test]
fn an_artifact_with_nothing_high_still_lists_its_highest_windows() {
    let root = tempfile::tempdir().unwrap();
    let bytes: Vec<u8> = (0..8192usize).map(|index| (index % 16) as u8).collect();
    let record = artifact(root.path(), "1", "other", &bytes);
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["high_entropy"]["windows"], 0);
    let ranges = report["highest_ranges"].as_array().unwrap();
    assert_eq!(ranges.len(), MAX_HIGHEST_RANGES);
    assert!(ranges.iter().all(|range| range["high"] == false));
}

#[test]
fn short_artifact_is_one_cell_never_marked_and_says_it_is_below_the_minimum() {
    let root = tempfile::tempdir().unwrap();
    let record = artifact(root.path(), "1", "other", &noise(64));
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["grid"]["side"], 1);
    assert_eq!(report["grid"]["below_min_window"], true);
    assert_eq!(report["high_entropy"]["windows"], 0);
}

#[test]
fn empty_artifact_has_no_cells_and_refused_kinds_stay_refused() {
    let root = tempfile::tempdir().unwrap();
    let record = artifact(root.path(), "1", "other", b"");
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["grid"]["cell_count"], 0);
    assert_eq!(report["entropy"]["cells"], "");
    let body = artifact(root.path(), "2", "request_body", b"secret");
    assert_eq!(run(root.path(), &body).unwrap_err().status, 400);
}

#[test]
fn hash_mismatch_and_size_mismatch_are_errors_not_partial_maps() {
    let root = tempfile::tempdir().unwrap();
    let mut record = artifact(root.path(), "1", "other", b"contents");
    record["sha256"] = json!("0".repeat(64));
    assert_eq!(run(root.path(), &record).unwrap_err().status, 500);
    let mut record = artifact(root.path(), "2", "other", b"contents");
    record["byte_size"] = json!(9);
    assert_eq!(run(root.path(), &record).unwrap_err().status, 500);
}

#[test]
fn cancelled_read_stops_without_a_document() {
    let root = tempfile::tempdir().unwrap();
    let record = artifact(root.path(), "1", "other", &noise(4096));
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        build(root.path(), &record, None, &cancelled)
            .unwrap_err()
            .status,
        499
    );
}

fn wasm_module(data_payload: usize) -> Vec<u8> {
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    // type section with one nullary function type.
    bytes.extend([1, 4, 1, 0x60, 0, 0]);
    // custom section named x.
    bytes.extend([0, 2, 1, b'x']);
    let mut segment = vec![0, 0x41, 0, 0x0b];
    let mut size = data_payload;
    loop {
        let byte = (size & 0x7f) as u8;
        size >>= 7;
        segment.push(if size > 0 { byte | 0x80 } else { byte });
        if size == 0 {
            break;
        }
    }
    segment.extend(vec![0x41; data_payload]);
    // data section holding that one active segment.
    let mut body = vec![1];
    body.extend(segment);
    let mut length = Vec::new();
    let mut value = body.len();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        length.push(if value > 0 { byte | 0x80 } else { byte });
        if value == 0 {
            break;
        }
    }
    bytes.push(11);
    bytes.extend(length);
    bytes.extend(body);
    bytes
}

#[test]
fn wasm_kinds_report_sections_segments_and_an_undecoded_tail() {
    let root = tempfile::tempdir().unwrap();
    let mut bytes = wasm_module(8000);
    let record = artifact(root.path(), "1", "wasm", &bytes);
    let report = run(root.path(), &record).unwrap();
    let cells = decode(&report["kind_map"]["cells"]);
    let kinds = report["kind_map"]["kinds"].as_array().unwrap();
    assert_eq!(report["facts"]["sections"], 3);
    assert_eq!(report["facts"]["data_segments"], 1);
    assert_eq!(report["facts"]["complete"], true);
    let table_row = |id: &str| kinds.iter().find(|row| row["id"] == id).unwrap();
    assert_eq!(table_row("wasm_header")["bytes"], WASM_HEADER_BYTES);
    assert_eq!(table_row("section_type")["bytes"], 6);
    assert_eq!(table_row("section_custom")["bytes"], 4);
    // The first window mixes the header, small sections and the segment.
    assert_eq!(
        kinds[(cells[0] & !MIXED_FLAG) as usize]["id"],
        "data_segment"
    );
    assert_eq!(cells[0] & MIXED_FLAG, MIXED_FLAG);
    assert_eq!(
        kinds[(*cells.last().unwrap() & !MIXED_FLAG) as usize]["id"],
        "data_segment"
    );
    assert_eq!(*cells.last().unwrap() & MIXED_FLAG, 0);

    bytes.extend([0xff; 1024]);
    let record = artifact(root.path(), "2", "wasm", &bytes);
    let report = run(root.path(), &record).unwrap();
    let cells = decode(&report["kind_map"]["cells"]);
    let kinds = report["kind_map"]["kinds"].as_array().unwrap();
    assert_eq!(report["facts"]["complete"], false);
    assert_eq!(
        kinds[(*cells.last().unwrap() & !MIXED_FLAG) as usize]["id"],
        "undecoded_tail"
    );
    let notes = report["facts"]["notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|note| note.as_str().unwrap().contains("framing stopped"))
    );

    let record = artifact(root.path(), "3", "wasm", &[0x7f; 4096]);
    let report = run(root.path(), &record).unwrap();
    let cells = decode(&report["kind_map"]["cells"]);
    let kinds = report["kind_map"]["kinds"].as_array().unwrap();
    assert_eq!(report["facts"]["sections"], 0);
    assert_eq!(
        kinds[(cells[0] & !MIXED_FLAG) as usize]["id"],
        "undecoded_tail"
    );
}

/// Modules past the old 2 MiB Inspect bound list their data segments too.
#[test]
fn large_module_lists_its_data_segments() {
    let root = tempfile::tempdir().unwrap();
    let bytes = wasm_module(3 * 1024 * 1024);
    let record = artifact(root.path(), "1", "wasm", &bytes);
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["facts"]["complete"], true);
    assert_eq!(report["facts"]["data_segments"], 1);
    assert_eq!(report["facts"]["notes"], json!([]));
}

#[test]
fn javascript_strings_are_counted_in_scripts_of_any_size() {
    let root = tempfile::tempdir().unwrap();
    let source = format!("var a = \"{}\";\nvar b = 1;\n", "x".repeat(4096));
    let record = artifact(root.path(), "1", "javascript", source.as_bytes());
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["facts"]["string_literals"], 1);
    let cells = decode(&report["kind_map"]["cells"]);
    let kinds = report["kind_map"]["kinds"].as_array().unwrap();
    assert!(
        cells
            .iter()
            .any(|cell| kinds[(cell & !MIXED_FLAG) as usize]["id"] == "string")
    );
    let large = format!("var s = '{}';", "x".repeat(5 * 1024 * 1024));
    let record = artifact(root.path(), "2", "javascript", large.as_bytes());
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["facts"]["source"], "javascript_lexer");
    assert_eq!(report["facts"]["string_literals"], 1);
}

#[test]
fn vm_coverage_uses_published_attributions_and_names_the_tail() {
    let root = tempfile::tempdir().unwrap();
    let bytes = noise(8192);
    let record = artifact(root.path(), "9", "bytecode_buffer", &bytes);
    let missing = run(root.path(), &record).unwrap();
    assert_eq!(missing["facts"]["source"], "none");
    let document = json!({"workspaces":[{"snapshots":[{"artifact_id":"9","byte_count":4096}],
        "coverage":{"attributions":[{"artifact_id":"9","byte_offset":0,"byte_size":2048,"opcode":1,"kind":"opcode","evidence_class":"observed"},
            {"artifact_id":"8","byte_offset":0,"byte_size":512,"opcode":1,"kind":"opcode","evidence_class":"observed"}]}}]});
    // Of a store that is read-only the workspace is in memory only.
    let held = build(
        root.path(),
        &record,
        Some(&document),
        &AtomicBool::new(false),
    )
    .unwrap();
    std::fs::create_dir_all(root.path().join("analysis")).unwrap();
    std::fs::write(
        root.path().join(VM_WORKSPACE_DOCUMENT),
        document.to_string(),
    )
    .unwrap();
    let report = run(root.path(), &record).unwrap();
    assert_eq!(held, report);
    assert_eq!(report["facts"]["source"], "vm_byte_coverage");
    assert_eq!(report["facts"]["analyzed_bytes"], 4096);
    assert_eq!(report["facts"]["characterized_bytes"], 2048);
    let cells = decode(&report["kind_map"]["cells"]);
    let kinds = report["kind_map"]["kinds"].as_array().unwrap();
    assert_eq!(
        kinds[(cells[0] & !MIXED_FLAG) as usize]["id"],
        "vm_instruction"
    );
    // 8192 bytes make 16 windows of 512 bytes: 2048 characterized, 2048
    // analyzed but uncharacterized, and the rest past the retained preview.
    assert_eq!(
        kinds[(cells[4] & !MIXED_FLAG) as usize]["id"],
        "vm_uncharacterized"
    );
    assert_eq!(
        kinds[(cells[8] & !MIXED_FLAG) as usize]["id"],
        "undecoded_tail"
    );
}

/// Generates a 128 MiB module at test time, proving a fixed-size summary
/// and bounded response. Ignored by default because a debug build is slow;
/// run with `--ignored` or measure the release helper.
#[test]
#[ignore = "slow in a debug build; run with --ignored"]
fn synthetic_hundred_megabyte_artifact_stays_fixed_size() {
    let root = tempfile::tempdir().unwrap();
    let length = 128 * 1024 * 1024usize;
    let hash = {
        let mut hasher = Sha256::new();
        let path = root.path().join("blob");
        let mut file = std::io::BufWriter::new(File::create(&path).unwrap());
        let block = noise(64 * 1024);
        for chunk in 0..length / block.len() {
            let mut piece = block.clone();
            piece[0] = chunk as u8;
            hasher.update(&piece);
            file.write_all(&piece).unwrap();
        }
        hex::encode(hasher.finalize())
    };
    let blobs = root.path().join("blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::rename(root.path().join("blob"), blobs.join(format!("{hash}.bin"))).unwrap();
    let record = json!({"artifact_id":"1","session_id":"1","kind":"bytecode_buffer","sha256":hash,
        "byte_size":length,"content_path":format!("blobs/{hash}.bin")});
    let report = run(root.path(), &record).unwrap();
    assert_eq!(report["grid"]["cell_count"], 16384);
    assert_eq!(decode(&report["entropy"]["cells"]).len(), 16384);
    assert_eq!(decode(&report["kind_map"]["cells"]).len(), 16384);
    assert!(serde_json::to_vec(&report).unwrap().len() < 64 * 1024);
}
