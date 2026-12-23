//! Bounded work: every step the budget can stop, cancellation of
//! adversarial inputs measured in thread CPU time, linear work on large
//! inputs, and no cached result for a cancelled comparison.
use super::super::report::compare;
use super::super::*;
use super::{TIE_A, TIE_B, bin, fixture_builds, report_with, row, rows, stop_in};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// One function reading `n` globals: first-use numbering must stay linear.
fn many_globals(n: usize, variant: i64) -> Vec<u8> {
    let mut global = b"\x7f\x00\x41".to_vec();
    global.extend(bin::sleb(variant));
    global.push(0x0b);
    let mut code = Vec::new();
    for index in 0..n {
        code.push(0x23);
        code.extend(bin::uleb(index as u64));
        code.push(0x1a);
    }
    bin::module(
        &[bin::VOID],
        &[0],
        &[bin::body(&code)],
        &vec![global; n],
        &[],
    )
}
/// `n` bodies of about 7.6 MB each: the deadline must stop inside a body.
fn big_bodies(n: usize, variant: i64) -> Vec<u8> {
    let mut code = vec![0x41];
    code.extend(bin::sleb(variant));
    for _ in 0..7_600_000 / 3 {
        code.extend([0x41, 0x00, 0x6a]);
    }
    let body = bin::body(&code);
    bin::module(&[bin::I32], &vec![0; n], &vec![body; n], &[], &[])
}
/// `n` near-identical functions of one signature.
fn similar(n: usize, variant: i64) -> Vec<u8> {
    let bodies = (0..n)
        .map(|i| {
            let mut code = Vec::new();
            for j in 0..1 + i % 5 {
                code.push(0x41);
                code.extend(bin::sleb(i as i64 * 3 + variant + j as i64));
                code.push(0x1a);
            }
            bin::body(&code)
        })
        .collect::<Vec<_>>();
    bin::module(&[bin::VOID], &vec![0; n], &bodies, &[], &[])
}
/// `n` functions of one shape, each with its own constant.
fn similar_shape(n: usize, variant: i64) -> Vec<u8> {
    let bodies = (0..n)
        .map(|i| {
            let mut code = vec![0x41];
            code.extend(bin::sleb(i as i64 * 3 + variant));
            code.push(0x1a);
            bin::body(&code)
        })
        .collect::<Vec<_>>();
    bin::module(&[bin::VOID], &vec![0; n], &bodies, &[], &[])
}
/// A call chain: function i calls i + 1, with a distinct constant in each.
fn chain(n: usize, variant: i64) -> Vec<u8> {
    let bodies = (0..n)
        .map(|i| {
            let mut code = vec![0x41];
            code.extend(bin::sleb(i as i64 * 7 + variant));
            code.push(0x1a);
            if i + 1 < n {
                code.push(0x10);
                code.extend(bin::uleb(i as u64 + 1));
            }
            bin::body(&code)
        })
        .collect::<Vec<_>>();
    bin::module(
        &[bin::VOID],
        &vec![0; n],
        &bodies,
        &[],
        &[bin::export("root", 0)],
    )
}

#[test]
fn a_structural_pass_the_budget_stops_keeps_no_pair() {
    // With room for one score, A0 sees B0 as its only candidate and A1 is
    // never scored, so a mutual best would be a guess.
    let report = report_with(
        TIE_A,
        TIE_B,
        Limits {
            max_comparisons: 1,
            ..Limits::DEFAULT
        },
    );
    assert_eq!(
        rows(&report),
        vec![
            row("unclassified", None, Some(0), None),
            row("unclassified", None, Some(1), None),
            row("unclassified", None, None, Some(0)),
        ]
    );
    assert!(!report.complete);
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("comparison limit")),
        "{:?}",
        report.omissions
    );
}

