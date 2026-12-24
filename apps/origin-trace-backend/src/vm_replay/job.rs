//! Finds the guest VMs of one thread of a recording and has them followed: which
//! places of the code choose between many handlers, which of those are machines by
//! a short look at each, and then every step of these.
use super::{
    STATES, Tools,
    kept::{came_to, keep, not_reached, take_the_place_of_older},
    launch::{self, Ended},
    open_file,
    recipe::{self, Site},
    session,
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
    cell::RefCell,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Dispatchers looked at in one replay, the likeliest first. The second round is
/// for a recording whose first has no machine, or none that is sure.
const ROUNDS: [usize; 2] = [6, 24];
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
    /// The thread, by the number of its stream. All of them when it is not said, those
    /// of pages and the longest first.
    pub stream: Option<u64>,
    /// Follow no more steps of each dispatcher than this.
    pub most_steps: Option<u64>,
    /// Follow this dispatcher, whatever it looks like. Its ID belongs to one thread.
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
    /// Places that choose between handlers too and were not looked at.
    not_looked_at: usize,
    /// The threads that are done, with what came of each.
    threads: Vec<Value>,
}

struct Shared {
    state: Mutex<State>,
    stop: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
}

pub struct Jobs {
    /// Every replay program there is; the recording says which one it needs.
    tools: Vec<Tools>,
    session: Option<PathBuf>,
    recordings: Arc<Service>,
    shared: Arc<Shared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The backend ends, so no other job starts.
    shut: AtomicBool,
}

impl Jobs {
    pub fn new(tools: Vec<Tools>, session: Option<PathBuf>, recordings: Arc<Service>) -> Self {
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
            shut: AtomicBool::new(false),
        }
    }

    /// The program for this session's recording, and what that says of its browser.
    fn chosen(&self) -> (&Tools, Option<u32>) {
        let session = self.session.as_deref();
        let recorded = session.and_then(|session| session::sources(session, &self.recordings));
        (launch::chosen(&self.tools, recorded), recorded)
    }

    pub fn tools(&self) -> Value {
        let (tools, recorded) = self.chosen();
        tools.describe(recorded)
    }

    /// The job that runs, or the last one. `null` when none was started.
    pub fn state(&self) -> Value {
        let state = self.shared.state().clone();
        if state.id == 0 {
            return Value::Null;
        }
        json!({
            "id": state.id, "stream": state.stream, "running": state.running,
            "doing": state.doing, "done": state.done, "states_bytes": state.states_bytes,
            "seconds": (state.seconds * 10.0).round() / 10.0,
            "outcome": state.outcome, "error": state.error, "replay": state.replay, "site": state.site,
            "looked_at": state.looked_at, "not_looked_at": state.not_looked_at,
            "threads": state.threads,
        })
    }

    /// Starts one. Only one runs at a time: each fills the disk and a processor.
    pub fn start(&self, start: Start) -> Result<Value> {
        let (tools, recorded) = self.chosen();
        if let Some(why) = tools.missing() {
            return Err(Error::new(409, why).with_code(Code::StateConflict));
        }
        let session = self
            .session
            .clone()
            .ok_or_else(|| Error::new(404, "This backend has no session folder"))?;
        let conflict = |why: &str| Err(Error::conflict(why).with_code(Code::StateConflict));
        let mut thread = self.thread.lock().unwrap();
        if self.shut.load(Ordering::Relaxed) {
            return conflict("This backend is closing");
        }
        if self.is_running() {
            return conflict(
                "A replay for the states of a VM is running already; stop it or wait for it",
            );
        }
        if let Some(before) = thread.take() {
            let _ = before.join();
        }
        session::has_ended(&session, &self.recordings)?;
        let Some(lock) = session::lock(&session)? else {
            return conflict(
                "Another Origin Trace backend is replaying this session for the states of a VM; stop it there or wait for it",
            );
        };
        {
            let mut state = self.shared.state();
            // Before anyone can see that it runs: a stop from then on is for this one.
            self.shared.stop.store(false, Ordering::Relaxed);
            *state = State {
                id: state.id + 1,
                stream: start.stream,
                running: true,
                doing: "Looking at the recording".into(),
                ..State::default()
            };
        }
        let job = Job {
            tools: tools.clone(),
            other_build: tools.other_build(recorded),
            session,
            recordings: self.recordings.clone(),
            shared: self.shared.clone(),
            start,
            began: Instant::now(),
            made: RefCell::default(),
            short: RefCell::default(),
            _lock: lock,
        };
        let spawned = std::thread::Builder::new()
            .name("vm-replay".into())
            .spawn(move || job.run());
        match spawned {
            Ok(one) => *thread = Some(one),
            Err(why) => {
                self.shared.state().running = false;
                return Err(Error::new(500, why.to_string()));
            }
        }
        drop(thread);
        Ok(self.state())
    }

    /// Whether there is a recording that a replay can be made of ([`session::recorded`]).
    pub fn recording(&self) -> Result<&'static str> {
        match &self.session {
            Some(session) => session::recorded(session, &self.recordings),
            None => Ok("none"),
        }
    }

    pub fn is_running(&self) -> bool {
        self.shared.state().running
    }

    /// Asks the job that runs to end. It is over when `state` says so.
    pub fn stop(&self) -> bool {
        let state = self.shared.state();
        self.shared.stop.store(true, Ordering::Relaxed);
        state.running
    }

    /// Ends the job and waits until nothing of it is left.
    pub fn close(&self) {
        // Whoever starts one holds this until it runs, and what is asked of it before
        // that is lost.
        let mut thread = self.thread.lock().unwrap();
        self.stop();
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
    }

    /// The same, and no other job can be started.
    pub fn shut(&self) {
        self.shut.store(true, Ordering::Relaxed);
        self.close();
    }
}

