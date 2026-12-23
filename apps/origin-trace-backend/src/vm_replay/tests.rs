//! The job against a launcher that starts nothing: it takes the arguments of
//! tools/replay-recording.py and leaves the folder one replay leaves, with states
//! of a guest of these tests.
use super::{
    Asked, Machines,
    job::{Jobs, Only, Start},
    launch::Tools,
    list,
    machines::Caller,
};
use crate::{
    error::Result,
    recording_stream::{
        self,
        service::Service,
        tests::{
            dispatch_small::dispatchers_of_modules,
            files::{Disk, StreamSpec},
        },
    },
    vm_state::{
        guests::{self, File},
        known::{Recorder, json_reader, json_text},
        shapes::many_lists,
        view::Open,
    },
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

const LAUNCHER: &str = r#"
import json, os, shutil, signal, subprocess, sys, time
here, given = os.path.dirname(os.path.abspath(__file__)), sys.argv[1:]
of = lambda name: given[given.index(name) + 1] if name in given else None
assert "--confirm-offline-execution" in given and os.path.isfile(of("--program"))
assert int(of("--owner-pid")) == os.getppid() and "--discard-failed" in given
calls = sum(1 for line in open(here + "/calls")) + 1 if os.path.exists(here + "/calls") else 1
with open(here + "/calls", "a") as file:
    file.write(of("--stream") + "\n")
for name in ["/fail", "/fail-%d" % calls, "/fail-stream-" + of("--stream")]:
    if os.path.exists(here + name):
        sys.exit(open(here + name).read() or "the program is not one of this browser")
if os.path.exists(here + "/deaf"):
    # Python loses the first one while it starts.
    heard = []
    signal.signal(signal.SIGINT, lambda *_: sys.exit(1) if heard else heard.append(1))
if os.path.exists(here + "/wait"):
    open(here + "/waiting", "w").close()
    until = time.monotonic() + 600
    while time.monotonic() < until:
        time.sleep(1)
replays = of("--session") + "/recording-replays"
os.makedirs(replays, exist_ok=True)
folder = "%s/%d" % (replays, 1 + max([int(name) for name in os.listdir(replays) if name.isdecimal()] or [0]))
os.mkdir(folder)
print(folder, flush=True)
if os.path.exists(here + "/killed"):
    program = subprocess.Popen(["/bin/sleep", "600"])
    with open(here + "/program-id", "w") as file:
        file.write(str(program.pid))
    os.kill(os.getpid(), signal.SIGKILL)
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
steps = 5 if os.path.exists(here + "/fewer") else 9
reached = {"found": 1, "offset": 7, "states": steps, "followed": steps, "left_out": 0, "problem": ""}
missed = dict(reached, found=0, offset=-1, states=0, followed=0, problem="this site was not reached")
left = os.path.exists(here + "/leave") or os.path.exists(here + "/leave-late")
first = missed if os.path.exists(here + "/miss") or os.path.exists(here + "/leave") else reached
write("replay.json", {"values": {"sites": [first] + [missed] * (len(recipe["wasm"]) - 1)}})
write("run.json", {"schema": "reb-recording-replay-run-v1", "derived": True, "stream": int(of("--stream")),
                   "verdict": "left" if left else "matched", "word": 197 if left else 7, "thread_kind": 1,
                   "why": "the replay has another value in host_entity 2" if left else ""})
print("what the program says\nisolation: none, this is a test")
print(folder)
sys.exit(3 if left else 0)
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
        for name in ["program", "icudtl.dat", "snapshot_blob.bin"] {
            file(name, b"");
        }
        file("states.bin", &states.0);
        let tools = Tools {
            named: false,
            launcher: folder.path().join("launcher.py"),
            program: folder.path().join("program"),
            global: None,
            worker_globals: Vec::new(),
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

    /// Until the launcher runs that was told to wait.
    fn waits(&self) {
        let until = Instant::now() + Duration::from_secs(30);
        while !self.tool("waiting").exists() {
            assert!(Instant::now() < until, "{:#}", self.jobs.state());
            std::thread::sleep(Duration::from_millis(5));
        }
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

    /// The numbers of those with states.
    fn numbers(&self) -> Vec<Value> {
        let number = |one: &Value| one["replay"]["number"].clone();
        self.replays().iter().map(number).collect()
    }
}

/// Searches run in it as they do in the backend.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().unwrap());

fn ask(machines: &Machines, bench: &Bench, asked: &Asked) -> Result<Caller> {
    let _inside = RUNTIME.enter();
    machines.ask(bench.session(), asked)
}

fn found(machines: &Machines, bench: &Bench, asked: &Asked) -> Result<Arc<Open>> {
    RUNTIME.block_on(ask(machines, bench, asked)?.found())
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
    let open = found(&machines, &bench, &first).unwrap();
    assert!(
        Arc::ptr_eq(&open, &found(&machines, &bench, &first).unwrap()),
        "it is read once"
    );
    let missed = found(
        &machines,
        &bench,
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
        found(
            &machines,
            &bench,
            &Asked {
                replay: 2,
                ..Asked::default()
            }
        )
        .is_err()
    );
}

#[test]
fn a_search_is_shared_and_ends_with_the_last_that_waits_for_it() {
    let bench = Bench::new(1, &guests::stack_machine(40).0);
    guests::write_replay(bench.session(), &guests::stack_machine(40).0);
    let slow = many_lists((400, 1000), 10, 5000);
    guests::write_replay_as(bench.session(), 2, &slow);
    let machines = Machines::default();
    let of = |replay| Asked {
        replay,
        ..Asked::default()
    };
    // Both look for one machine: its search is one, and goes on when one of them left.
    let (one, other) = (of(1), of(1));
    let (first, second) = (
        ask(&machines, &bench, &one).unwrap(),
        ask(&machines, &bench, &other).unwrap(),
    );
    assert!(first.is_with(&second));
    drop(first);
    let machine = RUNTIME.block_on(second.found()).unwrap();
    assert_eq!(machine.overview(1)["verdict"], "vm");

    // This one takes a while. It ends when nobody waits for it, and is not kept.
    let left = ask(&machines, &bench, &of(2)).unwrap();
    let search = left.search();
    std::thread::sleep(Duration::from_millis(100));
    assert!(search.found().is_none(), "it is not done so soon");
    let since = Instant::now();
    drop(left);
    while search.found().is_none() {
        assert!(since.elapsed() < Duration::from_secs(20), "it goes on");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(search.found().unwrap().is_err());
    // Another that asks for it does not wait for the one that ended.
    let again = ask(&machines, &bench, &of(2)).unwrap();
    assert!(!Arc::ptr_eq(&search, &again.search()));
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
    // Where the launcher speaks of its own options, the job says where it looks.
    let real = include_str!("../../../../tools/replay-recording.py");
    let words = "`node tools/global-shape/collect.mjs --page full --constants` leaves one as";
    assert!(real.contains(words));
    std::fs::write(bench.tool("fail"), words).unwrap();
    let error = bench.run(anything())["error"].to_string();
    assert!(
        error.contains("in the folder of the replay program: a page's as window.json"),
        "{error}"
    );
    // The program plays nothing without the data of its V8 and does not say so.
    std::fs::write(bench.tool("fail"), "").unwrap();
    std::fs::remove_file(bench.tool("icudtl.dat")).unwrap();
    let error = bench.run(anything())["error"].to_string();
    assert!(
        error.contains("There is no icudtl.dat beside the program"),
        "{error}"
    );
    std::fs::write(bench.tool("icudtl.dat"), "").unwrap();
    std::fs::remove_file(bench.tool("fail")).unwrap();

    std::fs::write(bench.tool("wait"), "").unwrap();
    bench.jobs.start(anything()).unwrap();
    assert!(bench.jobs.start(anything()).is_err(), "one at a time");
    bench.waits();
    assert!(bench.jobs.stop());
    let state = bench.wait();
    assert_eq!(
        (state["outcome"].clone(), state["error"].clone()),
        (json!("stopped"), Value::Null)
    );
    assert!(state["seconds"].as_f64().unwrap() < 20.0);
}

#[test]
fn a_launcher_that_does_not_hear_the_first_time_is_asked_again() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    for name in ["wait", "deaf"] {
        std::fs::write(bench.tool(name), "").unwrap();
    }
    bench.jobs.start(anything()).unwrap();
    bench.waits();
    let asked = Instant::now();
    bench.jobs.stop();
    assert_eq!(bench.wait()["outcome"], "stopped");
    // It has 10 seconds before it is killed.
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(6), "{took:?}");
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
fn a_job_that_could_not_search_a_thread_never_says_that_there_is_no_vm() {
    let bench = Bench::of_threads(&[1, 3, 2], &guests::reader_loop(30));
    for broken in [2, 3] {
        // The first thread that is searched, and one after it.
        let mark = bench.tool(&format!("fail-stream-{broken}"));
        std::fs::write(&mark, "").unwrap();
        let state = bench.run(anything());
        let why = format!(
            "Thread {broken} could not be searched, so a VM can still be in it: the program is not one of this browser"
        );
        assert_eq!(
            [&state["outcome"], &state["doing"], &state["error"]],
            [&json!("failed"), &json!("Failed"), &json!(why)],
            "{state:#}"
        );
        // What is shown is one that was searched.
        assert_ne!(state["stream"], json!(broken));
        assert!(!state["looked_at"].as_array().unwrap().is_empty());
        assert!(bench.numbers().contains(&state["replay"]));
        std::fs::remove_file(mark).unwrap();
    }
    // One after the other: the first left its one replay and the second another.
    assert_eq!(bench.replays().len(), 2);

    // A thread in which nothing chooses between handlers says nothing of the others.
    let bench = Bench::of_threads(&[2, 0, 1], &guests::reader_loop(30));
    for name in ["fail-stream-1", "fail-stream-3"] {
        std::fs::write(bench.tool(name), "").unwrap();
    }
    let state = bench.run(anything());
    let threads: Vec<&Value> = state["threads"].as_array().unwrap().iter().collect();
    assert_eq!(threads.last().unwrap()["outcome"], "no_dispatcher");
    assert_eq!(
        [&state["outcome"], &state["error"], &state["replay"]],
        [
            &json!("failed"),
            &json!(
                "Threads 1 and 3 could not be searched, so a VM can still be in them: the program is not one of this browser"
            ),
            &Value::Null
        ],
        "{state:#}"
    );
}

#[test]
fn a_look_that_left_the_recording_is_no_look_at_all() {
    // This recording has its own steps, so the first replay is already the look.
    let bench = Bench::new(2, &guests::reader_loop(30));
    std::fs::write(bench.tool("leave"), "").unwrap();
    let state = bench.run(anything());
    assert_eq!(state["outcome"], "failed", "{state:#}");
    let why = state["error"].as_str().unwrap();
    for part in [
        "another way at word 197 of the recording: the replay has another value in host_entity 2",
        "without the dump of the browser's global (window.json",
    ] {
        assert!(why.contains(part), "{why}");
    }
    assert!(bench.replays().is_empty(), "nothing can be read from it");

    // Another replay is there with a machine in it, and it went another way later on.
    let machine = Bench::new(2, &guests::register_machine(100).0);
    std::fs::write(machine.tool("leave-late"), "").unwrap();
    let state = machine.run(anything());
    assert_eq!(state["outcome"], "followed", "{state:#}");
    let replay = &machine.replays()[0]["replay"];
    assert_eq!(
        [&replay["verdict"], &replay["agreed_to_word"]],
        [&json!("left"), &json!(197)]
    );
}

#[test]
fn nothing_is_left_of_a_replay_whose_launcher_was_killed() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::write(bench.tool("killed"), "").unwrap();
    let state = bench.run(anything());
    assert_eq!(state["outcome"], "failed");
    let why = state["error"].as_str().unwrap();
    assert!(why.contains("signal: 9"), "{why}");
    let program = std::fs::read_to_string(bench.tool("program-id")).unwrap();
    let program: libc::pid_t = program.parse().unwrap();
    assert_eq!(
        unsafe { libc::kill(program, 0) },
        -1,
        "its program goes on without anyone who watches it"
    );
    assert!(
        recording_stream::replays::list(bench.session())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_new_search_takes_the_place_of_the_one_before() {
    let bench = Bench::new(3, &guests::stack_machine(400).0);
    let first = bench.run(anything());
    assert_eq!(
        (first["outcome"].clone(), first["replay"].clone()),
        (json!("followed"), json!(2))
    );
    // One that a person made with the command, of the same place.
    let folder = |number: u64| {
        let replays = bench.session().join("recording-replays");
        replays.join(number.to_string())
    };
    let copy = |from: u64, to: u64| {
        std::fs::create_dir(folder(to)).unwrap();
        for entry in std::fs::read_dir(folder(from)).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), folder(to).join(entry.file_name())).unwrap();
        }
    };
    copy(2, 3);
    std::fs::remove_file(folder(3).join("followed.json")).unwrap();
    let machines = Machines::default();
    let asked = |replay: u64| Asked {
        replay,
        ..Asked::default()
    };
    found(&machines, &bench, &asked(2)).unwrap();

    let second = bench.run(anything());
    assert_eq!(second["replay"], 5, "{second:#}");
    assert_eq!(bench.numbers(), [json!(3), json!(5)]);
    let gone = |number: u64| {
        let refused = found(&machines, &bench, &asked(number)).err().unwrap();
        assert_eq!(refused.status, 404);
        refused.message
    };
    assert_eq!(
        gone(2),
        "this session has no replay 2: replay 5 has the same places and replaced it"
    );
    assert_eq!(gone(9), "this session has no replay 9");
    machines.keep_only(&bench.replays());
    // One with fewer steps does not take the place of the whole one, and it stays
    // beside it until the next whole one.
    let dispatcher = &second["looked_at"][0]["dispatcher"];
    let whole = |name: &str| dispatcher[name].as_u64().unwrap() as u32;
    let only = Only {
        kind: "wasm".into(),
        id: whole("id"),
        function: Some(whole("function")),
        offset: whole("offset"),
    };
    std::fs::write(bench.tool("fewer"), "").unwrap();
    let short = bench.run(Start {
        most_steps: Some(9),
        only: Some(only),
        ..anything()
    });
    assert_eq!(short["replay"], 6, "{short:#}");
    assert_eq!(bench.numbers(), [json!(3), json!(5), json!(6)]);
    std::fs::remove_file(bench.tool("fewer")).unwrap();
    let third = bench.run(anything());
    assert_eq!(bench.numbers(), [json!(3), third["replay"].clone()]);
    // The number of the first leads to the newest too.
    for number in [2, 5, 6] {
        assert!(gone(number).contains(&format!("replay {} has", third["replay"])));
    }
    // A search that failed takes nothing away.
    std::fs::write(bench.tool("fail"), "").unwrap();
    assert_eq!(bench.run(anything())["outcome"], "failed");
    assert_eq!(bench.numbers().len(), 2);
}

