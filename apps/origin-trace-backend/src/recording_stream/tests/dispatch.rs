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
use super::{
    dispatch_reads::{build_in_slices, runs, stands},
    dispatch_small::key_of,
    reader::all_steps,
};
use crate::recording_stream::{
    code_cache::CodeCache,
    dispatch::{Choice, Dispatcher, From, PageCursor},
    query::Detail,
    reader::StreamReader,
    registry::blob_bytes,
    source::Recording,
};
use std::{collections::BTreeMap, fs, path::Path, sync::Arc, time::Duration};

const BUDGET: Duration = Duration::from_secs(60);

/// The whole sequence, read `page` choices at a time.
fn sequence(reader: &StreamReader, d: &Dispatcher, page: usize) -> Vec<Choice> {
    let mut out: Vec<Choice> = Vec::new();
    let mut from = From::Start;
    loop {
        let got = reader
            .dispatch_sequence(key_of(d), d.offset, from, page, BUDGET)
            .unwrap();
        assert!(!got.choices.is_empty() || got.exhausted, "a page goes on");
        out.extend(got.choices);
        let Some(next) = got.next_cursor else {
            assert!(got.exhausted);
            return out;
        };
        from = From::Page(PageCursor::parse(&next).unwrap());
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
            } else if ["wasm-call-indirect", "wasm-tail-call"].contains(&shape) {
                format!("op{}", h.function.as_ref().unwrap().function.unwrap_or(0))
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
    _scratch: Vec<tempfile::TempDir>,
    reader: StreamReader,
    /// The same stream, its index built a slice of time after another.
    sliced: StreamReader,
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
    let open = || {
        let scratch = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(folder, scratch.path().join("recording")).unwrap();
        let recording = Recording::open(scratch.path()).unwrap().unwrap();
        let codes = Arc::new(CodeCache::new());
        let reader = StreamReader::open(&recording, scratch.path(), 1, codes).unwrap();
        (scratch, reader)
    };
    let (scratch, reader) = open();
    // Many checkpoints, so that a read crosses them and pages begin at them.
    reader.set_checkpoint_interval(256);
    let built = reader.build(None).unwrap();
    assert!(built.error.is_none() && built.drained, "{name}: {built:?}");
    let (other, sliced) = open();
    if !name.is_empty() {
        // A checkpoint in every word, wherever in it a choice ended.
        sliced.set_checkpoint_interval(1);
        build_in_slices(&sliced, Duration::from_millis(20));
    }
    Some(Case {
        shape: name.to_string(),
        truth: truth
            .lines()
            .map(|line| {
                let mut parts = line.split(' ').map(|p| p.parse().unwrap());
                (parts.next().unwrap(), parts.next().unwrap())
            })
            .collect(),
        _scratch: vec![scratch, other],
        reader,
        sliced,
    })
}

/// The frames on the stack when the interpreter of a shape first chooses: the
/// script and the function that holds the loop, with the function that takes one
/// step, or the export of the Wasm module, above them.
fn first_depth(shape: &str) -> u32 {
    match shape {
        "step" | "wasm-br-table" | "wasm-call-indirect" | "wasm-tail-call" => 3,
        _ => 2,
    }
}

fn check(case: &Case) -> Result<String, String> {
    let (shape, reader) = (case.shape.as_str(), &case.reader);
    let found = reader.dispatchers(5, BUDGET).unwrap().dispatchers;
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
    let read: Vec<(Option<String>, u32)> = got
        .iter()
        .map(|c| {
            let name = c.handler.as_ref().map(|h| {
                names
                    .iter()
                    .find(|(id, _)| id == h)
                    .map_or_else(|| format!("unlisted {h}"), |(_, n)| n.clone())
            });
            (name, c.depth)
        })
        .collect();
    let want: Vec<(Option<String>, u32)> = case
        .truth
        .iter()
        // A nested run stands on the handler that began it and its own loop.
        .map(|(op, depth)| (expected(shape, *op), first_depth(shape) + 2 * depth))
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
    // The same answers whatever slices the index was built in, and for the
    // reader of one site too.
    let again = case.sliced.dispatchers(5, BUDGET).unwrap().dispatchers;
    let same = |a: &Dispatcher, b: &Dispatcher| a.offset == b.offset && a.handlers == b.handlers;
    if found.len() != again.len() || !found.iter().zip(&again).all(|(a, b)| same(a, b)) {
        return Err(format!("built in slices it ranks {}", list(&again)));
    }
    for page in [100, 1000] {
        let steps = sequence(&case.sliced, best, page);
        if steps.iter().map(|c| c.step).ne(got.iter().map(|c| c.step)) {
            return Err(format!("built in slices it chose {} times", steps.len()));
        }
    }
    let (one, other) = (runs(reader, best), runs(&case.sliced, best));
    if one != other || one.len() < got.len() {
        return Err(format!(
            "its first instruction ran {} times, and {} built in slices",
            one.len(),
            other.len()
        ));
    }
    Ok(format!(
        "{} choices exact; candidates: {}",
        read.len(),
        list(&found)
    ))
}

/// The ranking counts from the index and the sequence walks the stream: for
/// every candidate of any program both must see the same choices, at the places
/// the list of executed instructions gives them. A call chooses once each time
/// it runs.
fn counts_agree(case: &Case) -> usize {
    let found = case.reader.dispatchers(5, BUDGET).unwrap().dispatchers;
    let steps = if found.is_empty() {
        Vec::new()
    } else {
        all_steps(&case.reader, Detail::Instruction, 1000)
    };
    for d in &found {
        let choices = sequence(&case.reader, d, 1000);
        stands(&steps, d, &choices, false);
        if d.form == "call" {
            assert_eq!(choices.len(), runs(&case.reader, d).len());
        }
        let mut walked: BTreeMap<String, u64> = BTreeMap::new();
        for choice in choices {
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
    assert!(cases.len() >= 20, "{} interpreters recorded", cases.len());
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
