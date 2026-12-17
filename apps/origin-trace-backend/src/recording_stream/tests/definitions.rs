//! What a stream's definitions cost the reader: a bound on the memory its
//! registry takes, the rule for an instance that continues in another
//! record, and what the index of a stream of nothing but definitions weighs.
use super::{
    asm::{Asm, build_module},
    decode::Collect,
    files::{Disk, StreamSpec},
    reader::open,
    writer::Writer,
};
use crate::recording_stream::{
    code_cache::CodeCache, error::Reason, registry::Registry, source::MemorySource, walk::Walker,
};
use std::sync::Arc;

/// A stream with one module and `count` instances of it, each with `imports`
/// host imports.
fn definitions(count: u32, imports: usize) -> Vec<u64> {
    let mut w = Writer::new();
    let bytes = build_module(imports as u32, &[Asm::new().const_(1).drop_()], 0).bytes;
    let module = w.module(&bytes);
    for _ in 0..count {
        w.instance(module, &vec![None; imports]);
    }
    w.end(2);
    w.finish()
}

fn walk(words: Vec<u64>, limit: u64) -> Result<(), crate::recording_stream::error::StreamError> {
    let codes = CodeCache::new();
    let mut registry = Registry::default();
    registry.limit = limit;
    let src = MemorySource(words);
    let mut walker = Walker::with_registry(&src, &codes, Arc::new(registry));
    let mut sink = Collect {
        steps: Vec::new(),
        outcomes: Vec::new(),
        turns: 1_000_000,
    };
    walker.run(&mut sink).map(|_| ())
}

#[test]
fn definitions_past_the_memory_budget_are_a_limit_of_the_reader() {
    let words = definitions(2_000, 4);
    walk(words.clone(), 0).unwrap();
    // 2,000 instances with 4 imports each take far less than the default and
    // more than a megabyte-free budget of 64 KiB.
    let error = walk(words, 64 << 10).unwrap_err();
    assert_eq!(error.reason, Reason::Limit, "{error:?}");
    assert!(error.message.contains("holds at most"), "{error:?}");
    assert!(error.pos.is_some(), "the refusal names the record");
}

#[test]
fn the_budget_counts_what_the_tables_hold() {
    let codes = CodeCache::new();
    let src = MemorySource(definitions(1_000, 8));
    let mut walker = Walker::new(&src, &codes);
    let mut sink = Collect {
        steps: Vec::new(),
        outcomes: Vec::new(),
        turns: 1_000_000,
    };
    walker.run(&mut sink).unwrap();
    let reg = &walker.reg;
    assert_eq!(reg.instances.len(), 1_000);
    assert_eq!(reg.imports, 8_000);
    let per_instance = std::mem::size_of::<crate::recording_stream::registry::InstanceInfo>()
        + 8 * std::mem::size_of::<crate::recording_stream::registry::Import>();
    assert!(reg.heap_bytes() >= 1_000 * per_instance as u64);
}

#[test]
fn an_instance_continues_in_another_record_only_after_a_full_one() {
    let bytes = build_module(300, &[Asm::new().const_(1).drop_()], 0).bytes;
    let make = |first: usize, second: Option<usize>| {
        let mut w = Writer::new();
        let module = w.module(&bytes);
        // The first record of instance 1 holds `first` imports, written by
        // hand so that the writer's own splitting does not decide.
        let host = vec![0u64; first];
        let mut record = vec![module as u64];
        record.extend_from_slice(&host);
        w.record(0x21, 1, &record);
        if let Some(n) = second {
            let mut again = vec![module as u64];
            again.extend(vec![0u64; n]);
            w.record(0x21, 1, &again);
        }
        w.end(2);
        w.finish()
    };
    // 254 imports and 46 more: one instance of 300.
    walk(make(254, Some(46)), 0).unwrap();
    // A record short of full is followed by a definition of the same number.
    for (first, second) in [(100, Some(46)), (0, Some(1)), (254, Some(0))] {
        let error = walk(make(first, second), 0).unwrap_err();
        assert_eq!(
            error.reason,
            Reason::Inconsistent,
            "{first} {second:?}: {error:?}"
        );
    }
}

#[test]
fn the_index_of_a_stream_of_definitions_weighs_a_few_times_the_stream() {
    // The worst stream for the index: records that only define. Each instance
    // takes 6 words in the stream (48 bytes) and a row in the index.
    let count = 50_000u32;
    let words = definitions(count, 4);
    let stream_bytes = words.len() as u64 * 8;
    let disk = Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = open(&disk, 1);
    // The tests open readers with a checkpoint every 8 words, to put a
    // checkpoint inside every construct; the cadence of a real index is what
    // the index weighs.
    reader.set_checkpoint_interval(crate::recording_stream::index::CHECKPOINT_WORDS);
    reader.build(None).unwrap();
    let verdict = reader.verdict(None).unwrap();
    assert!(verdict.whole, "{verdict:#?}");
    let index = disk.session().join("recording-index/1.sqlite");
    let mut size = std::fs::metadata(&index).unwrap().len();
    for suffix in ["-wal", "-shm", "-journal"] {
        let extra = disk
            .session()
            .join(format!("recording-index/1.sqlite{suffix}"));
        size += std::fs::metadata(extra).map_or(0, |m| m.len());
    }
    let ratio = size as f64 / stream_bytes as f64;
    println!("index {size} bytes for a stream of {stream_bytes} bytes: {ratio:.2}x");
    // Measured: about 1.03x at the default cadence (4.9x with a checkpoint
    // every 8 words, which is the cadence of the other tests). A change that
    // makes it far worse is a change to look at, not a number to move.
    assert!(ratio < 2.0, "the index weighs {ratio:.2} times the stream");
}

/// Peak resident memory of this process, in bytes.
fn peak_rss() -> u64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    // macOS reports bytes, Linux kibibytes.
    if cfg!(target_os = "macos") {
        usage.ru_maxrss as u64
    } else {
        usage.ru_maxrss as u64 * 1024
    }
}

/// How much memory a registry really takes against what `heap_bytes` says,
/// at a size that is slow to make: run alone with
/// `cargo test --lib registry_memory -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, run by hand"]
fn registry_memory_is_what_heap_bytes_says() {
    let count = 1_000_000u32;
    let words = definitions(count, 4);
    let before = peak_rss();
    let codes = CodeCache::new();
    let src = MemorySource(words);
    let mut walker = Walker::new(&src, &codes);
    let mut sink = Collect {
        steps: Vec::new(),
        outcomes: Vec::new(),
        turns: 10_000_000,
    };
    walker.run(&mut sink).unwrap();
    let grown = peak_rss() - before;
    let said = walker.reg.heap_bytes();
    println!(
        "{count} instances with 4 imports: heap_bytes {} MiB, the process grew by {} MiB",
        said >> 20,
        grown >> 20
    );
    // The walk holds the stream's words too (48 MiB here), which is the
    // part of the growth that is not the registry.
    assert!(grown < 3 * said + (64 << 20), "the estimate is too low");
}