/// The steps behind the place where one left the recording are of no use to anyone, so
/// that a whole one takes its place that has fewer.
#[test]
fn a_search_that_left_the_recording_is_replaced_by_one_with_fewer_steps() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::write(bench.tool("leave-late"), "").unwrap();
    assert_eq!(bench.run(anything())["replay"], 1);
    std::fs::remove_file(bench.tool("leave-late")).unwrap();
    std::fs::write(bench.tool("fewer"), "").unwrap();
    assert_eq!(bench.run(anything())["replay"], 2);
    assert_eq!(bench.numbers(), [json!(2)]);
}

/// What a search came to is not only in the backend that ran it.
#[test]
fn a_replay_says_what_its_search_came_to() {
    let bench = Bench::of_threads(&[40, 3], &guests::reader_loop(30));
    std::fs::write(bench.tool("fail-stream-2"), "").unwrap();
    let state = bench.run(anything());
    let search = bench.replays()[0]["search"].clone();
    assert_eq!(search["outcome"], "failed", "{search:#}");
    assert_eq!(search["not_looked_at"], 10);
    for name in ["outcome", "error", "not_looked_at", "threads"] {
        assert_eq!(search[name], state[name], "{name}");
    }
    // One that a person made with the command, or an older version, does not say it.
    let folder = bench.session().join("recording-replays/1/followed.json");
    std::fs::remove_file(folder).unwrap();
    assert_eq!(bench.replays()[0]["search"], Value::Null);
}

