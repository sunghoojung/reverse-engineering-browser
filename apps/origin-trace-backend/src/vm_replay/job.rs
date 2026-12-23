//! Finds the guest VMs of one thread of a recording and has them followed: which
//! places of the code choose between many handlers, which of those are machines by
//! a short look at each, and then every step of these.
use super::{
    FOLLOWED, STATES, Tools,
    launch::Ended,
    open_file,
    recipe::{self, Site},
};
use crate::{
    error::{Code, Error, Result},
    recording_stream::{dispatch::Dispatcher, reader::StreamReader, replays, service::Service},
    vm_state::{
        finder::{Chosen, Sure, Verdict},
        machine,
        view::Open,
    },
};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Dispatchers looked at, the likeliest first.
const LOOKED: usize = 6;
/// How many are ranked to find one that is named.
const NAMED: usize = 200;
/// Steps of each in the short look: what the finder reads.
const SCOUT: u64 = 4096;
/// How long the places that choose are searched for.
const SEARCH: Duration = Duration::from_secs(20);
const WAIT: Duration = Duration::from_millis(50);

/// What a request asks for.
#[derive(Clone, Debug)]
pub struct Start {
    /// The thread, by the number of its stream. The longest one of a page, when it is
    /// not said.
    pub stream: Option<u64>,
    /// Follow no more steps of each dispatcher than this.
    pub most_steps: Option<u64>,
    /// Follow this dispatcher, whatever it looks like.
    pub only: Option<Only>,
}

/// One dispatcher as `get_recording_dispatchers` names it.
#[derive(Clone, Debug, PartialEq)]
pub struct Only {
    /// `wasm` or `js`.
    pub kind: String,
    pub id: u32,
    /// The function's index in its module, for one in WebAssembly.
    pub function: Option<u32>,
    pub offset: u32,
}

#[derive(Clone, Default)]
struct State {
    id: u64,
    stream: Option<u64>,
    running: bool,
    /// What it does now, in words, and how far that is when it can be said.
    doing: String,
    done: Option<f64>,
    states_bytes: u64,
    seconds: f64,
    outcome: Option<&'static str>,
    error: Option<String>,
    replay: Option<u64>,
    /// The site of the best machine in that replay.
    site: Option<usize>,
    looked_at: Vec<Value>,
}

struct Shared {
    state: Mutex<State>,
    stop: AtomicBool,
}