#[test]
fn a_function_outside_every_window_is_not_called_added() {
    // One A function and 70 B functions of its shape: A scores only its 64
    // nearest, and the other six must join the tie rather than look new.
    let a = similar_shape(1, 1);
    let b = similar_shape(70, 100);
    let report = compare(&a, &b, json!({}), json!({})).unwrap();
    assert!(report.complete, "{:?}", report.omissions);
    assert_eq!(report.groups, vec![(1, 70)]);
    assert!(report.rows.iter().all(|row| row.status == AMBIGUOUS));
}

#[test]
fn a_tight_comparison_cap_narrows_the_window_instead_of_stopping() {
    // 2,000 open functions of one signature with room for 8 scores each:
    // the pass scores 8 nearest candidates per function and finishes.
    let limits = Limits {
        max_comparisons: 16_000,
        ..Limits::DEFAULT
    };
    let (a, b) = (similar(2000, 1), similar(2000, 2));
    let report = compare_with(
        &a,
        &b,
        json!({}),
        json!({}),
        limits,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(report.complete, "{:?}", report.omissions);
    assert!(report.rows.iter().all(|row| row.status != UNCLASSIFIED));
    assert!(report.summary["comparisons"].as_u64().unwrap() <= 16_000);
}

#[test]
fn a_structural_pass_stopped_after_some_scores_keeps_no_pair() {
    // A0 is scored and would look like B0's only claimant; the pass stops
    // before A1, which ties it. Nothing from the pass may stand.
    let limits = Limits {
        stop_in: Some((STRUCTURAL, 1)),
        ..Limits::DEFAULT
    };
    let report = report_with(TIE_A, TIE_B, limits);
    assert!(
        report.rows.iter().all(|row| row.status == UNCLASSIFIED),
        "{:?}",
        rows(&report)
    );
}

#[test]
fn every_step_the_budget_stops_leaves_honest_unclassified_rows() {
    let builds = fixture_builds();
    let run = |step| {
        compare_with(
            &builds[0],
            &builds[1],
            json!({}),
            json!({}),
            stop_in(step),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    // Fingerprinting: nothing is compared, and nothing is called empty.
    let report = run(FINGERPRINTING);
    assert!(report.rows.iter().all(|row| row.status == UNCLASSIFIED));
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("Module A: 1 of its 9 functions")),
        "{:?}",
        report.omissions
    );
    assert!(
        !report
            .omissions
            .iter()
            .any(|o| o.contains("declares no functions"))
    );
    // Exact matching: no pass runs, so nothing is matched.
    let report = run(EXACT);
    assert!(report.rows.iter().all(|row| row.status == UNCLASSIFIED));
    // Propagation: exact matches stand; the step pair is left open.
    let found = rows(&run(PROPAGATION));
    assert!(found.contains(&row("identical", Some("identical"), Some(1), Some(2))));
    assert!(found.contains(&row("unclassified", None, Some(3), None)));
    // Structural: the checksum pair that only structure finds is not kept.
    let report = run(STRUCTURAL);
    let found = rows(&report);
    assert!(found.contains(&row("changed", Some("call_graph"), Some(3), Some(4))));
    assert!(found.contains(&row("unclassified", None, Some(8), None)));
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("structural matching step stopped")),
        "{:?}",
        report.omissions
    );
}

/// The CPU clock of the thread that reads it first, readable from any thread.
/// CPU time does not grow while a thread waits for a core, so a loaded
/// machine cannot stretch it as it stretches wall time.
#[derive(Clone, Copy)]
struct ThreadCpu(CpuClock);
#[cfg(target_os = "linux")]
type CpuClock = libc::clockid_t;
#[cfg(target_os = "macos")]
type CpuClock = libc::mach_port_t;

