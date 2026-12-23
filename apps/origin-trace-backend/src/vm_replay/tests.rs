//! The job against a launcher that starts nothing: it takes the arguments of
//! tools/replay-recording.py and leaves the folder one replay leaves, with states
//! of a guest of these tests.
use super::{
    Asked, Machines,
    job::{Jobs, Only, Start},
    launch::Tools,
    list,
};
use crate::{
    recording_stream::{
        service::Service,
        tests::{
            dispatch_small::dispatchers_of_modules,
            files::{Disk, StreamSpec},
        },
    },
    vm_state::{
        guests::{self, File},
        known::{Recorder, json_reader, json_text},
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const LAUNCHER: &str = r#"
import json, os, shutil, sys, time
here, given = os.path.dirname(os.path.abspath(__file__)), sys.argv[1:]
of = lambda name: given[given.index(name) + 1] if name in given else None
assert "--confirm-offline-execution" in given and os.path.isfile(of("--program"))
assert int(of("--owner-pid")) == os.getppid() and "--discard-failed" in given
calls = sum(1 for line in open(here + "/calls")) + 1 if os.path.exists(here + "/calls") else 1
with open(here + "/calls", "a") as file:
    file.write(of("--stream") + "\n")
if any(os.path.exists(here + name) for name in ["/fail", "/fail-%d" % calls, "/fail-stream-" + of("--stream")]):
    sys.exit("the program is not one of this browser")
if os.path.exists(here + "/wait"):
    open(here + "/waiting", "w").close()
    time.sleep(600)
replays = of("--session") + "/recording-replays"
os.makedirs(replays, exist_ok=True)
folder = "%s/%d" % (replays, 1 + max([int(name) for name in os.listdir(replays) if name.isdecimal()] or [0]))
os.mkdir(folder)
def write(name, value):
    with open(folder + "/" + name, "w") as file:
        json.dump(value, file)
recipe = json.load(open(of("--values")))
with open(here + "/asked", "a") as file:
    file.write(json.dumps(recipe) + "\n")
write("input-values.json", recipe)
asked = sum(1 for line in open(here + "/asked"))
later = here + "/states-%d.bin" % asked
shutil.copy(later if os.path.exists(later) else here + "/states.bin", folder + "/states.bin")
reached = {"found": 1, "offset": 7, "states": 5, "followed": 5, "left_out": 0, "problem": ""}
missed = dict(reached, found=0, states=0, followed=0, problem="this site was not reached")
first = missed if os.path.exists(here + "/miss") else reached
write("replay.json", {"values": {"sites": [first] + [missed] * (len(recipe["wasm"]) - 1)}})
write("run.json", {"schema": "reb-recording-replay-run-v1", "derived": True, "verdict": "matched",
                   "stream": int(of("--stream")), "word": 7})
print("what the program says")
print(folder)
"#;

struct Bench {
    disk: Disk,
    tools: tempfile::TempDir,
    jobs: Jobs,
}

impl Bench {
    /// A session whose recording has `dispatchers`, and a launcher whose replays
    /// reach the first of them and find `states` there.
    fn new(dispatchers: u32, states: &File) -> Self {
        Self::of_threads(&[dispatchers], states)
    }

    /// The same with several threads, numbered from 1.
    fn of_threads(dispatchers: &[u32], states: &File) -> Self {
        let disk = Disk::new();
        let threads = dispatchers.iter().zip(1..).map(|(count, number)| {
            StreamSpec::new(number, dispatchers_of_modules(*count), "ended")
        });
        disk.write(&threads.collect::<Vec<_>>(), true);
        let folder = tempfile::tempdir().unwrap();
        let file =
            |name: &str, bytes: &[u8]| std::fs::write(folder.path().join(name), bytes).unwrap();
        file("launcher.py", LAUNCHER.as_bytes());
        file("program", b"");
        file("states.bin", &states.0);
        let tools = Tools {
            named: false,
            launcher: folder.path().join("launcher.py"),
            program: folder.path().join("program"),
            global: None,
            worker_global: None,
        };
        let jobs = Jobs::new(
            tools,
            Some(disk.session().to_owned()),
            Arc::new(Service::new()),
        );
        Self {
            disk,
            tools: folder,
            jobs,
        }
    }

    fn session(&self) -> &Path {
        self.disk.session()
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.tools.path().join(name)
    }

    fn wait(&self) -> Value {
        let until = Instant::now() + Duration::from_secs(60);
        while self.jobs.is_running() {
            assert!(Instant::now() < until, "{:#}", self.jobs.state());
            std::thread::sleep(Duration::from_millis(5));
        }
        self.jobs.state()
    }

    fn run(&self, start: Start) -> Value {
        self.jobs.start(start).unwrap();
        self.wait()
    }

    /// The recipes the launcher was given.
    fn asked(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.tool("asked")).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn replays(&self) -> Vec<Value> {
        list(self.session()).unwrap()
    }
}

fn anything() -> Start {
    Start {
        stream: None,
        most_steps: None,
        only: None,
    }
}

#[test]
fn a_short_look_that_holds_every_step_is_kept() {
    let bench = Bench::new(2, &guests::register_machine(100).0);
    let state = bench.run(anything());
    assert_eq!(
        (state["outcome"].clone(), state["error"].clone()),
        (json!("followed"), Value::Null),
        "{state:#}"
    );
    assert_eq!(
        (
            state["stream"].clone(),
            state["replay"].clone(),
            state["site"].clone()
        ),
        (json!(1), json!(1), json!(0))
    );
    let looked = state["looked_at"].as_array().unwrap();
    assert_eq!(looked.len(), 2);
    assert_eq!(
        (looked[0]["verdict"].clone(), looked[0]["sure"].clone()),
        (json!("vm"), json!("strong"))
    );
    assert_eq!(
        (looked[1]["verdict"].clone(), looked[1]["steps"].clone()),
        (json!("none"), json!(0))
    );
    // Each was asked to follow at most as many steps as the look needs.
    let asked = bench.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["wasm"][1]["follow"], json!({"most_steps": 4096}));

    let replays = bench.replays();
    assert_eq!(replays.len(), 1);
    let sites = replays[0]["sites"].as_array().unwrap();
    assert_eq!(
        (sites[0]["verdict"].clone(), sites[1]["problem"].clone()),
        (json!("vm"), json!("this site was not reached"))
    );
    assert_eq!(sites[0]["dispatcher"]["kind"], "wasm");

    let machines = Machines::default();
    let first = Asked {
        replay: 1,
        site: 0,
        ..Asked::default()
    };
    let open = machines.open(bench.session(), &first).unwrap();
    assert!(
        Arc::ptr_eq(&open, &machines.open(bench.session(), &first).unwrap()),
        "it is read once"
    );
    let missed = machines
        .open(
            bench.session(),
            &Asked {
                replay: 1,
                site: 1,
                ..Asked::default()
            },
        )
        .err()
        .unwrap();
    assert!(
        missed.message.contains("this site was not reached"),
        "{}",
        missed.message
    );
    assert!(
        machines
            .open(
                bench.session(),
                &Asked {
                    replay: 2,
                    ..Asked::default()
                }
            )
            .is_err()
    );
}

#[test]
fn a_long_run_is_followed_once_more_and_only_where_a_machine_is() {
    let long = guests::stack_machine(400);
    assert!(long.1 > 4096);
    let bench = Bench::new(3, &long.0);
    let state = bench.run(anything());
    assert_eq!(
        (
            state["outcome"].clone(),
            state["replay"].clone(),
            state["site"].clone()
        ),
        (json!("followed"), json!(2), json!(0))
    );
    // The short one is gone, and the sites that were no machines have no states now.
    let numbers: Vec<Value> = bench
        .replays()
        .iter()
        .map(|one| one["replay"]["number"].clone())
        .collect();
    assert_eq!(numbers, [json!(2)]);
    let sites: Vec<Value> = state["looked_at"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["site"].clone())
        .collect();
    assert_eq!(sites, [json!(0), Value::Null, Value::Null]);
    let asked = bench.asked();
    assert_eq!(
        (asked.len(), asked[0]["wasm"].as_array().unwrap().len()),
        (2, 3)
    );
    assert_eq!(asked[1]["wasm"].as_array().unwrap().len(), 1);
    assert_eq!(asked[1]["wasm"][0]["follow"], json!(true));
}

#[test]
fn a_loop_over_data_is_shown_as_what_it_is() {
    let bench = Bench::new(1, &guests::reader_loop(30));
    let state = bench.run(anything());
    assert_eq!(
        (state["outcome"].clone(), state["site"].clone()),
        (json!("no_machine"), Value::Null)
    );
    assert_eq!(state["replay"], 1);
    assert_eq!(bench.replays()[0]["sites"][0]["verdict"], "none");
}

#[test]
fn less_likely_places_are_looked_at_when_the_likely_ones_are_no_machine() {
    let bench = Bench::new(40, &guests::reader_loop(30));
    let machine = guests::register_machine(100).0;
    std::fs::write(bench.tool("states-2.bin"), &machine.0).unwrap();
    let state = bench.run(anything());
    assert_eq!(
        (
            state["outcome"].clone(),
            state["replay"].clone(),
            state["site"].clone(),
            state["not_looked_at"].clone()
        ),
        (json!("followed"), json!(2), json!(0), json!(10)),
        "{state:#}"
    );
    // Only the replay with the machine is left, and only its sites have a number.
    assert_eq!(bench.replays().len(), 1);
    let looked = state["looked_at"].as_array().unwrap();
    assert_eq!(looked.len(), 30);
    assert!(looked[..6].iter().all(|one| one["site"].is_null()));
    assert_eq!(
        (looked[6]["site"].clone(), looked[6]["verdict"].clone()),
        (json!(0), json!("vm"))
    );
    assert_eq!(
        looked[7]["note"],
        "No state could be kept at this place: this site was not reached."
    );
}

#[test]
fn a_guess_does_not_stand_before_a_machine_however_long_it_ran() {
    let (machine, steps, _) = guests::register_machine(20);
    let record = Recorder::behind(machine, 2, steps.into());
    let bench = Bench::new(2, &json_reader(record, &json_text(), 6));
    let state = bench.run(anything());
    let looked = |name: &str| {
        let all = state["looked_at"].as_array().unwrap();
        all.iter().map(|one| one[name].clone()).collect::<Vec<_>>()
    };
    assert_eq!(looked("verdict"), ["vm", "vm"], "{state:#}");
    assert_eq!(looked("sure")[1], "unsure", "{state:#}");
    let ran = looked("steps").into_iter().map(|one| one.as_u64().unwrap());
    let ran: Vec<u64> = ran.collect();
    assert!(ran[1] > 5 * ran[0], "{ran:?}");
    assert_eq!(state["site"], 0, "{state:#}");
}

#[test]
fn a_thread_without_a_machine_is_followed_by_the_next() {
    let bench = Bench::of_threads(&[1, 3, 2], &guests::reader_loop(30));
    let machine = guests::register_machine(100).0;
    std::fs::write(bench.tool("states-2.bin"), &machine.0).unwrap();
    // The longest first, then the next one, which has it.
    let state = bench.run(anything());
    assert_eq!(
        (
            state["outcome"].clone(),
            state["stream"].clone(),
            state["replay"].clone()
        ),
        (json!("followed"), json!(3), json!(2)),
        "{state:#}"
    );
    assert_eq!(
        bench.replays().len(),
        1,
        "only the one with the machine stays"
    );
    let threads = json!([
        {"stream": 2, "outcome": "no_machine", "error": null},
        {"stream": 3, "outcome": "followed", "error": null},
    ]);
    assert_eq!(state["threads"], threads);
    // With none in any thread, what is shown and kept is the first.
    std::fs::remove_file(bench.tool("states-2.bin")).unwrap();
    let state = bench.run(anything());
    assert_eq!(
        (
            state["outcome"].clone(),
            state["stream"].clone(),
            state["looked_at"].as_array().unwrap().len()
        ),
        (json!("no_machine"), json!(2), 3),
        "{state:#}"
    );
    let numbers: Vec<Value> = bench
        .replays()
        .iter()
        .map(|one| one["replay"]["number"].clone())
        .collect();
    assert_eq!(numbers.last(), Some(&state["replay"]));
}

#[test]
fn one_dispatcher_can_be_named_and_its_steps_limited() {
    let bench = Bench::new(2, &guests::register_machine(100).0);
    let first = bench.run(anything())["looked_at"][1]["dispatcher"].clone();
    let whole = |name: &str| first[name].as_u64().unwrap() as u32;
    let only = Only {
        kind: "wasm".into(),
        id: whole("id"),
        function: Some(whole("function")),
        offset: whole("offset"),
    };
    let state = bench.run(Start {
        most_steps: Some(9),
        only: Some(only.clone()),
        ..anything()
    });
    assert_eq!(
        (state["outcome"].clone(), state["replay"].clone()),
        (json!("followed"), json!(2))
    );
    let asked = bench.asked().pop().unwrap();
    assert_eq!(asked["wasm"].as_array().unwrap().len(), 1);
    assert_eq!(asked["wasm"][0]["follow"], json!({"most_steps": 9}));
    assert_eq!(asked["wasm"][0]["module_sha256"], first["module_sha256"]);
    // Another that is not there, and a thread that is not there.
    let state = bench.run(Start {
        only: Some(Only { offset: 1, ..only }),
        ..anything()
    });
    assert!(
        state["error"]
            .as_str()
            .unwrap()
            .contains("no such dispatcher"),
        "{state:#}"
    );
    let state = bench.run(Start {
        stream: Some(4),
        ..anything()
    });
    assert_eq!(
        (state["outcome"].clone(), state["error"].clone()),
        (json!("failed"), json!("The recording has no stream 4"))
    );
}

#[test]
fn a_launcher_that_fails_says_why_and_one_that_waits_is_ended() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::write(bench.tool("fail"), "").unwrap();
    let state = bench.run(anything());
    assert_eq!(
        (state["outcome"].clone(), state["error"].clone()),
        (
            json!("failed"),
            json!("the program is not one of this browser")
        )
    );
    std::fs::remove_file(bench.tool("fail")).unwrap();

    std::fs::write(bench.tool("wait"), "").unwrap();
    bench.jobs.start(anything()).unwrap();
    assert!(bench.jobs.start(anything()).is_err(), "one at a time");
    let until = Instant::now() + Duration::from_secs(30);
    while !bench.tool("waiting").exists() {
        assert!(Instant::now() < until, "{:#}", bench.jobs.state());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(bench.jobs.stop());
    let state = bench.wait();
    assert_eq!(
        (state["outcome"].clone(), state["error"].clone()),
        (json!("stopped"), Value::Null)
    );
    assert!(state["seconds"].as_f64().unwrap() < 20.0);
}

#[test]
fn a_named_place_that_the_replay_did_not_come_to_is_not_followed() {
    let bench = Bench::new(2, &guests::register_machine(100).0);
    let first = bench.run(anything())["looked_at"][1]["dispatcher"].clone();
    let before = bench.replays().len();
    let whole = |name: &str| first[name].as_u64().unwrap() as u32;
    std::fs::write(bench.tool("miss"), "").unwrap();
    let state = bench.run(Start {
        only: Some(Only {
            kind: "wasm".into(),
            id: whole("id"),
            function: Some(whole("function")),
            offset: whole("offset"),
        }),
        ..anything()
    });
    let why = "No state could be kept at this place: this site was not reached";
    assert_eq!(
        [&state["outcome"], &state["error"], &state["replay"]],
        [&json!("not_reached"), &json!(why), &Value::Null],
        "{state:#}"
    );
    assert_eq!(bench.replays().len(), before, "it left nothing");
}

#[test]
fn a_thread_that_could_not_be_searched_is_told_beside_those_without_a_machine() {
    let bench = Bench::of_threads(&[1, 3, 2], &guests::reader_loop(30));
    for broken in [2, 3] {
        // The first thread that is searched, and one after it.
        let mark = bench.tool(&format!("fail-stream-{broken}"));
        std::fs::write(&mark, "").unwrap();
        let state = bench.run(anything());
        let why = format!(
            "Thread {broken} could not be searched: the program is not one of this browser"
        );
        assert_eq!(
            [&state["outcome"], &state["error"]],
            [&json!("no_machine"), &json!(why)],
            "{state:#}"
        );
        // What is shown is one that was searched.
        assert_ne!(state["stream"], json!(broken));
        assert!(
            bench
                .replays()
                .iter()
                .any(|one| one["replay"]["number"] == state["replay"])
        );
        std::fs::remove_file(mark).unwrap();
    }
    // One after the other: the first left its one replay and the second another.
    assert_eq!(bench.replays().len(), 2);
}

#[test]
fn the_short_look_stays_when_the_long_replay_fails_and_nothing_else_does() {
    let long = guests::stack_machine(400).0;
    let bench = Bench::new(3, &long);
    std::fs::write(bench.tool("fail-2"), "").unwrap();
    let state = bench.run(anything());
    assert_eq!(
        [&state["outcome"], &state["replay"], &state["site"]],
        [&json!("failed"), &json!(1), &json!(0)],
        "{state:#}"
    );
    assert_eq!(state["error"], "the program is not one of this browser");
    let numbers = |bench: &Bench| -> Vec<Value> {
        let number = |one: &Value| one["replay"]["number"].clone();
        bench.replays().iter().map(number).collect()
    };
    assert_eq!(numbers(&bench), [json!(1)]);

    // With no machine in the first look and a second that fails, none is kept.
    let bench = Bench::new(40, &guests::reader_loop(30));
    std::fs::write(bench.tool("fail-2"), "").unwrap();
    let state = bench.run(anything());
    assert_eq!(
        [&state["outcome"], &state["replay"]],
        [&json!("failed"), &Value::Null]
    );
    assert!(numbers(&bench).is_empty());
}

#[test]
fn two_backends_make_no_replays_of_one_session_at_once() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    let tools = Tools {
        named: false,
        launcher: bench.tool("launcher.py"),
        program: bench.tool("program"),
        global: None,
        worker_global: None,
    };
    let session = Some(bench.session().to_owned());
    let other = Jobs::new(tools, session, Arc::new(Service::new()));
    std::fs::write(bench.tool("wait"), "").unwrap();
    bench.jobs.start(anything()).unwrap();
    let refused = other.start(anything()).err().unwrap();
    assert!(
        refused.status == 409 && refused.message.contains("Another Origin Trace"),
        "{}",
        refused.message
    );
    assert_eq!(other.state(), Value::Null);
    bench.jobs.close();
    std::fs::remove_file(bench.tool("wait")).unwrap();
    other.start(anything()).unwrap();
    other.close();
}