struct Job {
    tools: Tools,
    /// What there is to say when the recording is of another browser than the program.
    other_build: Option<String>,
    session: PathBuf,
    recordings: Arc<Service>,
    shared: Arc<Shared>,
    start: Start,
    began: Instant,
    /// The replays it made and did not remove.
    made: RefCell<Vec<PathBuf>>,
    /// The short look a machine was found in: its replay, and its number there.
    short: RefCell<Option<(u64, usize)>>,
    /// No other backend makes replays of this session until it is gone.
    _lock: File,
}

/// What a job came to.
struct Done {
    outcome: &'static str,
    replay: Option<u64>,
    /// The best machine, by its number in that replay.
    site: Option<usize>,
    /// What went wrong beside it.
    error: Option<String>,
}

/// What a short look at one site came to.
struct Look<'a> {
    site: &'a Site,
    /// The short replay it was seen in, and its number there.
    round: usize,
    nth: usize,
    /// Zero when it is not a machine.
    weight: f64,
    sure: bool,
    /// The look already has all of its steps.
    whole: bool,
    /// What an answer says of it.
    told: Value,
}

impl Look<'_> {
    fn place(&self) -> (usize, usize) {
        (self.round, self.nth)
    }
}

type Step<T> = std::result::Result<T, String>;