impl ThreadCpu {
    #[cfg(target_os = "linux")]
    fn current() -> Self {
        let mut clock = 0;
        // SAFETY: pthread_self names the calling thread, and the call writes
        // only `clock`.
        let status = unsafe { libc::pthread_getcpuclockid(libc::pthread_self(), &mut clock) };
        assert_eq!(status, 0);
        Self(clock)
    }
    #[cfg(target_os = "linux")]
    fn time(self) -> Duration {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the call writes only `now`.
        assert_eq!(unsafe { libc::clock_gettime(self.0, &mut now) }, 0);
        Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
    }
    #[cfg(target_os = "macos")]
    fn current() -> Self {
        // SAFETY: pthread_self names the calling thread; its port lives as
        // long as the thread does.
        Self(unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) })
    }
    #[cfg(target_os = "macos")]
    fn time(self) -> Duration {
        let mut info = std::mem::MaybeUninit::<libc::thread_basic_info>::zeroed();
        let mut count = libc::THREAD_BASIC_INFO_COUNT;
        // SAFETY: the call writes at most `count` words, the size of `info`.
        let status = unsafe {
            libc::thread_info(
                self.0,
                libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                info.as_mut_ptr().cast(),
                &mut count,
            )
        };
        assert_eq!(status, libc::KERN_SUCCESS);
        // SAFETY: thread_info filled it, and zeroed is valid for it anyway.
        let info = unsafe { info.assume_init() };
        let time = |t: libc::time_value_t| {
            Duration::from_secs(t.seconds as u64) + Duration::from_micros(t.microseconds as u64)
        };
        time(info.user_time) + time(info.system_time)
    }
}

#[test]
fn cancellation_stops_adversarial_inputs_promptly() {
    // Each of these once ran for many seconds after it was cancelled, before
    // cancellation was checked inside bodies and global numbering was made
    // linear. What is bounded is the comparing thread's CPU time from the
    // moment the flag is set to the comparison's return: it does not grow
    // while the thread waits for a core, so a loaded machine cannot fail it.
    // Each stops within milliseconds; with the flag ignored, the bodies and
    // similar inputs run on for seconds.
    let after = Duration::from_millis(250);
    let grace = Duration::from_millis(500);
    for (label, a, b) in [
        (
            "globals",
            many_globals(100_000, 1),
            many_globals(100_000, 2),
        ),
        ("bodies", big_bodies(2, 1), big_bodies(2, 2)),
        ("similar", similar(60_000, 1), similar(60_000, 2)),
    ] {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let comparing = ThreadCpu::current();
        // Returns the comparing thread's CPU time when it set the flag.
        let cancel = std::thread::spawn(move || {
            std::thread::sleep(after);
            let at = comparing.time();
            flag.store(true, Ordering::Relaxed);
            at
        });
        let result = compare_with(&a, &b, json!({}), json!({}), Limits::DEFAULT, &cancelled);
        let done = comparing.time();
        let at = cancel.join().unwrap();
        // Zero when the comparison returned before the flag was set.
        let ran = done.saturating_sub(at);
        assert!(
            ran < grace,
            "{label} ran {ran:?} of CPU after it was cancelled"
        );
        // A fast machine may finish an input; a cancelled one says so.
        match result {
            Ok(report) => assert!(report.complete, "{label}: {:?}", report.omissions),
            Err(error) => assert_eq!(error.status, 499, "{label}: {}", error.message),
        }
    }
}

#[test]
fn the_budget_is_checked_inside_one_long_body() {
    // The first check, before the body, passes; the next one falls inside
    // it, after CHECK_EVERY instructions, and stops it there.
    let bytes = big_bodies(1, 1);
    let limits = Limits {
        stop_after_checks: Some(2),
        ..Limits::DEFAULT
    };
    let report = compare_with(
        &bytes,
        &bytes,
        json!({}),
        json!({}),
        limits,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("Module A: 0 of its 1 function was")),
        "{:?}",
        report.omissions
    );
}

#[test]
fn many_globals_in_one_body_are_numbered_in_linear_work() {
    // First-use numbering by a scan was quadratic here and ran past the
    // deadline; a table indexed by global is linear and finishes.
    let report = compare(
        &many_globals(100_000, 1),
        &many_globals(100_000, 2),
        json!({}),
        json!({}),
    )
    .unwrap();
    assert!(report.complete, "{:?}", report.omissions);
    // A body that reads globals pairs by its normalized hash, never by bytes
    // alone; equal bytes, addresses and calls still make it identical.
    assert_eq!(
        rows(&report),
        vec![row("identical", Some("normalized"), Some(0), Some(0))]
    );
}

