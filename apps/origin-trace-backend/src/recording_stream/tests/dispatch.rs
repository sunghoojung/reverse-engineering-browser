//! Whether the recording alone names an interpreter's dispatcher and the exact
//! order of its handlers.
//!
//! V8 patch 0032 records one small interpreter per way of choosing a handler
//! and leaves, beside each stream, `dispatch.txt`: the numbers that ran, in
//! order, from an executor in C++ that never saw the recording. The test asks
//! the reader for the likeliest dispatcher and for what it chose, and compares
//! the two lists number by number. The reader is told nothing: not the shape,
//! not the function, not how many handlers there are.
//!
//! A handler is matched to a number by where it stands, not by how often it
//! ran: `/*op3*/` stands before the text of number 3's handler.
use crate::recording_stream::{
    code_cache::CodeCache,
    dispatch::{Choice, Dispatcher},
    reader::StreamReader,
    registry::blob_bytes,
    source::Recording,
    walk::FuncKey,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::Arc,
    time::Duration,
};

const BUDGET: Duration = Duration::from_secs(60);

fn key_of(d: &Dispatcher) -> FuncKey {
    FuncKey {
        wasm: d.function.kind == "wasm",
        id: d.function.id,
        func: d.function.function,
    }
}

/// The whole sequence, read `page` choices at a time.
fn sequence(reader: &StreamReader, d: &Dispatcher, page: usize) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    let mut after = None;
    loop {
        let got = reader
            .dispatch_sequence(key_of(d), d.offset, after, page, BUDGET)
            .unwrap();
        out.extend(got.choices);
        if got.exhausted {
            return out;
        }
        assert_ne!(got.next_after_step, after, "a page goes on from its place");
        after = got.next_after_step;
    }
}

/// The marker of a handler: the last `/*name*/` at or before its text.
fn marker(text: &str, position: u32) -> String {
    let before = &text[..(position as usize).min(text.len())];
    before
        .rfind("/*")
        .and_then(|at| before[at + 2..].split("*/").next())
        .unwrap_or("none")
        .to_string()
}

/// What each number's handler is called in the reader's answer.
fn expected(shape: &str, op: u32) -> Option<String> {
    match shape {
        // One function text serves four numbers.
        "factory" if (2..=5).contains(&op) => Some("op2".into()),
        // Number 10 is a function of V8's own.
        "builtin" if op == 10 => None,
        _ => Some(format!("op{op}")),
    }
}

/// The name of every handler of the candidate, by its identifier.
fn names(reader: &StreamReader, shape: &str, d: &Dispatcher) -> Vec<(String, String)> {
    let registry = reader.registry().unwrap();
    let mut places: Vec<u32> = d.handlers.iter().filter_map(|h| h.offset).collect();
    places.sort_unstable();
    d.handlers
        .iter()
        .map(|h| {
            let name = if shape == "wasm-br-table" {
                // The module's handlers stand in the order of their numbers.
                format!(
                    "op{}",
                    places.iter().position(|p| Some(*p) == h.offset).unwrap()
                )
            } else if shape == "wasm-call-indirect" {
                format!("op{}", h.function.as_ref().unwrap().function)
            } else {
                let own = h.function.as_ref().unwrap_or(&d.function);
                let script = registry.script(own.script_id.unwrap()).unwrap();
                let info = registry.blob(script.blob).unwrap();
                let text = blob_bytes(&reader.files, info, 1 << 20).unwrap();
                let position = h.source_position.or(own.source_start).unwrap();
                marker(std::str::from_utf8(&text).unwrap(), position)
            };
            (h.handler.clone(), name)
        })
        .collect()
}

struct Case {
    shape: String,
    truth: Vec<(u32, u32)>,
    _scratch: tempfile::TempDir,
    reader: StreamReader,
}

/// A folder V8's tests left. One without `dispatch.txt` holds some other
/// program, whose shape is empty.
fn open_case(folder: &Path) -> Option<Case> {
    let truth = fs::read_to_string(folder.join("dispatch.txt")).unwrap_or_default();
    let name = folder.file_name()?.to_str()?;
    if !folder.join("streams").is_dir() {
        return None;
    }
    let name = name.strip_prefix("dispatch-").unwrap_or("");
    let scratch = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(folder, scratch.path().join("recording")).unwrap();
    let recording = Recording::open(scratch.path()).unwrap().unwrap();
    let reader =
        StreamReader::open(&recording, scratch.path(), 1, Arc::new(CodeCache::new())).unwrap();
    // Many checkpoints, so that a read crosses them and pages begin at them.
    reader.set_checkpoint_interval(256);
    let built = reader.build(None).unwrap();
    assert!(built.error.is_none() && built.drained, "{name}: {built:?}");
    Some(Case {
        shape: name.to_string(),
        truth: truth
            .lines()
            .map(|line| {
                let mut parts = line.split(' ').map(|p| p.parse().unwrap());
                (parts.next().unwrap(), parts.next().unwrap())
            })
            .collect(),
        _scratch: scratch,
        reader,
    })
}

