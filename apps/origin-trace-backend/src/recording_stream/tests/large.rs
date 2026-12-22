//! A stream of tens of megabytes made of the loop's own words repeated: the
//! reader indexes it in bounded memory, opens at any step by reading one
//! stretch, and counts what the loop did. The size is
//! `REB_LARGE_STREAM_MIB` (default 24, which spans two chunks); the contract's streams reach gigabytes
//! and the bound that matters, one chunk and the index, does not grow with it.
//!
//! The work runs in a child process of this test binary, so the peak memory
//! it reports is its own and not that of the other tests.
use super::{asm::Asm, files::Disk, reference::World, writer::header};
use crate::recording_stream::{
    code_cache::CodeCache,
    query::{Cursor, Detail},
    reader::{Place, StreamReader},
    source::{CHUNK_WORDS, Recording},
    walk::FuncKey,
};
use std::{
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

/// A branch word of 62 decisions that all say "taken".
const ALL_TAKEN: u64 = (1 << 62) | ((1 << 62) - 1);
const CHILD: &str = "REB_LARGE_STREAM_CHILD";

fn mib() -> u64 {
    std::env::var("REB_LARGE_STREAM_MIB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

/// The loop with no call in it: one decision per iteration, so one word
/// carries 62 iterations.
fn counted(n: i32) -> (Vec<u64>, Vec<(u32, u32, u32)>) {
    let bodies = [Asm::new()
        .const_(n)
        .lset(0)
        .loop_()
        .lget(0)
        .const_(1)
        .sub()
        .lset(0)
        .lget(0)
        .br_if(0)
        .end()];
    let mut w = World::new();
    let m = w.module(0, &bodies, 0);
    let i = w.instance(m, Vec::new());
    let _ = w.call_export(i, 0);
    w.finish()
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

#[test]
fn a_large_stream_is_indexed_in_bounded_memory_and_opens_at_any_step_quickly() {
    if std::env::var(CHILD).is_ok() {
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "recording_stream::tests::large::the_large_stream_work",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "the large stream work failed:\n{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let peak: u64 = text
        .lines()
        .find_map(|l| l.strip_prefix("PEAK_RSS_BYTES="))
        .expect("the work reports its peak memory")
        .trim()
        .parse()
        .unwrap();
    let stream_bytes = mib() << 20;
    // One chunk (16 MiB), the walker, the index and the test binary itself:
    // far below the stream when the stream is large, and independent of it.
    let bound: u64 = 160 << 20;
    println!("{text}");
    assert!(
        peak < bound,
        "peak memory {} MiB for a stream of {} MiB",
        peak >> 20,
        stream_bytes >> 20
    );
}

#[test]
#[ignore = "run by a_large_stream_is_indexed_in_bounded_memory_and_opens_at_any_step_quickly"]
fn the_large_stream_work() {
    let (small, truth) = counted(1_000);
    let (_, longer) = counted(1_001);
    let per_iteration = (longer.len() - truth.len()) as u64;
    // The longest run of all-taken words is the loop's steady state.
    let (mut best, mut at) = (0usize, 0usize);
    let mut run = 0usize;
    for (i, w) in small.iter().enumerate() {
        run = if *w == ALL_TAKEN { run + 1 } else { 0 };
        if run > best {
            (best, at) = (run, i + 1 - run);
        }
    }
    assert!(best >= 4, "the loop's words: {small:x?}");
    let (head, tail) = (&small[..at], &small[at + best..]);
    // The loop's words, each followed by an event record: a stream that is
    // mostly records is cheap to walk and long, and every event is a place to
    // find again. The head and the tail are the executor's own words.
    const GROUP: u64 = 1 + 41;
    let target = mib() * (1 << 20) / 8;
    let groups = (target / GROUP).max(best as u64 + 2);
    let h = head.len() as u64;
    let total = h + groups * GROUP + tail.len() as u64;
    let word_at = |i: u64| -> u64 {
        if i < h {
            return head[i as usize];
        }
        let inside = i - h;
        if inside >= groups * GROUP {
            // The `stream_end` names its own index, the one word that moved.
            return if i + 1 == total {
                total - 2
            } else {
                tail[(inside - groups * GROUP) as usize]
            };
        }
        let (group, p) = (inside / GROUP, inside % GROUP);
        match p {
            0 => ALL_TAKEN,
            1 => header(0x03, 40, 0),
            // The words of `event(501, group)`, made without a vector.
            _ => match p - 2 {
                0 => 3 << 32 | 9 << 48,
                2 => group,
                3 => 5_000 + group,
                5 => 501 | 7 << 32,
                _ => 0,
            },
        }
    };
    let extra_iterations = 62 * (groups - best as u64);
    let expected_steps = truth.len() as u64 + per_iteration * extra_iterations;
    // Where the loop's period starts, and the instructions of one period.
    let b = per_iteration as usize;
    let pre = (0..truth.len() - 2 * b)
        .find(|&p| truth[p..p + b] == truth[p + b..p + 2 * b])
        .expect("a loop has a steady state");

    let disk = Disk::new();
    let entry = disk.write_generated(1, total, "ended", word_at);
    disk.write_manifest(serde_json::Value::Array(vec![entry]), true);
    assert!(total > CHUNK_WORDS, "the stream spans several chunks");
    let base = peak_rss();

    let recording = Recording::open(disk.session()).unwrap().unwrap();
    let reader =
        StreamReader::open(&recording, disk.session(), 1, Arc::new(CodeCache::new())).unwrap();
    let began = Instant::now();
    let report = reader.build(None).unwrap();
    let indexed_in = began.elapsed();
    assert!(report.reached_end && report.error.is_none(), "{report:?}");
    let progress = reader.progress().unwrap();
    assert!(progress.complete);
    assert_eq!(progress.words, total);
    assert_eq!(progress.indexed_steps, expected_steps);
    assert!(progress.checkpoints > 2, "{progress:?}");
    let verdict = reader.verdict(None).unwrap();
    assert!(verdict.whole, "{verdict:#?}");

    // Opening at any step reads one stretch, however far into the stream.
    let steady_end = expected_steps - (truth.len() - pre) as u64 + pre as u64 - 3 * b as u64;
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut slowest = Duration::ZERO;
    for _ in 0..40 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let s = pre as u64 + (seed >> 11) % (steady_end - pre as u64);
        let began = Instant::now();
        let page = reader
            .steps(
                Place::Step(s),
                0,
                Detail::Instruction,
                6,
                Duration::from_secs(60),
            )
            .unwrap();
        slowest = slowest.max(began.elapsed());
        assert!(!page.budget_exhausted);
        assert_eq!(page.items.len(), 6, "at step {s}");
        for (k, item) in page.items.iter().enumerate() {
            let want = truth[pre + ((s - pre as u64) as usize + k) % b];
            assert_eq!(item.step, s + k as u64);
            assert_eq!(
                (
                    item.instance.unwrap(),
                    item.function.function.unwrap_or(0),
                    item.offset.unwrap()
                ),
                want,
                "step {} of {total} words",
                s + k as u64
            );
        }
    }
    // The end of the stream, read backward, is the tail of the executor's run.
    let back = reader
        .steps_before(
            Cursor {
                step: expected_steps,
                skip: 0,
            },
            Detail::Instruction,
            4,
            Duration::from_secs(60),
        )
        .unwrap();
    let last: Vec<_> = back
        .items
        .iter()
        .map(|i| {
            (
                i.instance.unwrap(),
                i.function.function.unwrap_or(0),
                i.offset.unwrap(),
            )
        })
        .collect();
    assert_eq!(last, truth[truth.len() - last.len()..]);
    // Events anywhere in the stream are found again with the frames around
    // them, in the order they were written.
    let mut before = 0u64;
    let mut slowest_locate = Duration::ZERO;
    for g in [0, 1, groups / 3, groups / 2, groups - 2, groups - 1] {
        let began = Instant::now();
        let at = reader
            .locate(501, g)
            .unwrap()
            .expect("an event of the stream");
        slowest_locate = slowest_locate.max(began.elapsed());
        assert_eq!(at.event.sequence, g);
        assert_eq!(at.stack.len(), 1, "the loop's frame stands at event {g}");
        assert!(
            g == 0 || at.step > before,
            "event {g} at {} after {before}",
            at.step
        );
        before = at.step;
    }
    assert!(reader.locate(501, groups).unwrap().is_none());
    // What the loop did: its back edge was taken once per iteration but one.
    let summary = reader
        .function_summary(
            FuncKey {
                wasm: true,
                id: 1,
                func: 0,
            },
            8,
        )
        .unwrap()
        .expect("the loop's function");
    let taken: u64 = summary
        .branches
        .iter()
        .flat_map(|b| b.outcomes.iter())
        .filter(|(o, _)| *o == 1)
        .map(|(_, n)| n)
        .sum();
    assert_eq!(taken, 999 + extra_iterations);
    println!(
        "WORDS={total} STEPS={expected_steps} INDEX_SECONDS={:.2} SLOWEST_JUMP_MS={} SLOWEST_LOCATE_MS={} CHECKPOINTS={} BASE_RSS={} ",
        indexed_in.as_secs_f64(),
        slowest.as_millis(),
        slowest_locate.as_millis(),
        progress.checkpoints,
        base >> 20
    );
    println!("PEAK_RSS_BYTES={}", peak_rss());
    assert!(slowest < Duration::from_secs(10), "a jump took {slowest:?}");
}
