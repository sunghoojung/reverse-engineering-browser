//! A recording and a replay program of two browser builds.
use super::{super::launch::Build, *};

const OWN: u32 = 0xa19b_a7a2;

/// The bench with the program of a release, and with what the browser of the recording
/// says of its V8 sources.
fn of_a_release(recorded: u32) -> Bench {
    let mut bench = Bench::new(1, &guests::register_machine(100).0);
    let mut words = dispatchers_of_modules(1);
    // The high half of the third word of stream_begin.
    words[3] = u64::from(recorded) << 32 | words[3] & 0xffff_ffff;
    std::fs::remove_dir_all(bench.session().join("recording")).unwrap();
    bench
        .disk
        .write(&[StreamSpec::new(1, words, "ended")], true);
    let mut tools = tools_in(bench.tools.path());
    tools.build = Some(Build {
        release: "v0.6.2".into(),
        sources: OWN,
    });
    let session = Some(bench.session().to_owned());
    bench.jobs = Jobs::new(vec![tools], session, Arc::new(Service::new()));
    bench
}

#[test]
fn a_job_says_when_the_recording_is_of_another_browser_build() {
    for (recorded, by) in [
        (0x2b2b_2b2b, "by one with the V8 sources 2b2b2b2b"),
        (0, "by one that is older and names no V8 sources"),
    ] {
        let bench = of_a_release(recorded);
        let tools = bench.jobs.tools();
        let said = tools["other_build"].as_str().unwrap().to_owned();
        assert!(said.contains(by) && tools["ready"] == true, "{said}");
        std::fs::write(bench.tool("fail"), "").unwrap();
        let state = bench.run(anything());
        let why = state["error"].as_str().unwrap();
        assert_eq!(state["outcome"], "failed");
        assert!(
            why.starts_with("This recording is of another browser build.")
                && why.contains("\nthe program is not one of this browser"),
            "{why}"
        );
        // It is tried all the same: one that matches is as good as any.
        std::fs::remove_file(bench.tool("fail")).unwrap();
        let state = bench.run(anything());
        assert_eq!(
            [&state["outcome"], &state["error"]],
            [&json!("followed"), &Value::Null]
        );
    }
}

#[test]
fn a_job_on_a_recording_of_its_own_browser_says_nothing_of_builds() {
    let bench = of_a_release(OWN);
    assert_eq!(bench.jobs.tools()["other_build"], Value::Null);
    std::fs::write(bench.tool("fail"), "").unwrap();
    let why = bench.run(anything())["error"].to_string();
    assert!(!why.contains("another browser build"), "{why}");
    // Without the program there is one thing to say, and it is that.
    let bench = of_a_release(1);
    std::fs::remove_file(bench.tool("program")).unwrap();
    let tools = bench.jobs.tools();
    assert_eq!(tools["other_build"], Value::Null, "{tools:#}");
    assert!(tools["missing"].is_string());
}
