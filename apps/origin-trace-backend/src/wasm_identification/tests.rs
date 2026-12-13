//! Tests of toolchain identification against the WAT fixtures, including
//! the writer `make wasm-identification-fixtures` runs by this path, with
//! constants, names, report paging and test vectors as child modules.
use super::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod constants;
mod names;
mod report;
mod vectors;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/fixtures/wasm-identification")
}

fn sources() -> Vec<PathBuf> {
    let mut sources = std::fs::read_dir(fixtures())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wat"))
        .collect::<Vec<_>>();
    sources.sort();
    assert!(sources.len() >= 4, "identification WAT sources are missing");
    sources
}

fn report(name: &str) -> Value {
    let bytes = std::fs::read(fixtures().join(name)).unwrap();
    identify(&bytes, 0, SUGGESTION_PAGE).unwrap()
}

fn conclusion<'a>(report: &'a Value, id: &str) -> Option<&'a Value> {
    report["toolchain"]["conclusions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
}

fn labels(report: &Value, function: u32) -> Vec<String> {
    report["functions"]["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row[0] == function)
        .map(|row| row[1].as_str().unwrap().to_owned())
        .collect()
}

fn constant<'a>(report: &'a Value, id: &str) -> Vec<&'a Value> {
    report["constants"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["id"] == id)
        .collect()
}

/// The checked-in binaries are exactly what the pinned assembler builds
/// from the checked-in sources. Run `make wasm-identification-fixtures`
/// after editing a `.wat`.
#[test]
fn identification_fixtures_match_their_wat_sources() {
    for source in sources() {
        let built = wat::parse_file(&source).unwrap();
        wasmparser::Validator::new().validate_all(&built).unwrap();
        let binary = source.with_extension("wasm");
        let checked_in = std::fs::read(&binary).unwrap_or_else(|_| {
            panic!(
                "{} is missing; run make wasm-identification-fixtures",
                binary.display()
            )
        });
        assert!(
            built == checked_in,
            "{} drifted from its source; run make wasm-identification-fixtures",
            binary.display()
        );
    }
}

#[test]
#[ignore = "writes fixtures; run through make wasm-identification-fixtures"]
fn write_identification_fixtures() {
    for source in sources() {
        let built = wat::parse_file(&source).unwrap();
        std::fs::write(source.with_extension("wasm"), built).unwrap();
    }
}

#[test]
fn rust_wasm_bindgen_module_is_identified_with_evidence() {
    let report = report("rust-wasm-bindgen.wasm");
    assert_eq!(report["schema"], "wasm-identification-v1");
    assert_eq!(report["status"], "complete", "{report:#}");
    let rust = conclusion(&report, "rust").unwrap();
    assert_eq!(rust["confidence"], "high");
    assert!(
        rust["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["record"] == "producers" && row["detail"] == "language: Rust")
    );
    let bindgen = conclusion(&report, "wasm_bindgen").unwrap();
    assert_eq!(bindgen["confidence"], "high");
    // Every piece of evidence names a position inside the module.
    let size = report["byte_size"].as_u64().unwrap();
    for row in report["toolchain"]["conclusions"].as_array().unwrap() {
        for evidence in row["evidence"].as_array().unwrap() {
            assert!(
                evidence["byte_offset"].as_u64().unwrap() < size,
                "{evidence}"
            );
        }
    }
    assert!(conclusion(&report, "llvm_wasm_ld").is_some());
    assert_eq!(
        report["toolchain"]["target_features"][0]["name"],
        "mutable-globals"
    );
    assert_eq!(
        report["toolchain"]["source_mapping_url"]["url"],
        "https://cdn.test/app.wasm.map"
    );
    assert_eq!(labels(&report, 0), ["JS glue: fetch"]);
    assert_eq!(
        labels(&report, 1),
        ["wasm-bindgen intrinsic: object_drop_ref"]
    );
    assert!(labels(&report, 2).contains(&"Name suggests SHA-256".to_owned()));
    assert!(labels(&report, 5).contains(&"wasm-bindgen allocator: malloc".to_owned()));
    assert_eq!(labels(&report, 7), ["Rust core library"]);
    // The custom function the module exports is not labeled.
    assert!(labels(&report, 8).is_empty());
    let table = constant(&report, "sha256_k");
    let table = table.iter().find(|row| row["location"] == "data").unwrap();
    assert_eq!(table["match"], "complete");
    assert_eq!(
        (table["matched"].as_u64(), table["total"].as_u64()),
        (Some(64), Some(64))
    );
    assert_eq!(table["encoding"], "u32_le");
    assert_eq!(table["memory_address"], 1_048_576);
    assert_eq!(table["referenced_by"][0]["function_index"], 2);
    assert_eq!(table["referenced_by"][0]["via"], "address_immediate");
    assert_eq!(table["hex"].as_str().unwrap().len(), 128);
    let initial = constant(&report, "sha256_h");
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0]["location"], "immediate");
    assert_eq!(initial[0]["function_index"], 3);
    assert_eq!(initial[0]["matched"], 8);
    let alphabet = constant(&report, "base64_standard");
    assert_eq!(alphabet[0]["match"], "complete");
    assert_eq!(alphabet[0]["referenced_by"][0]["via"], "load_offset");
    assert_eq!(alphabet[0]["referenced_by"][0]["function_index"], 4);
    // The Base62 prefix is explained by the complete Base64 alphabet.
    assert!(constant(&report, "base62_alphanumeric").is_empty());
    assert_eq!(report["summary"]["labeled_functions"], 8);
}