#[test]
fn no_job_starts_once_the_backend_closes() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    bench.jobs.close();
    assert_eq!(
        bench.run(anything())["outcome"],
        "followed",
        "a clear only ends the job"
    );
    bench.jobs.shut();
    let refused = bench.jobs.start(anything()).err().unwrap();
    assert!(refused.status == 409 && refused.message.contains("closing"));
}

#[test]
fn a_stop_right_after_the_start_is_kept() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::write(bench.tool("wait"), "").unwrap();
    for _ in 0..20 {
        std::thread::scope(|scope| {
            // It asks for the end as soon as anything says that a job runs.
            let stop = scope.spawn(|| {
                while !bench.jobs.is_running() {
                    std::hint::spin_loop();
                }
                bench.jobs.stop()
            });
            bench.jobs.start(anything()).unwrap();
            assert!(stop.join().unwrap());
        });
        assert_eq!(bench.wait()["outcome"], "stopped");
    }
}

#[test]
fn nothing_starts_without_the_program() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::remove_file(bench.tool("program")).unwrap();
    let refused = bench.jobs.start(anything()).err().unwrap();
    assert!(refused.status == 409 && refused.message.contains("REB_REPLAY_PROGRAM"));
    assert_eq!(
        (bench.jobs.tools()["ready"].clone(), bench.jobs.state()),
        (json!(false), Value::Null)
    );
}
