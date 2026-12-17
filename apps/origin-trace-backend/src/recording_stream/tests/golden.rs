//! Streams written by another encoder: the Wasm flow model of
//! `tools/wasm-flow`, which writes the words the way the V8 recorder does and
//! runs real module bytes, so the instruction sequence it ran is the truth.
//! The vectors are its golden scenarios (one per emission site, wide
//! `br_table`, word boundaries, landing widths, random worlds, JSPI stacks),
//! exported by `vectors/export-wasm-flow.py`; and the programs of a second
//! generator and executor written for the review of this reader, which share
//! no code with it either (`vectors/review-wasm-generator.py`).
use super::{
    decode::decode,
    files::{Disk, StreamSpec},
    reader::open,
};
use sha2::{Digest, Sha256};

const VECTORS: &str = include_str!("vectors/wasm-flow-golden.txt");
const REVIEW_VECTORS: &str = include_str!("vectors/review-wasm.txt");

struct Vector {
    name: String,
    words: Vec<u64>,
    steps: Option<Vec<(u32, u32, u32)>>,
    count: usize,
    sha: Option<String>,
}

fn parse(text: &str) -> Vec<Vector> {
    let mut out: Vec<Vector> = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let (tag, rest) = line.split_once(' ').unwrap_or((line, ""));
        match tag {
            "scenario" => out.push(Vector {
                name: rest.to_string(),
                words: Vec::new(),
                steps: None,
                count: 0,
                sha: None,
            }),
            "words" => {
                out.last_mut().unwrap().words = rest
                    .split(' ')
                    .map(|w| u64::from_str_radix(w, 16).unwrap())
                    .collect();
            }
            "steps" => {
                let steps: Vec<(u32, u32, u32)> = rest
                    .split(' ')
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        let mut p = s.split('.').map(|n| n.parse::<u32>().unwrap());
                        (p.next().unwrap(), p.next().unwrap(), p.next().unwrap())
                    })
                    .collect();
                let last = out.last_mut().unwrap();
                last.count = steps.len();
                last.steps = Some(steps);
            }
            "count" => out.last_mut().unwrap().count = rest.parse().unwrap(),
            "sha256" => out.last_mut().unwrap().sha = Some(rest.to_string()),
            other => panic!("unknown vector line {other}"),
        }
    }
    out
}

fn vectors() -> Vec<Vector> {
    let mut all = parse(VECTORS);
    all.extend(parse(REVIEW_VECTORS));
    all
}

#[test]
fn the_models_streams_decode_to_what_the_model_ran() {
    let vectors = vectors();
    assert!(vectors.len() >= 250, "{} scenarios", vectors.len());
    for v in &vectors {
        let got = decode(v.words.clone());
        assert!(got.is_end(), "{}: ended with {:?}", v.name, got.status);
        assert_eq!(
            got.frames_left, got.stand_ins,
            "{}: frames are left",
            v.name
        );
        assert_eq!(
            got.steps.len(),
            v.count,
            "{}: the instruction count",
            v.name
        );
        match (&v.steps, &v.sha) {
            (Some(steps), _) => {
                if let Some(at) = got.steps.iter().zip(steps).position(|(a, b)| a != b) {
                    panic!(
                        "{}: first difference at step {at}: {:?} against {:?}",
                        v.name, got.steps[at], steps[at]
                    );
                }
            }
            (None, Some(sha)) => {
                let text: String = got
                    .steps
                    .iter()
                    .map(|(i, f, o)| format!("{i} {f} {o}\n"))
                    .collect();
                let digest = Sha256::digest(text.as_bytes());
                let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(&hex, sha, "{}: the instruction sequence", v.name);
            }
            _ => panic!("{}: a scenario without its steps", v.name),
        }
    }
}

/// The same streams through the files, the index and its checkpoints.
#[test]
fn the_models_streams_index_without_a_complaint() {
    for v in vectors().into_iter().filter(|v| v.words.len() < 3000) {
        let disk = Disk::new();
        disk.write(&[StreamSpec::new(1, v.words.clone(), "ended")], true);
        let reader = open(&disk, 1);
        let report = reader.build(None).unwrap();
        assert!(
            report.error.is_none() && report.drained,
            "{}: {:?}",
            v.name,
            report.error
        );
        assert_eq!(report.step, v.count as u64, "{}", v.name);
    }
}
