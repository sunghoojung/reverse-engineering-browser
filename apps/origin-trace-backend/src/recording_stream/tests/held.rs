//! What `reb-recording-verify` says a stream did not keep, against this
//! reader, and the fixed sample of a version 1 stream.
//!
//! The verifier does not decode: it only knows which words of an outside input
//! record are raw. With `REB_RECORDING_VERIFY` naming a built one, every
//! stream here is given to both, and the two counts must be the same. With
//! `REB_JS_STREAM_DIR` set to the folder V8's cctests wrote, that is every
//! stream V8 itself wrote (`tools/read-v8-recordings.sh`).
use super::{
    files::{Disk, StreamSpec},
    inputs::{UNDEF, int, not_kept, obj, stream_with_marks},
    inputs_rules::{entity_stream, other_write},
    light::light_words,
    reader::open,
};
use crate::recording_stream::{
    index::CHECKPOINT_WORDS,
    words::{Word, classify, kind},
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

/// A stream V8 wrote for the owned program of the V8 test
/// `javascript-and-wasm-in-both-directions` under `--reb-recording`, with its
/// clock readings set to 0. Those are the only words that differ between two
/// runs and between x64 and arm64.
const SAMPLE: &[u8] = include_bytes!("vectors/v8-version1-stream.words");
const SAMPLE_CASE: &str = "javascript-and-wasm-in-both-directions";

fn words(bytes: &[u8]) -> Vec<u64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|word| u64::from_le_bytes(*word))
        .collect()
}

/// The words of one stream of a folder a cctest left, in the order of its
/// chunk files.
fn dumped(stream: &Path) -> Vec<u64> {
    let chunks = fs::read_dir(stream).unwrap().count();
    (0..chunks)
        .flat_map(|number| {
            let file = fs::read(stream.join(format!("{number}.rebr"))).unwrap();
            words(&file[64..])
        })
        .collect()
}

/// The words with what differs between two runs or two builds set to 0: the
/// clock readings of `stream_begin`, `time` and `task_begin`, and the digest of
/// the recorder's sources, which changes with every patch of the recorder.
fn without_clocks_and_digest(mut words: Vec<u64>) -> Vec<u64> {
    let mut at = 0;
    while at < words.len() {
        let Word::Header(header) = classify(words[at]) else {
            at += 1;
            continue;
        };
        if matches!(
            header.kind,
            kind::STREAM_BEGIN | kind::TIME | kind::TASK_BEGIN
        ) && at + 1 < words.len()
        {
            words[at + 1] = 0;
        }
        if header.kind == kind::STREAM_BEGIN && at + 3 < words.len() {
            words[at + 3] &= 0xffff_ffff;
        }
        at += 1 + usize::from(header.count);
    }
    words
}

/// What is not held, by the verifier's names, counted by the reader.
fn read_by_reader(disk: &Disk) -> BTreeMap<String, u64> {
    let reader = open(disk, 1);
    // As the app does. `open` takes a checkpoint every 8 words, and each holds
    // the whole stack: 10 GB for V8's recording of a full one.
    reader.set_checkpoint_interval(CHECKPOINT_WORDS);
    reader.build(None).unwrap();
    let verdict = reader.verdict(None).unwrap();
    let inputs = serde_json::to_value(&verdict.inputs).unwrap();
    let mut held: BTreeMap<String, u64> = inputs["marks_by_reason"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, count)| (name.clone(), count.as_u64().unwrap()))
        .collect();
    for (name, field) in [
        ("content_not_described", "entities_not_described"),
        ("own_properties_not_kept", "own_properties_not_kept"),
        ("shared_memory", "shared_buffers"),
        ("crossings_dropped", "crossings_dropped"),
    ] {
        held.insert(name.to_owned(), inputs[field].as_u64().unwrap());
    }
    held.retain(|_, count| *count > 0);
    held
}

/// The same from the verifier's report, when one was built.
fn read_by_verifier(disk: &Disk) -> Option<(BTreeMap<String, u64>, Value)> {
    let tool = std::env::var("REB_RECORDING_VERIFY").ok()?;
    let out = std::process::Command::new(tool)
        .arg("--json")
        .arg(disk.session().join("recording"))
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut held = BTreeMap::new();
    for mark in report["streams"][0]["not_held"].as_array().unwrap() {
        *held
            .entry(mark["what"].as_str().unwrap().to_owned())
            .or_default() += mark["count"].as_u64().unwrap();
    }
    Some((held, report))
}