fn check(case: &Case) -> Result<String, String> {
    let (shape, reader) = (case.shape.as_str(), &case.reader);
    let found = reader.dispatchers(5).unwrap();
    let list = |found: &[Dispatcher]| {
        found
            .iter()
            .map(|d| {
                format!(
                    "{} {}:{}@{} chose {} times between {} (like {}) score {}",
                    d.form,
                    d.function.kind,
                    d.function.id,
                    d.offset,
                    d.executions,
                    d.handler_count,
                    d.effective_handlers,
                    d.score
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    if case.truth.is_empty() {
        return Ok(format!("no interpreter; candidates: {}", list(&found)));
    }
    let Some(best) = found.first() else {
        return Err("no candidate".into());
    };
    let got = sequence(reader, best, 100);
    let whole = sequence(reader, best, 1000);
    if got.iter().map(|c| c.step).ne(whole.iter().map(|c| c.step)) {
        return Err("pages of 100 and of 1000 differ".into());
    }
    let names = names(reader, shape, best);
    let depths: BTreeSet<u32> = got.iter().map(|c| c.depth).collect();
    let depths: Vec<u32> = depths.into_iter().collect();
    let read: Vec<(Option<String>, u32)> = got
        .iter()
        .map(|c| {
            let name = c.handler.as_ref().map(|h| {
                names
                    .iter()
                    .find(|(id, _)| id == h)
                    .map_or_else(|| format!("unlisted {h}"), |(_, n)| n.clone())
            });
            (
                name,
                depths.iter().position(|d| *d == c.depth).unwrap() as u32,
            )
        })
        .collect();
    let want: Vec<(Option<String>, u32)> = case
        .truth
        .iter()
        .map(|(op, depth)| (expected(shape, *op), *depth))
        .collect();
    if read != want {
        let at = read
            .iter()
            .zip(&want)
            .position(|(a, b)| a != b)
            .unwrap_or(read.len().min(want.len()));
        return Err(format!(
            "{} choices read and {} ran; first difference at {at}: read {:?}, ran {:?}\n    candidates: {}\n    handlers: {names:?}",
            read.len(),
            want.len(),
            &read[at.min(read.len())..(at + 6).min(read.len())],
            &want[at.min(want.len())..(at + 6).min(want.len())],
            list(&found)
        ));
    }
    Ok(format!(
        "{} choices exact; candidates: {}",
        read.len(),
        list(&found)
    ))
}

/// The ranking counts from the index and the sequence walks the stream: for
/// every candidate of any program both must see the same choices.
fn counts_agree(case: &Case) -> usize {
    let found = case.reader.dispatchers(5).unwrap();
    for d in &found {
        let mut walked: BTreeMap<String, u64> = BTreeMap::new();
        for choice in sequence(&case.reader, d, 1000) {
            if let Some(handler) = choice.handler {
                *walked.entry(handler).or_default() += 1;
            }
        }
        assert_eq!(walked.len(), d.handler_count);
        assert_eq!(walked.values().sum::<u64>(), d.executions);
        for h in &d.handlers {
            assert_eq!(walked.get(&h.handler), Some(&h.count), "{}", h.handler);
        }
    }
    found.len()
}

#[test]
fn the_recordings_name_every_dispatcher_and_the_order_of_its_handlers() {
    let Some(dir) = std::env::var_os("REB_JS_STREAM_DIR").filter(|d| !d.is_empty()) else {
        eprintln!("REB_JS_STREAM_DIR is not set: no interpreter of V8's tests to read");
        return;
    };
    let mut folders: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    folders.sort();
    let all: Vec<Case> = folders.iter().filter_map(|f| open_case(f)).collect();
    let candidates: usize = all.iter().map(counts_agree).sum();
    eprintln!(
        "{} recordings, {candidates} candidates counted and walked alike",
        all.len()
    );
    let cases: Vec<&Case> = all.iter().filter(|c| !c.shape.is_empty()).collect();
    assert!(cases.len() >= 19, "{} interpreters recorded", cases.len());
    let mut failures = Vec::new();
    for case in cases {
        let result = check(case);
        // Handlers that call each other from places of their own have no one
        // place that chooses: the known limit, and it must stay known.
        let limit = case.shape == "chained";
        match result {
            Ok(said) if !limit => eprintln!("{}: {said}", case.shape),
            Ok(said) => failures.push(format!("{}: no longer a limit: {said}", case.shape)),
            Err(why) if limit => eprintln!("{} (known limit): {why}", case.shape),
            Err(why) => failures.push(format!("{}: {why}", case.shape)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