#[test]
fn a_session_is_replayed_only_once_nothing_writes_it() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    let recording = bench.session().join("recording");
    let manifest = recording.join("manifest.json");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("\"closed\":true"));
    std::fs::write(
        &manifest,
        text.replace("\"closed\":true", "\"closed\":false"),
    )
    .unwrap();
    let recorder = std::fs::File::create(recording.join("recorder.lock")).unwrap();
    recorder.lock().unwrap();
    assert_eq!(bench.jobs.recording().unwrap(), "unfinished");
    let refused = bench.jobs.start(anything()).err().unwrap();
    assert!(refused.status == 409 && refused.message.contains("still being recorded"));
    // A recorder that was killed closed nothing, and there will be no more of it.
    recorder.unlock().unwrap();
    assert_eq!(bench.jobs.recording().unwrap(), "ready");
    assert_eq!(bench.run(anything())["outcome"], "followed");

    // Without a recording nothing is made in the session, nor through a link.
    std::fs::remove_dir_all(&recording).unwrap();
    std::fs::remove_dir_all(bench.session().join("recording-replays")).unwrap();
    let refused = bench.jobs.start(anything()).err().unwrap();
    assert!(refused.status == 409 && refused.message.contains("no recording"));
    assert!(!bench.session().join("recording-replays").exists());
    let bench = Bench::new(1, &guests::register_machine(100).0);
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), bench.session().join("recording-replays"))
        .unwrap();
    assert!(bench.jobs.start(anything()).is_err());
    assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