/// Whether the two agree on one stream; None without a verifier.
fn disagreement(words: Vec<u64>) -> Option<String> {
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let (verifier, report) = read_by_verifier(&disk)?;
    let reader = read_by_reader(&disk);
    (reader != verifier)
        .then(|| format!("the reader counts {reader:?}, the verifier {verifier:?}: {report}"))
}

#[test]
fn the_verifier_and_the_reader_count_the_same_marks() {
    if std::env::var_os("REB_RECORDING_VERIFY").is_none() {
        eprintln!("REB_RECORDING_VERIFY is not set: the verifier is not compared");
        return;
    }
    let mut streams = vec![light_words(&[]), light_words(&[1, 4, 5, 6, 7, 8, 9])];
    streams.push(stream_with_marks(7, &[2, 3, 4, 4]));
    streams.push(entity_stream(4, 0x20, &[]));
    for reason in [4, 6] {
        let data = not_kept(reason, 1);
        streams.push(other_write(&[UNDEF, int(2), data]));
        streams.push(other_write(&[UNDEF, data]));
        streams.push(other_write(&[obj(3, 1), int(2), data]));
    }
    for words in streams {
        assert_eq!(disagreement(words), None);
    }
}

#[test]
fn the_verifier_and_the_reader_count_the_same_marks_in_what_v8_wrote() {
    let (Some(dir), Some(_)) = (
        std::env::var_os("REB_JS_STREAM_DIR").filter(|d| !d.is_empty()),
        std::env::var_os("REB_RECORDING_VERIFY"),
    ) else {
        eprintln!("REB_JS_STREAM_DIR or REB_RECORDING_VERIFY is not set: nothing to compare");
        return;
    };
    let (mut streams, mut marked, mut differ) = (0, 0, Vec::new());
    for case in fs::read_dir(dir).unwrap() {
        let case = case.unwrap().path();
        let Ok(numbers) = fs::read_dir(case.join("streams")) else {
            continue;
        };
        for number in numbers {
            let words = dumped(&number.unwrap().path());
            let disk = Disk::new();
            disk.write(&[StreamSpec::new(1, words.clone(), "ended")], true);
            streams += 1;
            marked += usize::from(!read_by_reader(&disk).is_empty());
            if let Some(difference) = disagreement(words) {
                differ.push(format!("{}: {difference}", case.display()));
            }
        }
    }
    eprintln!("{streams} streams compared, {marked} of them with something not held");
    assert!(streams > 0 && marked > 0, "nothing to compare");
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

#[test]
fn the_fixed_sample_of_a_version_1_stream_is_whole() {
    assert_eq!(SAMPLE.len() % 8, 0);
    let sample = words(SAMPLE);
    assert_eq!(sample[0] & 0xffff_ffff_ffff, 1, "version 1");
    assert_eq!(without_clocks_and_digest(sample.clone()), sample);
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, sample, "ended")], true);
    let reader = open(&disk, 1);
    let report = reader.build(None).unwrap();
    assert!(report.error.is_none(), "{:?}", report.error);
    let verdict = reader.verdict(None).unwrap();
    assert!(verdict.whole && verdict.inputs.held, "{verdict:#?}");
}

/// Byte for byte, but for the clocks and the digest of the sources: what this
/// V8 writes under `--reb-recording` for the owned program is what it wrote
/// when the sample was taken. A change of the V8 pin
/// or of what a version 1 stream holds changes it. When the change is meant,
/// `REB_V8_SAMPLE_OUT` names a file to write the new sample to.
#[test]
fn v8_still_writes_the_fixed_sample_byte_for_byte() {
    let Some(dir) = std::env::var_os("REB_JS_STREAM_DIR").filter(|d| !d.is_empty()) else {
        eprintln!("REB_JS_STREAM_DIR is not set: no stream of V8's to compare");
        return;
    };
    let written =
        without_clocks_and_digest(dumped(&Path::new(&dir).join(SAMPLE_CASE).join("streams/1")));
    let sample = words(SAMPLE);
    let first = written.iter().zip(&sample).position(|(a, b)| a != b);
    let bytes: Vec<u8> = written.iter().flat_map(|w| w.to_le_bytes()).collect();
    if let Some(out) = std::env::var_os("REB_V8_SAMPLE_OUT").filter(|out| !out.is_empty()) {
        fs::write(out, &bytes).unwrap();
    }
    assert!(
        bytes == SAMPLE,
        "V8 wrote {} words and the sample has {}; the first that differs is {first:?}",
        written.len(),
        sample.len()
    );
}