#[test]
fn emscripten_module_reports_partial_tables_as_partial() {
    let report = report("emscripten-c.wasm");
    assert_eq!(
        conclusion(&report, "emscripten").unwrap()["confidence"],
        "high"
    );
    assert_eq!(conclusion(&report, "wasi").unwrap()["confidence"], "high");
    assert_eq!(conclusion(&report, "c_cpp").unwrap()["confidence"], "high");
    assert_eq!(conclusion(&report, "clang").unwrap()["confidence"], "high");
    assert_eq!(
        labels(&report, 0),
        ["Emscripten runtime: emscripten_resize_heap"]
    );
    assert_eq!(labels(&report, 1), ["Emscripten syscall: openat"]);
    assert_eq!(labels(&report, 3), ["WASI fd_write"]);
    assert_eq!(labels(&report, 5), ["C allocator: malloc"]);
    let sbox = constant(&report, "aes_sbox");
    assert_eq!(sbox[0]["match"], "complete");
    assert_eq!(sbox[0]["referenced_by"][0]["via"], "load_offset");
    assert_eq!(sbox[0]["referenced_by"][0]["function_index"], 8);
    let crc = constant(&report, "crc32_table");
    assert_eq!(crc[0]["match"], "partial");
    assert_eq!(
        (crc[0]["matched"].as_u64(), crc[0]["total"].as_u64()),
        (Some(32), Some(256))
    );
    // Four MD5 words without the fifth SHA-1 word stay MD5.
    assert_eq!(constant(&report, "md5_h")[0]["match"], "complete");
    assert!(constant(&report, "sha1_h").is_empty());
    assert_eq!(constant(&report, "chacha_sigma")[0]["match"], "complete");
    assert!(constant(&report, "salsa_tau").is_empty());
    let sine = constant(&report, "md5_t");
    assert_eq!(sine[0]["location"], "immediate");
    assert_eq!(
        (sine[0]["match"].as_str(), sine[0]["matched"].as_u64()),
        (Some("partial"), Some(4))
    );
}