#[test]
fn a_long_call_chain_propagates_in_linear_work() {
    let report = compare(&chain(10_000, 1), &chain(10_000, 2), json!({}), json!({})).unwrap();
    assert!(report.complete, "{:?}", report.omissions);
    let changed = report.rows.iter().filter(|r| r.status == CHANGED).count();
    assert_eq!(changed, 10_000);
}

/// `n` imported functions named `e.f<i>` and nothing else.
fn many_imports(n: usize) -> Vec<u8> {
    let entries = (0..n)
        .map(|i| {
            let mut entry = bin::uleb(1);
            entry.push(b'e');
            let name = format!("f{i}");
            entry.extend(bin::uleb(name.len() as u64));
            entry.extend(name.as_bytes());
            entry.extend([0x00, 0x00]);
            entry
        })
        .collect::<Vec<_>>();
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    out.extend(bin::section(1, bin::vec(&[bin::VOID.to_vec()])));
    out.extend(bin::section(2, bin::vec(&entries)));
    out
}

#[test]
fn section_parsing_polls_the_budget() {
    // Millions of imports used to be parsed and kept in full past the
    // deadline. Stopping at the first parsing check proves it is polled.
    let module = many_imports(10_000);
    let limits = Limits {
        stop_in: Some((PARSING, 0)),
        ..Limits::DEFAULT
    };
    let report = compare_with(
        &module,
        &module,
        json!({}),
        json!({}),
        limits,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(!report.complete);
    assert!(
        report
            .omissions
            .iter()
            .any(|o| o.contains("parsing stopped before the end")),
        "{:?}",
        report.omissions
    );
    assert!(report.rows.iter().all(|row| row.status == UNCLASSIFIED));
}

#[test]
fn every_function_of_a_module_is_analyzed() {
    let module = many_imports(100);
    let report = compare(&module, &module, json!({}), json!({})).unwrap();
    assert_eq!(report.a["imported_functions"], 100);
    assert_eq!(report.a["analyzed_functions"], 100);
    assert_eq!(report.a_sides.len(), 100);
    assert!(report.complete, "{:?}", report.omissions);
}

/// A private artifact store holding the two fixture builds as 1 and 2.
fn fixture_store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("blobs")).unwrap();
    let mut manifest = String::new();
    for (id, bytes) in ["1", "2"].iter().zip(fixture_builds()) {
        let hash = hex::encode(Sha256::digest(&bytes));
        std::fs::write(dir.path().join(format!("blobs/{hash}.bin")), &bytes).unwrap();
        manifest.push_str(&format!(
            "{}\n",
            json!({"protocol_version":1,"artifact_id":id,"session_id":"1","navigation_id":"1","frame_id":"1",
                "parent_artifact_id":"0","creator_event_id":"0","kind":"wasm","url":format!("fixture://{id}.wasm"),
                "mime_type":"application/wasm","byte_size":bytes.len(),"sha256":hash,"sensitive":false,
                "content_path":format!("blobs/{hash}.bin")})
        ));
    }
    std::fs::write(dir.path().join("manifest.jsonl"), manifest).unwrap();
    dir
}

#[test]
fn a_cancelled_comparison_is_not_cached_for_the_retry() {
    let store = fixture_store();
    let page = Page::new(0, 200, None).unwrap();
    let cancelled = diff(store.path(), "1", "2", &page, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(cancelled.status, 499, "{}", cancelled.message);
    let retried = diff(store.path(), "1", "2", &page, &AtomicBool::new(false)).unwrap();
    assert_eq!(retried["status"], "complete", "{:?}", retried["omissions"]);
    assert!(retried["limits"].get("deadline_ms").is_none());
    assert!(retried["limits"].get("max_module_bytes").is_none());
}
