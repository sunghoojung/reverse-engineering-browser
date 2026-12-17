//! Streams dumped by the V8 cctests of the Wasm flow patch: a bare `<name>.words`
//! file (the isolate's finished words, each as 8 bytes, least significant
//! first, from `stream_begin` to `stream_end`) and the wire bytes of each of
//! its modules in `<name>.module<i>.wasm`. The reader opens such a file
//! through the same path as a recording: the words go in as the one chunk
//! stream of a recording, and the module files are checked against the
//! digests the stream carries.
//!
//! With `REB_WASM_FLOW_DUMP_DIR` set to a folder the cctests wrote, the second
//! test opens every stream in it; otherwise it has nothing to open and says so.
use super::{
    asm::{Asm, build_module},
    files::{Disk, StreamSpec},
    jspi::Rig,
    reader::open,
    writer::Writer,
};
use crate::recording_stream::words::{Word, classify, kind};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// What the cctests write for one scenario, read back.
struct Dump {
    words: Vec<u64>,
    modules: Vec<Vec<u8>>,
}

fn read_dump(dir: &Path, name: &str) -> Dump {
    let bytes = fs::read(dir.join(format!("{name}.words"))).unwrap();
    assert_eq!(bytes.len() % 8, 0, "{name}.words holds whole words");
    let words = bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|w| u64::from_le_bytes(*w))
        .collect();
    let mut modules = Vec::new();
    while let Ok(m) = fs::read(dir.join(format!("{name}.module{}.wasm", modules.len()))) {
        modules.push(m);
    }
    Dump { words, modules }
}

/// The SHA-256 each `wasm_module` record of the stream names, in order.
fn module_digests(words: &[u64]) -> Vec<[u8; 32]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        match classify(words[i]) {
            Word::Header(h) => {
                if h.kind == kind::WASM_MODULE {
                    let mut digest = [0u8; 32];
                    for (n, word) in words[i + 1..i + 5].iter().enumerate() {
                        digest[n * 8..n * 8 + 8].copy_from_slice(&word.to_le_bytes());
                    }
                    out.push(digest);
                }
                i += 1 + h.count as usize;
            }
            _ => i += 1,
        }
    }
    out
}

/// Opens one dumped stream as a recording and checks what the reader says.
fn check(name: &str, dump: &Dump) -> u64 {
    let digests = module_digests(&dump.words);
    assert_eq!(
        digests.len(),
        dump.modules.len(),
        "{name}: a file per module"
    );
    for (i, (bytes, digest)) in dump.modules.iter().zip(&digests).enumerate() {
        let actual: [u8; 32] = Sha256::digest(bytes).into();
        assert_eq!(
            &actual, digest,
            "{name}: module {i} is the module the stream names"
        );
    }
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, dump.words.clone(), "ended")], true);
    let reader = open(&disk, 1);
    let report = reader.build(None).unwrap();
    assert!(
        report.error.is_none() && report.drained,
        "{name}: {:?}",
        report.error
    );
    let verdict = reader.verdict(None).unwrap();
    let bits = verdict.coverage.as_ref().map(|c| c.bits);
    if bits == Some(3) {
        assert!(verdict.whole, "{name}: {verdict:#?}");
    } else {
        // The Wasm lane alone covers Wasm only (`stream_begin` coverage 2):
        // JavaScript could run unrecorded, which is condition 3 and nothing
        // else. Every other condition holds.
        let failing: Vec<u8> = verdict
            .conditions
            .iter()
            .filter(|c| c.state != "pass")
            .map(|c| c.number)
            .collect();
        assert_eq!(failing, [3], "{name}: {verdict:#?}");
    }
    report.step
}

#[test]
fn a_bare_words_file_and_its_module_files_open_through_the_reader() {
    // A dump written the way the cctests write one, from a stream of this
    // reader's test writer.
    let bodies = [Asm::new().call(0).const_(1).drop_()];
    let bytes = build_module(1, &bodies, 0).bytes;
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.returned();
    r.w.end(2);
    let steps = 4;
    let words = r.words();
    let dir = tempfile::tempdir().unwrap();
    let flat: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    fs::write(dir.path().join("scenario.words"), flat).unwrap();
    fs::write(dir.path().join("scenario.module0.wasm"), &bytes).unwrap();
    let dump = read_dump(dir.path(), "scenario");
    assert_eq!(dump.words, words);
    assert_eq!(check("scenario", &dump), steps);
    // A module file that is not the module the stream names is noticed.
    fs::write(dir.path().join("scenario.module0.wasm"), b"\0asm\x01\0\0\0").unwrap();
    let dump = read_dump(dir.path(), "scenario");
    let digests = module_digests(&dump.words);
    let actual: [u8; 32] = Sha256::digest(&dump.modules[0]).into();
    assert_ne!(actual, digests[0]);
    let _ = Writer::bare;
}

#[test]
fn the_streams_v8_dumped_are_whole() {
    let Ok(dir) = std::env::var("REB_WASM_FLOW_DUMP_DIR") else {
        eprintln!("REB_WASM_FLOW_DUMP_DIR is not set: no dumped stream to open");
        return;
    };
    let dir = Path::new(&dir);
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().into_string().ok()?;
            name.strip_suffix(".words").map(str::to_string)
        })
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no .words file in {}", dir.display());
    for name in &names {
        let steps = check(name, &read_dump(dir, name));
        eprintln!("{name}: {steps} steps");
    }
}