#[test]
fn go_module_matches_i64_immediates_and_suppresses_explained_sets() {
    let report = report("go-js.wasm");
    assert_eq!(conclusion(&report, "go").unwrap()["confidence"], "high");
    assert!(
        conclusion(&report, "go").unwrap()["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["record"] == "custom_section")
    );
    assert_eq!(labels(&report, 1), ["Go syscall/js bridge: valueGet"]);
    assert_eq!(constant(&report, "fnv1_64")[0]["match"], "complete");
    let sha1 = constant(&report, "sha1_h");
    assert_eq!(sha1[0]["match"], "complete");
    assert_eq!(sha1[0]["sites"][0]["operator"], "i64.const");
    assert!(constant(&report, "md5_h").is_empty());
    assert!(
        labels(&report, 4).contains(&"Go crypto library: crypto/sha1.(*digest).Reset".to_owned())
    );
}

#[test]
fn nothing_is_concluded_from_absence() {
    let report = report("unlabeled.wasm");
    assert_eq!(report["status"], "complete");
    assert_eq!(report["toolchain"]["conclusions"], json!([]));
    assert_eq!(report["functions"]["suggestions"], json!([]));
    assert_eq!(report["constants"]["matches"], json!([]));
    assert_eq!(report["toolchain"]["name_section"]["present"], false);
}

#[test]
fn malformed_empty_component_and_oversized_inputs_are_named_errors() {
    let empty = identify(&[], 0, 1).unwrap_err();
    assert_eq!(
        (empty.status, empty.message.as_str()),
        (422, "The WASM module is empty")
    );
    let garbage = identify(b"\0asm\x01\0\0\0\x01\xff", 0, 1).unwrap_err();
    assert_eq!(garbage.status, 422);
    assert!(
        garbage.message.starts_with("WASM decoding failed"),
        "{}",
        garbage.message
    );
    let component = identify(b"\0asm\x0d\0\x01\0", 0, 1).unwrap_err();
    assert_eq!(component.status, 422);
    // A malformed name section is advisory: the report names it.
    let mut bytes = wat::parse_str(r#"(module (func $f))"#).unwrap();
    let name = bytes
        .windows(4)
        .position(|window| window == b"name")
        .unwrap();
    bytes[name + 4] = 0x01;
    bytes[name + 5] = 0x7f;
    let report = identify(&bytes, 0, 1).unwrap();
    assert_eq!(report["status"], "partial");
    assert!(
        report["omissions"][0]
            .as_str()
            .unwrap()
            .contains("name section")
    );
}

#[test]
fn suggestion_rows_page_and_captured_text_stays_bounded() {
    let mut text = String::from("(module");
    for index in 0..40 {
        text.push_str(&format!(
            r#" (import "wbg" "__wbg_{}{index}_0123456789abcdef" (func))"#,
            "x".repeat(300)
        ));
    }
    text.push(')');
    let bytes = wat::parse_str(&text).unwrap();
    let first = identify(&bytes, 0, 16).unwrap();
    let window = &first["functions"]["suggestion_window"];
    assert_eq!(
        (window["rows"].as_u64(), window["total_rows"].as_u64()),
        (Some(16), Some(40))
    );
    assert_eq!(window["next_offset"], 16);
    let last = identify(&bytes, 32, 16).unwrap();
    assert_eq!(
        last["functions"]["suggestion_window"]["next_offset"],
        Value::Null
    );
    assert_eq!(last["functions"]["suggestions"][0][0], 32);
    for row in first["functions"]["suggestions"].as_array().unwrap() {
        assert!(row[1].as_str().unwrap().len() <= 160, "{row}");
    }
    assert!(identify(&bytes, 41, 16).is_err());
}

#[test]
#[ignore = "prints the fixture reports for review"]
fn print_fixture_reports() {
    for source in sources() {
        println!(
            "{}\n{:#}",
            source.display(),
            report(
                source
                    .with_extension("wasm")
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
            )
        );
    }
}

/// Raw module builders, as the review's generators wrote them: some
/// adversarial shapes are too large or too irregular for a .wat source.
mod raw {
    pub fn leb(mut n: u64) -> Vec<u8> {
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
    pub fn section(id: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(leb(payload.len() as u64));
        out.extend(payload);
        out
    }
    pub fn name(text: &str) -> Vec<u8> {
        let mut out = leb(text.len() as u64);
        out.extend(text.as_bytes());
        out
    }
    pub fn vector(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = leb(items.len() as u64);
        for item in items {
            out.extend(item);
        }
        out
    }
    pub fn module(sections: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        for section in sections {
            out.extend(section);
        }
        out
    }
    /// One memory, then active segments at constant addresses.
    pub fn memory(pages: u64) -> Vec<u8> {
        let mut payload = vec![1, 0];
        payload.extend(leb(pages));
        section(5, &payload)
    }
    pub fn data(segments: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let items = segments
            .iter()
            .map(|(address, bytes)| {
                let mut item = vec![0, 0x41];
                item.extend(sleb(i64::from(*address as i32)));
                item.push(0x0b);
                item.extend(leb(bytes.len() as u64));
                item.extend(bytes);
                item
            })
            .collect::<Vec<_>>();
        section(11, &vector(&items))
    }
    /// `count` functions of type () -> (), each with this body's
    /// instructions (an `end` is appended).
    pub fn functions(count: usize, instructions: &[u8]) -> Vec<Vec<u8>> {
        let mut body = vec![0];
        body.extend(instructions);
        body.push(0x0b);
        let mut sized = leb(body.len() as u64);
        sized.extend(&body);
        vec![
            section(1, &[1, 0x60, 0, 0]),
            section(3, &vector(&vec![vec![0]; count])),
            section(10, &vector(&vec![sized; count])),
        ]
    }
    pub fn i32_const(value: u32) -> Vec<u8> {
        let mut out = vec![0x41];
        out.extend(sleb(i64::from(value as i32)));
        out.push(0x1a);
        out
    }
    pub fn names(names: &[(u32, String)]) -> Vec<u8> {
        let map = vector(
            &names
                .iter()
                .map(|(index, text)| {
                    let mut item = leb(u64::from(*index));
                    item.extend(name(text));
                    item
                })
                .collect::<Vec<_>>(),
        );
        let mut payload = name("name");
        payload.push(1);
        payload.extend(leb(map.len() as u64));
        payload.extend(map);
        section(0, &payload)
    }
    pub fn words(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }
}

fn crc_bytes() -> Vec<u8> {
    raw::words(&wasm_constants::crc_table(0xedb8_8320, true))
}

fn custom(name: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = raw::name(name);
    body.extend(payload);
    raw::section(0, &body)
}

fn features(count: usize) -> Vec<u8> {
    let items = (0..count)
        .map(|index| [vec![b'+'], raw::name(&format!("f{index:02}"))].concat())
        .collect::<Vec<_>>();
    raw::vector(&items)
}

fn producers_section(field: &str, values: &[&str]) -> Vec<u8> {
    let values = values
        .iter()
        .map(|value| [raw::name(value), raw::name("1")].concat())
        .collect::<Vec<_>>();
    custom(
        "producers",
        &raw::vector(&[[raw::name(field), raw::vector(&values)].concat()]),
    )
}

fn omission_lines(report: &Value) -> Vec<String> {
    report["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn load_identifies_a_module_once_and_pages_from_the_kept_report() {
    let root = tempfile::tempdir().unwrap();
    let bytes = std::fs::read(fixtures().join("rust-wasm-bindgen.wasm")).unwrap();
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    std::fs::create_dir_all(root.path().join("blobs")).unwrap();
    std::fs::write(root.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
    let row = json!({"protocol_version":1,"artifact_id":"1","session_id":"1","navigation_id":"1","frame_id":"1",
        "parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":"https://example.test/m.wasm",
        "mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,
        "content_path":format!("blobs/{hash}.bin")});
    std::fs::write(root.path().join("manifest.jsonl"), format!("{row}\n")).unwrap();
    let running = AtomicBool::new(false);
    let first = load(root.path(), "1", 0, 1, &running).unwrap();
    assert_eq!(first["status"], "complete");
    assert_eq!(first["sha256"], hash);
    // A later page comes from the kept report, so a request cancelled
    // before it starts still gets its page.
    let next = first["functions"]["suggestion_window"]["next_offset"].clone();
    if let Some(offset) = next.as_u64() {
        let page = load(root.path(), "1", offset as usize, 1, &AtomicBool::new(true)).unwrap();
        assert_eq!(page["functions"]["suggestion_window"]["offset"], offset);
        assert_eq!(page["summary"], first["summary"]);
    }
}