#[test]
fn a_named_place_goes_with_its_thread() {
    let bench = Bench::of_threads(&[1, 2], &guests::register_machine(100).0);
    let only = Only {
        kind: "wasm".into(),
        id: 1,
        function: Some(0),
        offset: 0,
    };
    let state = bench.run(Start {
        only: Some(only),
        ..anything()
    });
    assert_eq!(state["outcome"], "failed");
    let why = state["error"].as_str().unwrap();
    assert!(why.contains("belongs to one thread"), "{why}");
    assert!(bench.asked().is_empty());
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
        worker_globals: Vec::new(),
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
fn a_backend_that_closes_while_a_job_starts_does_not_wait_for_all_of_it() {
    let bench = Bench::new(1, &guests::register_machine(100).0);
    std::fs::write(bench.tool("wait"), "").unwrap();
    std::fs::create_dir(bench.session().join("recording-replays")).unwrap();
    // As another backend does it: whoever starts one waits a moment for this.
    let lock = bench.session().join("recording-replays/states-job.lock");
    let lock = std::fs::File::create(lock).unwrap();
    lock.lock().unwrap();
    let took = std::thread::scope(|scope| {
        let start = scope.spawn(|| bench.jobs.start(anything()));
        std::thread::sleep(Duration::from_millis(150));
        let shut = scope.spawn(|| {
            let began = Instant::now();
            bench.jobs.shut();
            began.elapsed()
        });
        std::thread::sleep(Duration::from_millis(100));
        lock.unlock().unwrap();
        assert!(start.join().unwrap().is_ok(), "it was being started");
        let until = Instant::now() + Duration::from_secs(20);
        while !shut.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        bench.jobs.stop();
        shut.join().unwrap()
    });
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert_eq!(bench.jobs.state()["outcome"], "stopped");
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