pub struct Jobs {
    tools: Tools,
    session: Option<PathBuf>,
    recordings: Arc<Service>,
    shared: Arc<Shared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Jobs {
    pub fn new(tools: Tools, session: Option<PathBuf>, recordings: Arc<Service>) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            stop: AtomicBool::new(false),
        });
        Self {
            tools,
            session,
            recordings,
            shared,
            thread: Mutex::new(None),
        }
    }

    pub fn tools(&self) -> Value {
        self.tools.describe()
    }

    /// The job that runs, or the last one. `null` when none was started.
    pub fn state(&self) -> Value {
        let state = self.shared.state.lock().unwrap().clone();
        if state.id == 0 {
            return Value::Null;
        }
        json!({
            "id": state.id, "stream": state.stream, "running": state.running,
            "doing": state.doing, "done": state.done, "states_bytes": state.states_bytes,
            "seconds": (state.seconds * 10.0).round() / 10.0,
            "outcome": state.outcome, "error": state.error, "replay": state.replay, "site": state.site,
            "looked_at": state.looked_at,
        })
    }

    /// Starts one. Only one runs at a time: each fills the disk and a processor.
    pub fn start(&self, start: Start) -> Result<Value> {
        if let Some(why) = self.tools.missing() {
            return Err(Error::new(409, why).with_code(Code::StateConflict));
        }
        let session = self
            .session
            .clone()
            .ok_or_else(|| Error::new(404, "This backend has no session folder"))?;
        let mut thread = self.thread.lock().unwrap();
        {
            let mut state = self.shared.state.lock().unwrap();
            if state.running {
                return Err(Error::conflict(
                    "A replay for the states of a VM is running already; stop it or wait for it",
                )
                .with_code(Code::StateConflict));
            }
            *state = State {
                id: state.id + 1,
                stream: start.stream,
                running: true,
                doing: "Looking at the recording".into(),
                ..State::default()
            };
        }
        if let Some(before) = thread.take() {
            let _ = before.join();
        }
        self.shared.stop.store(false, Ordering::Relaxed);
        let job = Job {
            tools: self.tools.clone(),
            session,
            recordings: self.recordings.clone(),
            shared: self.shared.clone(),
            start,
            began: Instant::now(),
        };
        let spawned = std::thread::Builder::new()
            .name("vm-replay".into())
            .spawn(move || job.run());
        match spawned {
            Ok(one) => *thread = Some(one),
            Err(why) => {
                self.shared.state.lock().unwrap().running = false;
                return Err(Error::new(500, why.to_string()));
            }
        }
        drop(thread);
        Ok(self.state())
    }

    pub fn is_running(&self) -> bool {
        self.shared.state.lock().unwrap().running
    }

    /// Asks the job that runs to end. It is over when `state` says so.
    pub fn stop(&self) -> bool {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.state.lock().unwrap().running
    }

    /// Ends the job and waits until nothing of it is left.
    pub fn close(&self) {
        self.stop();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

struct Job {
    tools: Tools,
    session: PathBuf,
    recordings: Arc<Service>,
    shared: Arc<Shared>,
    start: Start,
    began: Instant,
}

/// What a job came to.
struct Done {
    outcome: &'static str,
    replay: Option<u64>,
    /// The best machine, by its number in that replay.
    site: Option<usize>,
}

/// What a short look at one site came to.
struct Look {
    /// Its number in the short replay.
    nth: usize,
    /// Zero when it is not a machine.
    weight: f64,
    sure: bool,
    /// The look already has all of its steps.
    whole: bool,
    /// What an answer says of it.
    told: Value,
}

type Step<T> = std::result::Result<T, String>;

impl Job {
    fn run(self) {
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.work()));
        let ended = ended.unwrap_or_else(|_| {
            Err("The search for the machine failed; this is a fault of the program".into())
        });
        let mut state = self.shared.state.lock().unwrap();
        state.running = false;
        state.done = None;
        state.seconds = self.began.elapsed().as_secs_f64();
        match ended {
            Ok(done) => {
                state.doing = "Done".into();
                state.outcome = Some(done.outcome);
                state.replay = done.replay;
                state.site = done.site;
            }
            Err(_) if self.shared.stop.load(Ordering::Relaxed) => {
                state.doing = "Stopped".into();
                state.outcome = Some("stopped");
            }
            Err(why) => {
                state.doing = "Failed".into();
                state.outcome = Some("failed");
                state.error = Some(why);
            }
        }
    }

    fn say(&self, doing: impl Into<String>, done: Option<f64>) {
        let mut state = self.shared.state.lock().unwrap();
        state.doing = doing.into();
        state.done = done;
        state.seconds = self.began.elapsed().as_secs_f64();
    }

    fn go_on(&self) -> Step<()> {
        if self.shared.stop.load(Ordering::Relaxed) {
            Err("stopped".into())
        } else {
            Ok(())
        }
    }

    fn work(&self) -> Step<Done> {
        let stream = self.stream()?;
        self.shared.state.lock().unwrap().stream = Some(stream);
        // The steps of the recording say where the code chooses. A light recording
        // has none, but any replay of it does.
        let mut own: Vec<Ended> = Vec::new();
        let reader = match self.with_steps(stream)? {
            Some(reader) => reader,
            None => {
                let plain = self.replay(
                    stream,
                    None,
                    "Running the recorded code once, to see where it chooses",
                )?;
                own.push(plain);
                let folder = own[0].folder.clone();
                self.recordings
                    .reader(&folder, stream)
                    .map_err(|error| error.to_string())?
            }
        };
        let sites = self.sites(&reader)?;
        drop(reader);
        if sites.is_empty() {
            return Ok(Done {
                outcome: "no_dispatcher",
                replay: None,
                site: None,
            });
        }
        let ended = self.follow(stream, &sites);
        // What was only a way to the states goes, once there are some. The replay
        // with the states holds every step as well.
        if ended.is_ok() {
            own.into_iter().for_each(|one| self.remove(one));
        }
        ended
    }

    /// The stream the request names, or the longest one of a document, or the longest.
    fn stream(&self) -> Step<u64> {
        let recording = self
            .recordings
            .recording(&self.session)
            .map_err(|error| error.to_string())?;
        let recording = recording
            .ok_or("This session has no recording. Start a session with a light recording first")?;
        let manifest = recording.manifest.as_ref();
        if manifest.is_some_and(|manifest| !manifest.closed) {
            return Err("The session is still being recorded. End it first; a replay needs the whole recording".into());
        }
        let numbers = recording.stream_numbers();
        if let Some(stream) = self.start.stream {
            let there = numbers.contains(&stream);
            return there
                .then_some(stream)
                .ok_or_else(|| format!("The recording has no stream {stream}"));
        }
        let long = |stream: &u64| {
            manifest
                .and_then(|manifest| manifest.stream(*stream))
                .map_or((false, 0), |one| (one.thread_kind == 1, one.words))
        };
        numbers
            .into_iter()
            .max_by_key(long)
            .ok_or_else(|| "The recording is empty".into())
    }

    /// The stream with its steps: the recording's own, or that of a replay that is
    /// there already.
    fn with_steps(&self, stream: u64) -> Step<Option<Arc<StreamReader>>> {
        let reader = self
            .recordings
            .reader(&self.session, stream)
            .map_err(|error| error.to_string())?;
        if reader.expect_steps().is_ok() {
            return Ok(Some(reader));
        }
        let replays = replays::list(&self.session).map_err(|error| error.to_string())?;
        for replay in replays.iter().rev() {
            if !replay.verdict.starts_with("matched") || replay.recorded_stream != Some(stream) {
                continue;
            }
            let folder = self
                .session
                .join(replays::FOLDER)
                .join(replay.number.to_string());
            if let Ok(reader) = self.recordings.reader(&folder, stream)
                && reader.expect_steps().is_ok()
            {
                return Ok(Some(reader));
            }
        }
        Ok(None)
    }

    /// The places that choose between many handlers, the likeliest first.
    fn sites(&self, reader: &StreamReader) -> Step<Vec<Site>> {
        loop {
            self.go_on()?;
            let progress = reader.progress().map_err(|error| error.to_string())?;
            if progress.complete {
                break;
            }
            let done = progress.indexed_words as f64 / progress.words.max(1) as f64;
            self.say("Reading the steps of the recording", Some(done.min(1.0)));
            std::thread::sleep(WAIT);
        }
        self.say("Looking for code that chooses between many handlers", None);
        let limit = if self.start.only.is_some() {
            NAMED
        } else {
            LOOKED * 2
        };
        let ranking = reader
            .dispatchers(limit, SEARCH)
            .map_err(|error| error.to_string())?;
        let mut found = ranking.dispatchers.iter();
        let Some(only) = &self.start.only else {
            return Ok(found
                .filter_map(|one| Site::new(reader, one))
                .take(LOOKED)
                .collect());
        };
        let is_it = |one: &&Dispatcher| {
            let function = &one.function;
            let named = (function.kind, function.id, function.function, one.offset);
            named == (only.kind.as_str(), only.id, only.function, only.offset)
        };
        let one = found
            .find(is_it)
            .ok_or("The recording has no such dispatcher; get_recording_dispatchers lists them")?;
        let site = Site::new(reader, one)
            .ok_or("The recording does not hold the source of this dispatcher")?;
        Ok(vec![site])
    }

    /// A short look at each site, and then every step of those that are machines.
    fn follow(&self, stream: u64, sites: &[Site]) -> Step<Done> {
        let all: Vec<&Site> = sites.iter().collect();
        let most = self.start.most_steps;
        if self.start.only.is_some() {
            let full = self.replay(stream, Some((&all, most)), "Keeping every step")?;
            return Ok(Done {
                outcome: "followed",
                replay: Some(full.number),
                site: Some(0),
            });
        }
        let scout_steps = most.map_or(SCOUT, |most| most.min(SCOUT));
        let scout = self.replay(
            stream,
            Some((&all, Some(scout_steps))),
            "Looking at how each of them works",
        )?;
        // The recipe has those in JavaScript first.
        let ordered: Vec<&Site> = sites
            .iter()
            .filter(|site| !site.wasm)
            .chain(sites.iter().filter(|site| site.wasm))
            .collect();
        let mut looked: Vec<Look> = Vec::new();
        for (nth, site) in ordered.iter().enumerate() {
            self.go_on()?;
            self.say(
                format!(
                    "Looking for registers and a stack ({} of {})",
                    nth + 1,
                    ordered.len()
                ),
                Some(nth as f64 / ordered.len() as f64),
            );
            looked.push(self.look(&scout.folder, nth, site, scout_steps)?);
        }
        let told: Vec<Value> = looked.iter().map(|one| one.told.clone()).collect();
        keep(&scout.folder, &told);
        self.shared.state.lock().unwrap().looked_at = told;
        looked.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        let best = looked.first().filter(|one| one.weight > 0.0);
        let Some(best) = best else {
            // The short look stays: it shows what was looked at.
            return Ok(Done {
                outcome: "no_machine",
                replay: Some(scout.number),
                site: None,
            });
        };
        // Far weaker ones are left to be asked for, and guesses beside a sure one.
        let is_one = |one: &&Look| one.weight * 20.0 >= best.weight && (one.sure || !best.sure);
        let machines: Vec<&Look> = looked.iter().filter(is_one).collect();
        if machines.iter().all(|one| one.whole) {
            return Ok(Done {
                outcome: "followed",
                replay: Some(scout.number),
                site: Some(best.nth),
            });
        }
        // In the order of the recipe, so that each keeps what was found of it.
        let mut machines = machines;
        machines.sort_by_key(|one| one.nth);
        let site = machines.iter().position(|one| one.nth == best.nth);
        let chosen: Vec<&Site> = machines.iter().map(|one| ordered[one.nth]).collect();
        let full = self.replay(stream, Some((&chosen, most)), "Keeping every step")?;
        let told = machines.iter().enumerate().map(|(site, one)| {
            let mut told = one.told.clone();
            told["site"] = json!(site);
            told
        });
        keep(&full.folder, &told.collect::<Vec<_>>());
        // The sites are numbered anew, and those left out have no states.
        for one in &mut self.shared.state.lock().unwrap().looked_at {
            let nth = one["site"].as_u64().map(|nth| nth as usize);
            one["site"] = json!(machines.iter().position(|kept| Some(kept.nth) == nth));
        }
        self.remove(scout);
        Ok(Done {
            outcome: "followed",
            replay: Some(full.number),
            site,
        })
    }

    /// Whether one site of the short replay is a machine.
    fn look(&self, folder: &Path, nth: usize, site: &Site, most: u64) -> Step<Look> {
        let mut told = json!({"site": nth, "dispatcher": site.told, "verdict": "none", "sure": null, "steps": 0, "note": "The replay did not come to it."});
        let file = open_file(&folder.join(STATES))
            .map_err(|why| format!("The replay kept no states: {why}"))?;
        let machine = machine::read(file, nth as u64).map_err(|error| error.to_string())?;
        let Some(machine) = machine.filter(|machine| machine.steps() > 1) else {
            return Ok(Look {
                nth,
                weight: 0.0,
                sure: false,
                whole: false,
                told,
            });
        };
        let steps = machine.steps();
        let open = Open::new(machine, Chosen::default());
        let (verdict, note) = open.model.verdict();
        told["steps"] = json!(steps);
        told["verdict"] = json!(recipe::verdict_word(verdict));
        if let Verdict::Vm(sure) = verdict {
            told["sure"] = json!(sure);
        }
        told["note"] = json!(note);
        let sure = matches!(verdict, Verdict::Vm(Sure::Strong | Sure::Likely));
        Ok(Look {
            nth,
            weight: open.model.weight(),
            sure,
            whole: u64::from(steps) < most,
            told,
        })
    }

    fn replay(
        &self,
        stream: u64,
        follow: Option<(&[&Site], Option<u64>)>,
        doing: &str,
    ) -> Step<Ended> {
        self.go_on()?;
        self.say(doing, None);
        let (recipe, told) = follow
            .map(|(sites, most)| recipe::recipe(sites, most))
            .unzip();
        let file = recipe.map(|recipe| in_a_file(&recipe)).transpose()?;
        let progress = |bytes| {
            let mut state = self.shared.state.lock().unwrap();
            state.states_bytes = bytes;
            state.seconds = self.began.elapsed().as_secs_f64();
        };
        let path = file.as_ref().map(|file| file.path());
        let ended = self
            .tools
            .replay(&self.session, stream, path, &self.shared.stop, progress)?;
        if ended.verdict == "left" && follow.is_none() {
            return Err(format!(
                "The replay did not run as the recording did (replay {} says where it left), so what it shows cannot be trusted",
                ended.number
            ));
        }
        let size =
            std::fs::symlink_metadata(ended.folder.join(STATES)).map_or(0, |found| found.len());
        progress(size);
        if let Some(told) = told {
            keep(
                &ended.folder,
                &told
                    .into_iter()
                    .map(|one| json!({"dispatcher": one}))
                    .collect::<Vec<_>>(),
            );
        }
        Ok(ended)
    }

    /// Removes a replay this job made and needs no longer.
    fn remove(&self, one: Ended) {
        self.recordings.forget(&one.folder);
        let _ = std::fs::remove_dir_all(&one.folder);
    }
}

/// Writes beside the states what is known of each site. Only a help for whoever
/// reads them: without it the sites have no names.
fn keep(folder: &Path, sites: &[Value]) {
    let path = folder.join(FOLLOWED);
    let known = json!({"schema": "reb-vm-followed-v1", "sites": sites}).to_string();
    let _ = std::fs::remove_file(&path);
    let _ = crate::write_private_noclobber(&path, known.as_bytes());
}

/// A recipe in a file of its own, which goes with what is returned.
fn in_a_file(recipe: &Value) -> Step<tempfile::NamedTempFile> {
    let write = || {
        let mut file = tempfile::Builder::new()
            .prefix("reb-recipe-")
            .suffix(".json")
            .tempfile()?;
        file.write_all(recipe.to_string().as_bytes())?;
        file.flush()?;
        Ok(file)
    };
    write().map_err(|why: std::io::Error| format!("The recipe could not be written: {why}"))
}