impl Job {
    fn run(self) {
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.work().inspect(|done| self.take_over(done))
        }));
        let ended = ended.unwrap_or_else(|_| {
            Err("The search for the machine failed; this is a fault of the program".into())
        });
        let mut state = self.shared.state();
        state.running = false;
        state.done = None;
        state.seconds = self.began.elapsed().as_secs_f64();
        match ended {
            Ok(done) => {
                let failed = done.outcome == "failed";
                state.doing = if failed { "Failed" } else { "Done" }.into();
                state.outcome = Some(done.outcome);
                state.replay = done.replay;
                state.site = done.site;
                state.error = done.error;
            }
            Err(why) => {
                // The steps of the short look are there all the same.
                if let Some((replay, site)) = self.short.take() {
                    (state.replay, state.site) = (Some(replay), Some(site));
                }
                if self.shared.stop.load(Ordering::Relaxed) {
                    state.doing = "Stopped".into();
                    state.outcome = Some("stopped");
                } else {
                    state.doing = "Failed".into();
                    state.outcome = Some("failed");
                    state.error = Some(why);
                }
            }
        }
        // The likely reason, whatever else it says.
        if state.outcome == Some("failed")
            && let Some(other) = &self.other_build
        {
            let why = state.error.take().unwrap_or_default();
            state.error = Some(format!("{other}.\n{why}"));
        }
        if let Some(replay) = state.replay {
            let folder = self.session.join(replays::FOLDER).join(replay.to_string());
            came_to(
                &folder,
                json!({
                    "outcome": state.outcome, "error": state.error,
                    "not_looked_at": state.not_looked_at, "threads": state.threads,
                }),
            );
        }
    }

    fn say(&self, doing: impl Into<String>, done: Option<f64>) {
        let mut state = self.shared.state();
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

    /// One thread after the other, the longest page first, until one has a machine.
    /// With none in any, the first that could be searched is what is shown. When one
    /// could not be searched, nobody knows that there is none, so the job failed.
    fn work(&self) -> Step<Done> {
        let mut shown: Option<(Done, State)> = None;
        let mut failed: Vec<(u64, String)> = Vec::new();
        let streams = self.streams()?;
        for stream in &streams {
            let stream = *stream;
            let ended = self.thread(stream);
            let (outcome, error) = match &ended {
                Ok(done) => (done.outcome, done.error.as_ref()),
                Err(why) => ("failed", Some(why)),
            };
            let told = json!({"stream": stream, "outcome": outcome, "error": error});
            self.shared.state().threads.push(told);
            let found = match &ended {
                Ok(done) => !matches!(done.outcome, "no_machine" | "no_dispatcher"),
                Err(_) => self.short.borrow().is_some(),
            };
            if found || self.shared.stop.load(Ordering::Relaxed) {
                if let Some((shown, _)) = &shown {
                    self.forget(shown);
                }
                return ended;
            }
            match ended {
                Ok(done) if shown.is_some() => self.forget(&done),
                Ok(done) => shown = Some((done, self.shared.state().clone())),
                Err(why) => failed.push((stream, why)),
            }
        }
        let why = match &failed[..] {
            [(_, why)] if streams.len() == 1 => Some(why.clone()),
            [] => None,
            failed => Some(unsearched(failed)),
        };
        let Some((mut done, told)) = shown else {
            return Err(why.unwrap_or("The recording is empty".into()));
        };
        if why.is_some() {
            (done.outcome, done.error) = ("failed", why);
        }
        let mut state = self.shared.state();
        state.stream = told.stream;
        state.looked_at = told.looked_at;
        state.not_looked_at = told.not_looked_at;
        Ok(done)
    }

    /// What one thread came to. When that is nothing that can be read, nothing it made
    /// stays.
    fn thread(&self, stream: u64) -> Step<Done> {
        let before = self.made.borrow().len();
        let ended = self.search(stream);
        if ended.is_err() {
            let short = self.short.borrow().map(|one| one.0.to_string());
            let made: Vec<PathBuf> = self.made.borrow()[before..].to_vec();
            for folder in made {
                if folder.file_name().and_then(|name| name.to_str()) != short.as_deref() {
                    self.remove(&folder);
                }
            }
        }
        ended
    }

    fn search(&self, stream: u64) -> Step<Done> {
        {
            let mut state = self.shared.state();
            state.stream = Some(stream);
            state.looked_at = Vec::new();
            state.not_looked_at = 0;
        }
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
            own.iter().for_each(|one| self.remove(&one.folder));
            return Ok(Done {
                outcome: "no_dispatcher",
                replay: None,
                site: None,
                error: None,
            });
        }
        let ended = self.follow(stream, &sites);
        // What was only a way to the states goes, once there are some. The replay
        // with the states holds every step as well.
        if ended.is_ok() {
            own.iter().for_each(|one| self.remove(&one.folder));
        }
        ended
    }

    /// The stream the request names, or all of them: those of documents first, and the
    /// longest first.
    fn streams(&self) -> Step<Vec<u64>> {
        let recording = self
            .recordings
            .recording(&self.session)
            .map_err(|error| error.to_string())?;
        let recording = recording
            .ok_or("This session has no recording. Start a session with a light recording first")?;
        let manifest = recording.manifest.as_ref();
        let numbers = recording.stream_numbers();
        if let Some(stream) = self.start.stream {
            let there = numbers.contains(&stream);
            return there
                .then(|| vec![stream])
                .ok_or_else(|| format!("The recording has no stream {stream}"));
        }
        if self.start.only.is_some() && numbers.len() > 1 {
            return Err(
                "The ID of a dispatcher belongs to one thread, so name that as well: stream, as get_recording_dispatchers had it".into(),
            );
        }
        let long = |stream: &u64| {
            manifest
                .and_then(|manifest| manifest.stream(*stream))
                .map_or((false, 0), |one| (one.thread_kind == 1, one.words))
        };
        let mut numbers: Vec<u64> = numbers.into_iter().collect();
        numbers.sort_by_key(|stream| std::cmp::Reverse(long(stream)));
        Ok(numbers)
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
        let ranking = reader
            .dispatchers(NAMED, SEARCH)
            .map_err(|error| error.to_string())?;
        let mut found = ranking.dispatchers.iter();
        let Some(only) = &self.start.only else {
            return Ok(found.filter_map(|one| Site::new(reader, one)).collect());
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

    /// A short look at the likeliest sites, and then every step of those that are
    /// machines.
    fn follow(&self, stream: u64, sites: &[Site]) -> Step<Done> {
        let most = self.start.most_steps;
        if self.start.only.is_some() {
            let all: Vec<&Site> = sites.iter().collect();
            let full = self.replay(stream, Some((&all, most)), "Keeping every step")?;
            if let Some(why) = not_reached(&full.folder, 0) {
                self.remove(&full.folder);
                return Ok(Done {
                    outcome: "not_reached",
                    replay: None,
                    site: None,
                    error: Some(full.left.unwrap_or(why)),
                });
            }
            return Ok(Done {
                outcome: "followed",
                replay: Some(full.number),
                site: Some(0),
                error: None,
            });
        }
        let mut scouts: Vec<Ended> = Vec::new();
        let mut looked: Vec<Look> = Vec::new();
        let mut left = sites;
        for count in ROUNDS {
            if left.is_empty() || looked.iter().any(|one| one.sure) {
                break;
            }
            let (now, rest) = left.split_at(count.min(left.len()));
            left = rest;
            let (scout, mut found) = self.round(stream, scouts.len(), now)?;
            if let Some(why) = &scout.left
                && !found.iter().any(|one| one.sure)
            {
                // It went its own way, so what it did not come to says nothing.
                return Err(why.clone());
            }
            scouts.push(scout);
            looked.append(&mut found);
            let mut state = self.shared.state();
            state.looked_at = looked.iter().map(|one| one.told.clone()).collect();
            state.not_looked_at = left.len();
        }
        let best = looked.iter().max_by(|a, b| {
            let first = b.place().cmp(&a.place());
            // A guess stays behind a sure one, however long it ran.
            let sure = a.sure.cmp(&b.sure);
            sure.then(a.weight.total_cmp(&b.weight)).then(first)
        });
        let Some(best) = best.filter(|one| one.weight > 0.0) else {
            // The first look stays: it shows what was looked at.
            return Ok(self.end("no_machine", scouts, 0, &looked, None));
        };
        // Far weaker ones are left to be asked for, and guesses beside a sure one.
        // They stay in the order of the recipe, so that each keeps what was found.
        let is_one = |one: &&Look| one.weight * 20.0 >= best.weight && (one.sure || !best.sure);
        let machines: Vec<&Look> = looked.iter().filter(is_one).collect();
        if machines
            .iter()
            .all(|one| one.whole && one.round == best.round)
        {
            return Ok(self.end("followed", scouts, best.round, &looked, Some(best.nth)));
        }
        let mut machines = machines;
        machines.sort_by_key(|one| (one.site.wasm, one.place()));
        let chosen: Vec<&Site> = machines.iter().map(|one| one.site).collect();
        *self.short.borrow_mut() = Some((scouts[best.round].number, best.nth));
        let full = self.replay(stream, Some((&chosen, most)), "Keeping every step")?;
        let number = |one: &Look| {
            let mut kept = machines.iter();
            kept.position(|kept| kept.place() == one.place())
        };
        let told = |one: &Look| {
            let mut told = one.told.clone();
            told["site"] = json!(number(one));
            told
        };
        let kept: Vec<Value> = machines.iter().map(|one| told(one)).collect();
        if let Some(why) = number(best).and_then(|nth| not_reached(&full.folder, nth)) {
            return Err(full.left.unwrap_or(why));
        }
        self.short.take();
        keep(&full.folder, &kept);
        self.shared.state().looked_at = looked.iter().map(told).collect();
        scouts.iter().for_each(|one| self.remove(&one.folder));
        Ok(Done {
            outcome: "followed",
            replay: Some(full.number),
            site: number(best),
            error: None,
        })
    }

    /// Ends with one of the short replays. The numbers of the sites are those of
    /// that one, and the others go.
    fn end(
        &self,
        outcome: &'static str,
        scouts: Vec<Ended>,
        kept: usize,
        looked: &[Look],
        site: Option<usize>,
    ) -> Done {
        let told = looked.iter().map(|one| {
            let mut told = one.told.clone();
            if one.round != kept {
                told["site"] = Value::Null;
            }
            told
        });
        self.shared.state().looked_at = told.collect();
        let mut replay = None;
        for (round, one) in scouts.into_iter().enumerate() {
            if round == kept {
                replay = Some(one.number);
            } else {
                self.remove(&one.folder);
            }
        }
        Done {
            outcome,
            replay,
            site,
            error: None,
        }
    }

    /// Replays the start of some sites and says of each what it is.
    fn round<'a>(
        &self,
        stream: u64,
        round: usize,
        sites: &'a [Site],
    ) -> Step<(Ended, Vec<Look<'a>>)> {
        let steps = self.start.most_steps.map_or(SCOUT, |most| most.min(SCOUT));
        // The recipe has those in JavaScript first.
        let mut ordered: Vec<&Site> = sites.iter().collect();
        ordered.sort_by_key(|site| site.wasm);
        let scout = self.replay(
            stream,
            Some((&ordered, Some(steps))),
            "Looking at how each of them works",
        )?;
        let mut looked = Vec::new();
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
            let mut one = self.look(&scout.folder, nth, site, steps)?;
            one.round = round;
            looked.push(one);
        }
        let told: Vec<Value> = looked.iter().map(|one| one.told.clone()).collect();
        keep(&scout.folder, &told);
        Ok((scout, looked))
    }

    /// Whether one site of the short replay is a machine.
    fn look<'a>(&self, folder: &Path, nth: usize, site: &'a Site, most: u64) -> Step<Look<'a>> {
        let mut told = json!({"site": nth, "dispatcher": site.told, "verdict": "none", "sure": null, "steps": 0, "note": null});
        let file = open_file(&folder.join(STATES))
            .map_err(|why| format!("The replay kept no states: {why}"))?;
        let machine = machine::read(file, nth as u64).map_err(|error| error.to_string())?;
        let steps = machine.as_ref().map_or(0, |machine| machine.steps());
        let Some(machine) = machine.filter(|_| steps > 1) else {
            told["steps"] = json!(steps);
            told["note"] = json!(match not_reached(folder, nth) {
                Some(why) => format!("{why}."),
                None => "It chose a handler once only, which shows nothing.".into(),
            });
            return Ok(Look {
                site,
                round: 0,
                nth,
                weight: 0.0,
                sure: false,
                whole: false,
                told,
            });
        };
        let open = Open::search(machine, Chosen::default(), &self.shared.stop).ok_or("stopped")?;
        let (verdict, note) = open.model.verdict();
        told["steps"] = json!(steps);
        told["verdict"] = json!(recipe::verdict_word(verdict));
        if let Verdict::Vm(sure) = verdict {
            told["sure"] = json!(sure);
        }
        told["note"] = json!(note);
        let sure = matches!(verdict, Verdict::Vm(Sure::Strong | Sure::Likely));
        Ok(Look {
            site,
            round: 0,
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
            let mut state = self.shared.state();
            state.states_bytes = bytes;
            state.seconds = self.began.elapsed().as_secs_f64();
        };
        let path = file.as_ref().map(|file| file.path());
        let ended = self
            .tools
            .replay(&self.session, stream, path, &self.shared.stop, progress)?;
        self.made.borrow_mut().push(ended.folder.clone());
        if follow.is_none()
            && let Some(why) = &ended.left
        {
            return Err(why.clone());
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

    /// Removes the older replays that the one this job ended with has all of, so that
    /// each new search does not add another.
    fn take_over(&self, done: &Done) {
        let good = matches!(done.outcome, "followed" | "no_machine");
        for folder in done
            .replay
            .filter(|_| good)
            .map(|one| take_the_place_of_older(&self.session, one))
            .into_iter()
            .flatten()
        {
            self.remove(&folder);
        }
    }

    /// Removes the replay a thread without a machine ended with.
    fn forget(&self, ended: &Done) {
        if let Some(one) = ended.replay {
            self.remove(&self.session.join(replays::FOLDER).join(one.to_string()));
        }
    }

    /// Removes a replay this job made and needs no longer.
    fn remove(&self, folder: &Path) {
        self.recordings.forget(folder);
        let _ = std::fs::remove_dir_all(folder);
        self.made.borrow_mut().retain(|one| one != folder);
    }
}

/// The threads that could not be searched, each reason once.
fn unsearched(failed: &[(u64, String)]) -> String {
    let mut whys: Vec<(&str, Vec<String>)> = Vec::new();
    for (stream, why) in failed {
        let stream = stream.to_string();
        match whys.iter_mut().find(|one| one.0 == why) {
            Some(one) => one.1.push(stream),
            None => whys.push((why, vec![stream])),
        }
    }
    let line = |(why, streams): &(&str, Vec<String>)| match &streams[..] {
        [all @ .., last] if !all.is_empty() => format!(
            "Threads {} and {last} could not be searched, so a VM can still be in them: {why}",
            all.join(", ")
        ),
        all => format!(
            "Thread {} could not be searched, so a VM can still be in it: {why}",
            all.concat()
        ),
    };
    whys.iter().map(line).collect::<Vec<_>>().join("\n")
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
