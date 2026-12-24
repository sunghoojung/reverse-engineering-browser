//! Runs the launcher of the replays, and stops it.
use super::{STATES, read_report};
use crate::{config::Options, recording_stream::replays};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    path::{Component, Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const LOOK_EVERY: Duration = Duration::from_millis(50);
const TELL_EVERY: Duration = Duration::from_millis(500);
/// How long the launcher has to end the program it started when it is asked to.
const GRACE: Duration = Duration::from_secs(10);
/// How long until it is asked again: Python loses what it hears while it starts.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// How long a program that was killed has to be gone.
const GONE: Duration = Duration::from_secs(5);
/// How much of what the launcher prints is kept.
const MOST_SAID: u64 = 1 << 20;

/// The dump of a document's global, and of each kind of thread that has another
/// one (`thread_kind` of a recording), as `collect.mjs` names them.
const PAGE_DUMP: &str = "window.json";
const WORKER_DUMPS: [(u64, &str, &str); 4] = [
    (2, "worker.json", "dedicated worker"),
    (3, "shared-worker.json", "shared worker"),
    (4, "service-worker.json", "service worker"),
    (6, "audio-worklet.json", "audio worklet"),
];
/// V8's own data, which the browser's build leaves beside the program.
const PROGRAM_DATA: [&str; 2] = ["icudtl.dat", "snapshot_blob.bin"];
/// What the launcher names when no dump that was given is of the thread's global.
const DUMPED_BY: &str = "tools/global-shape/collect.mjs";
const PROGRAM: &str = "reb-replay/reb-replay";
const LAUNCHER: &str = "replay-recording.py";
/// The app that carries the replay program of the browser it was released with.
const RELEASED: &str = "Origin Trace.app/Contents/Resources";
/// What runs the launcher.
const PYTHON: &str = "/usr/bin/python3";
/// What a release says of its program, beside it (`tools/replay_package.py`).
const RECORD: &str = "replay-program.json";

/// The browser build a program was made with, as the record beside it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Build {
    pub release: String,
    /// The digest of its V8 sources, which that browser writes into each recording.
    pub sources: u32,
}

impl Build {
    fn beside(program: &Path) -> Option<Self> {
        let record = read_report(&program.with_file_name(RECORD))?;
        let sources = u32::from_str_radix(record["sources"].as_str()?, 16).ok()?;
        Some(Self {
            release: record["release"].as_str()?.to_owned(),
            sources,
        })
    }
}

/// One replay program, and the launcher and dumps it is run with.
#[derive(Clone, Debug)]
pub struct Tools {
    pub launcher: PathBuf,
    pub program: PathBuf,
    /// Not known of a program that somebody built and put there.
    pub build: Option<Build>,
    /// The program was named, and not looked for.
    pub named: bool,
    pub global: Option<PathBuf>,
    pub worker_globals: Vec<PathBuf>,
}

/// How a replay ended.
pub struct Ended {
    pub number: u64,
    pub folder: PathBuf,
    /// Where it took another way than the recording, when it did.
    pub left: Option<String>,
}

/// A path without its `..`, for a message.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        if part != Component::ParentDir || !plain.pop() {
            plain.push(part);
        }
    }
    plain
}

/// The folder an executable is in, or the one its app bundle is in.
fn beside(executable: &Path) -> Option<&Path> {
    let bundle = executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"));
    bundle.unwrap_or(executable).parent()
}

/// Where the replay program is looked for, best first. It belongs to one build of the
/// browser. A release has it in its app, and that app can stand beside a backend of a
/// source checkout or beside the browser. One that was built stands beside the browser:
/// in a folder `reb-replay` with its dumps, or as the build leaves it in its output folder.
fn programs(own: Option<&Path>, browser: Option<&Path>) -> Vec<PathBuf> {
    let mut all = Vec::new();
    if let Some(own) = own.and_then(Path::parent) {
        all.extend([own.join(PROGRAM), own.join("../Resources").join(PROGRAM)]);
    }
    for folder in [own, browser].into_iter().flatten().filter_map(beside) {
        all.extend([
            folder.join(PROGRAM),
            folder.join("reb-replay"),
            folder.join(RELEASED).join(PROGRAM),
        ]);
    }
    all
}

/// Why the launcher cannot run, when it cannot. On macOS `/usr/bin/python3` is always
/// there and only stands for the one of Apple's developer tools: without these it opens
/// their installer. `developer` is where they are, as `xcode-select` says it.
fn no_python(developer: Option<&Path>) -> Option<String> {
    let there = match developer {
        Some(folder) => folder.join("usr/bin/python3").is_file(),
        None => !cfg!(target_os = "macos") && Path::new(PYTHON).is_file(),
    };
    (!there).then(|| "A replay is started with Python 3, which comes with Apple's Command Line Tools, and these are not installed. Install them with `xcode-select --install`".into())
}

fn python_missing() -> Option<String> {
    // Once it is there it stays, and an answer asks for this every time.
    static THERE: OnceLock<()> = OnceLock::new();
    if THERE.get().is_some() {
        return None;
    }
    let said = cfg!(target_os = "macos")
        .then(|| {
            Command::new("/usr/bin/xcode-select")
                .arg("-p")
                .stdin(Stdio::null())
                .output()
        })
        .and_then(|output| output.ok().filter(|output| output.status.success()));
    let folder = said
        .map(|output| PathBuf::from(std::ffi::OsStr::from_bytes(output.stdout.trim_ascii_end())));
    let missing = no_python(folder.as_deref());
    if missing.is_none() {
        let _ = THERE.set(());
    }
    missing
}

/// The program for a recording: the one its browser was built with, else one of which
/// nothing is known, else one of another build, which can still match it. `recorded` is
/// what the recording says of its browser's sources (`session::sources`).
pub fn chosen(all: &[Tools], recorded: Option<u32>) -> &Tools {
    let far = |tools: &&Tools| match (&tools.build, recorded) {
        (Some(build), Some(recorded)) if build.sources == recorded => 0,
        (Some(_), Some(_)) => 2,
        _ => 1,
    };
    all.iter().min_by_key(far).expect("there is one always")
}

impl Tools {
    /// Every program there is, best first, or the place where the last one was looked
    /// for when there is none.
    pub fn all(options: &Options) -> Vec<Self> {
        let own = std::env::current_exe().ok();
        let browser = options
            .replay_browser
            .as_ref()
            .or(options.brave_binary.as_ref());
        let source = |path: &str| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path)
        };
        let first = |all: Vec<PathBuf>, last: PathBuf| {
            all.into_iter().find(|path| path.is_file()).unwrap_or(last)
        };
        let mut found = match &options.replay_program {
            Some(named) => vec![named.clone()],
            None => {
                let mut all = programs(own.as_deref(), browser.map(PathBuf::as_path));
                all.push(source("build/reb-replay/reb-replay"));
                all.retain(|path| path.is_file());
                all
            }
        };
        if found.is_empty() {
            found.push(source("build/reb-replay/reb-replay"));
        }
        let launcher = options.replay_launcher.clone().unwrap_or_else(|| {
            // Beside the backend, or in the resources of the app it is part of.
            let folder = own.as_deref().and_then(Path::parent);
            let all = folder.map(|own| ["", "../Resources"].map(|at| own.join(at).join(LAUNCHER)));
            first(
                all.into_iter().flatten().collect(),
                source("tools/replay-recording.py"),
            )
        });
        let of = |program| Self::of(options, program, launcher.clone());
        found.into_iter().map(of).collect()
    }

    fn of(options: &Options, program: PathBuf, launcher: PathBuf) -> Self {
        // The dumps belong to one build of the browser, as the program does.
        let beside = |name: &str| Some(program.with_file_name(name)).filter(|path| path.is_file());
        let worker_globals = match &options.replay_worker_global[..] {
            [] => WORKER_DUMPS
                .iter()
                .filter_map(|(_, name, _)| beside(name))
                .collect(),
            named => named.to_vec(),
        };
        Self {
            named: options.replay_program.is_some(),
            global: options.replay_global.clone().or_else(|| beside(PAGE_DUMP)),
            worker_globals,
            launcher,
            build: Build::beside(&program),
            program,
        }
    }

    /// What there is to say when the recording is not of the browser this program was
    /// built with. A replay by it can still match, and a match is one.
    pub fn other_build(&self, recorded: Option<u32>) -> Option<String> {
        let (build, recorded) = (self.build.as_ref()?, recorded?);
        let release = &build.release;
        let by = match recorded {
            sources if sources == build.sources => return None,
            0 => "by one that is older and names no V8 sources".to_owned(),
            other => format!("by one with the V8 sources {other:08x}"),
        };
        Some(format!(
            "This recording is of another browser build. The replay program here is the one of the browser of Origin Trace {release} (V8 sources {:08x}) and plays what that browser recorded; this recording was made {by}. Use the reb-replay that was built with that browser (docs/product/vm-states-v1.md, Setting it up)",
            build.sources
        ))
    }

    /// Why no replay can be started here, when none can.
    pub fn missing(&self) -> Option<String> {
        if !self.program.is_file() {
            return Some(match self.named {
                true => format!(
                    "The replay program is not here: there is no {}",
                    plain(&self.program).display()
                ),
                false => "The replay program is not installed: there is no reb-replay in Origin Trace, beside it or beside the browser. It is built with the browser and plays only what that build recorded. A release from v0.6.2 on carries the one of its browser; in a source checkout, `make replay-program` fetches that one. Or put one you built beside the browser, or name it with --replay-program or REB_REPLAY_PROGRAM (docs/product/vm-states-v1.md, Setting it up)".into(),
            });
        }
        if !self.launcher.is_file() {
            return Some(format!(
                "The launcher of replays is not here: there is no {}. Name it with --replay-launcher or REB_REPLAY_LAUNCHER",
                plain(&self.launcher).display()
            ));
        }
        if let Some(why) = python_missing() {
            return Some(why);
        }
        for dump in self.global.iter().chain(&self.worker_globals) {
            if !dump.is_file() {
                return Some(format!(
                    "The dump of the browser's global is not here: there is no {}",
                    plain(dump).display()
                ));
            }
        }
        None
    }

    /// `recorded` as in [`chosen`].
    pub fn describe(&self, recorded: Option<u32>) -> Value {
        let missing = self.missing();
        json!({
            "ready": missing.is_none(), "missing": missing,
            "browser_global": self.global.is_some(), "worker_global": !self.worker_globals.is_empty(),
            "other_build": self.other_build(recorded).filter(|_| missing.is_none()),
        })
    }

    /// Replays one stream, with a recipe when dispatchers are to be followed, and
    /// says how much was written while it runs.
    pub fn replay(
        &self,
        session: &Path,
        stream: u64,
        recipe: Option<&Path>,
        stop: &AtomicBool,
        progress: impl Fn(u64),
    ) -> Result<Ended, String> {
        let mut command = Command::new(PYTHON);
        command
            .arg("-I")
            .arg(&self.launcher)
            .arg("--session")
            .arg(session);
        command
            .arg("--program")
            .arg(&self.program)
            .arg("--confirm-offline-execution");
        command.args(["--stream", &stream.to_string()]);
        // It ends when this backend is gone, even by a kill, and a replay that no
        // answer can be read from does not stay on the disk.
        command.args(["--owner-pid", &std::process::id().to_string()]);
        command.arg("--discard-failed");
        if let Some(path) = &self.global {
            command.arg("--global").arg(path);
        }
        for path in &self.worker_globals {
            command.arg("--worker-global").arg(path);
        }
        if let Some(recipe) = recipe {
            command.arg("--values").arg(recipe);
        }
        // A group of its own, so that all of it can be ended and nothing else.
        command
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command
            .spawn()
            .map_err(|why| format!("The launcher of replays did not start: {why}"))?;
        let mut running = Running(child);
        let out = kept(running.0.stdout.take());
        let errors = kept(running.0.stderr.take());
        let mut told = Instant::now();
        let waited = loop {
            if stop.load(Ordering::Relaxed) {
                running.interrupt();
                break Err("It was stopped".into());
            }
            match running.over() {
                Ok(true) => break Ok(()),
                Ok(false) => {}
                Err(why) => break Err(format!("The launcher of replays was lost: {why}")),
            }
            if told.elapsed() >= TELL_EVERY {
                told = Instant::now();
                progress(written(session));
            }
            std::thread::sleep(LOOK_EVERY);
        };
        let status = running.end();
        // Nothing writes to them any more.
        let said = |reader: Option<std::thread::JoinHandle<String>>| {
            reader.and_then(|one| one.join().ok()).unwrap_or_default()
        };
        let (out, errors) = (said(out), said(errors));
        // Its first line is the folder, so that it is known of one that was killed.
        let (first, out) = out.split_once('\n').unwrap_or(("", &out));
        let made = replay_named(session, first);
        let ended = waited.and_then(|()| {
            let status = status.map_err(|why| format!("The launcher of replays: {why}"))?;
            let verdict = self.verdict_of(status, out, &errors)?;
            let (number, folder) = made
                .clone()
                .ok_or("The launcher did not say where the replay is")?;
            let left = (verdict == "left").then(|| self.left(&folder));
            Ok(Ended {
                number,
                folder,
                left,
            })
        });
        if ended.is_err()
            && let Some((number, folder)) = made
            && replays::open(session, number).is_err()
        {
            // Nothing reads one without an answer.
            let _ = std::fs::remove_dir_all(folder);
        }
        ended
    }

    /// The answer in the launcher's exit code, or what it says of having none.
    fn verdict_of(
        &self,
        status: ExitStatus,
        out: &str,
        errors: &str,
    ) -> Result<&'static str, String> {
        match status.code() {
            Some(0) => return Ok("matched"),
            Some(3) => return Ok("left"),
            Some(5) => return Ok("matched_incomplete"),
            _ => {}
        }
        // What comes after that line is how the program was shut in.
        let out = out.split("\nisolation: ").next().unwrap_or_default();
        let text = if errors.trim().is_empty() {
            out
        } else {
            errors
        };
        let mut why: String = match text.trim() {
            "" => format!("The replay ended with {status}"),
            text => text.chars().take(2000).collect(),
        };
        // Without them it refuses a recording, and does not say that it is for this.
        let lacks = |name: &&str| !self.program.with_file_name(name).is_file();
        let lacking: Vec<&str> = PROGRAM_DATA.into_iter().filter(lacks).collect();
        if status.code().is_some() && !lacking.is_empty() {
            why += &format!(
                ". There is no {} beside the program. The browser's build leaves that there, and the program plays nothing without it",
                lacking.join(" and no ")
            );
        }
        // It says which of its own options takes the dump, and a job has none.
        if why.contains(DUMPED_BY) {
            why += &format!(
                ". A job finds it by itself in the folder of the replay program: a page's as {PAGE_DUMP}, a worker's under the name it has"
            );
        }
        Err(why)
    }

    /// Where a replay took another way than the recording, and what it ran without.
    fn left(&self, folder: &Path) -> String {
        let run = read_report(&folder.join("run.json")).unwrap_or_default();
        let mut said = "The replay did not run as the recording did, so what it shows cannot be trusted. It took another way".to_owned();
        if let Some(word) = run["word"].as_u64() {
            said += &format!(" at word {word} of the recording");
        }
        if let Some(why) = run["why"].as_str().filter(|why| !why.is_empty()) {
            said += &format!(": {why}");
        }
        // With a dump of another kind of thread the launcher replays nothing.
        if self.global.is_none() && self.worker_globals.is_empty() {
            let worker = WORKER_DUMPS
                .iter()
                .find(|(kind, _, _)| run["thread_kind"] == *kind);
            let (name, of) = worker.map_or((PAGE_DUMP, "page"), |(_, name, of)| (*name, *of));
            said += &format!(
                ". It ran without the dump of the browser's global ({name}, beside the replay program), which the recording of a {of} needs"
            );
        }
        said
    }
}

/// The replay that a line of the launcher names, as this session has it.
fn replay_named(session: &Path, line: &str) -> Option<(u64, PathBuf)> {
    let named = Path::new(line.trim());
    let name = named.file_name()?.to_str()?;
    let number: u64 = name.parse().ok()?;
    let ours = named.parent()?.file_name()? == replays::FOLDER;
    ours.then(|| (number, session.join(replays::FOLDER).join(name)))
}

/// Reads one output of the launcher to its end, so that it never waits for a reader.
fn kept(from: Option<impl Read + Send + 'static>) -> Option<std::thread::JoinHandle<String>> {
    let mut from = from?;
    Some(std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = from.by_ref().take(MOST_SAID).read_to_end(&mut bytes);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        String::from_utf8_lossy(&bytes).into_owned()
    }))
}

/// Bytes of states of the newest replay, which is the one that runs.
fn written(session: &Path) -> u64 {
    let replays = session.join(replays::FOLDER);
    let entries = std::fs::read_dir(&replays).into_iter().flatten().flatten();
    let newest = entries
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u64>().ok())
        .max();
    let path = newest.map(|number| replays.join(number.to_string()).join(STATES));
    path.and_then(|path| std::fs::symlink_metadata(path).ok())
        .map_or(0, |found| found.len())
}

/// The launcher, which ends with whoever waits for it.
struct Running(Child);

impl Running {
    fn group(&self) -> libc::pid_t {
        // The kernel hands out no number above this type.
        self.0.id() as libc::pid_t
    }

    /// Whether it has ended. Its number stays taken until [`Running::end`], so what is
    /// sent to its group reaches nobody else.
    fn over(&self) -> std::io::Result<bool> {
        let mut found: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let how = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if unsafe { libc::waitid(libc::P_PID, self.0.id(), &mut found, how) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(found.si_signo == libc::SIGCHLD)
    }

    /// Asks it to end. Python ends the program it started before it goes.
    fn interrupt(&self) {
        let (began, mut asked) = (Instant::now(), None::<Instant>);
        while began.elapsed() < GRACE && matches!(self.over(), Ok(false)) {
            if asked.is_none_or(|asked| asked.elapsed() >= ASK_EVERY) {
                asked = Some(Instant::now());
                unsafe { libc::kill(self.group(), libc::SIGINT) };
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    /// Ends whatever is left of its group. A launcher that was killed could not end its
    /// program, which nobody would watch any more.
    fn end(&mut self) -> std::io::Result<ExitStatus> {
        let group = self.group();
        unsafe { libc::kill(-group, libc::SIGKILL) };
        let status = self.0.wait();
        let until = Instant::now() + GONE;
        while unsafe { libc::kill(-group, 0) } == 0 && Instant::now() < until {
            std::thread::sleep(LOOK_EVERY);
        }
        status
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // It is waited for already, but after a panic.
        if self.over().is_ok() {
            let _ = self.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_looked_for_beside_the_app_and_beside_the_browser() {
        let own = Path::new("/Apps/Origin Trace.app/Contents/MacOS/OriginTraceBackend");
        let browser = Path::new("/out/Brave Browser Development.app/Contents/MacOS/Brave");
        let found = programs(Some(own), Some(browser));
        let expected = [
            "/Apps/Origin Trace.app/Contents/MacOS/reb-replay/reb-replay",
            "/Apps/Origin Trace.app/Contents/MacOS/../Resources/reb-replay/reb-replay",
            "/Apps/reb-replay/reb-replay",
            "/Apps/reb-replay",
            "/Apps/Origin Trace.app/Contents/Resources/reb-replay/reb-replay",
            "/out/reb-replay/reb-replay",
            "/out/reb-replay",
            "/out/Origin Trace.app/Contents/Resources/reb-replay/reb-replay",
        ];
        assert_eq!(found, expected.map(PathBuf::from));
        // A backend that is in no bundle looks in its own folder.
        assert_eq!(
            programs(Some(Path::new("/target/release/backend")), None)[0],
            Path::new("/target/release/reb-replay/reb-replay")
        );
    }

    #[test]
    fn a_program_beside_the_browser_is_taken_with_its_dumps() {
        use clap::Parser;
        let folder = tempfile::tempdir().unwrap();
        let at = |path: &str| folder.path().join(path);
        let browser = at("Brave.app/Contents/MacOS/Brave");
        for name in ["reb-replay", "window.json", "shared-worker.json"] {
            let path = format!("reb-replay/{name}");
            std::fs::create_dir_all(at(&path).parent().unwrap()).unwrap();
            std::fs::write(at(&path), "").unwrap();
        }
        let mut options = Options::parse_from([Path::new("backend")]);
        options.replay_program = None;
        options.replay_browser = Some(browser);
        let tools = Tools::all(&options).remove(0);
        assert_eq!(tools.program, at("reb-replay/reb-replay"));
        assert_eq!(tools.build, None, "nothing says which build it is of");
        assert_eq!(tools.global, Some(at("reb-replay/window.json")));
        assert_eq!(tools.worker_globals, [at("reb-replay/shared-worker.json")]);
        assert!(tools.launcher.is_file(), "{}", tools.launcher.display());
        // A named one wins, and is not looked for elsewhere when it is not there.
        options.replay_worker_global = vec![at("a.json"), at("b.json")];
        assert_eq!(
            Tools::all(&options)[0].worker_globals,
            options.replay_worker_global
        );
        options.replay_program = Some(at("other"));
        let named = Tools::all(&options);
        assert_eq!(named.len(), 1);
        assert!(named[0].missing().unwrap().contains("other"));
    }

    #[test]
    fn a_mac_without_the_developer_tools_is_told_what_to_install() {
        let folder = tempfile::tempdir().unwrap();
        let why = no_python(Some(folder.path())).unwrap();
        assert!(why.contains("xcode-select --install"), "{why}");
        std::fs::create_dir_all(folder.path().join("usr/bin")).unwrap();
        std::fs::write(folder.path().join("usr/bin/python3"), "").unwrap();
        assert_eq!(no_python(Some(folder.path())), None);
        assert_eq!(
            no_python(None).is_some(),
            cfg!(target_os = "macos"),
            "xcode-select knows of none"
        );
    }

    #[test]
    fn a_recording_gets_the_program_of_its_browser() {
        use clap::Parser;
        let folder = tempfile::tempdir().unwrap();
        let put = |path: &str, text: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        // The app of a release stands beside the browser, and so does one that was built.
        put(&format!("{RELEASED}/{PROGRAM}"), "");
        put(
            &format!("{RELEASED}/reb-replay/{RECORD}"),
            r#"{"release": "v0.6.2", "sources": "a19ba7a2"}"#,
        );
        put(&format!("{RELEASED}/reb-replay/{PAGE_DUMP}"), "");
        put("reb-replay", "");
        let mut options = Options::parse_from([Path::new("backend")]);
        options.replay_program = None;
        options.replay_browser = Some(folder.path().join("Brave.app/Contents/MacOS/Brave"));
        let mut all = Tools::all(&options);
        // A checkout can have one of its own.
        all.retain(|tools| tools.program.starts_with(folder.path()));
        let [built, released] = &all[..] else {
            panic!("{all:#?}")
        };
        assert!(built.build.is_none() && built.global.is_none() && released.global.is_some());
        let of = |recorded| &chosen(&all, recorded).program;
        assert_eq!(of(Some(0xa19b_a7a2)), &released.program);
        for recorded in [None, Some(0), Some(0x2b2b_2b2b)] {
            assert_eq!(of(recorded), &built.program, "{recorded:x?}");
        }
        // Where only that of another browser is, it is taken, and this is said.
        let only = std::slice::from_ref(released);
        assert_eq!(chosen(only, Some(1)).program, released.program);
        let said = |recorded| released.other_build(recorded);
        assert_eq!((said(None), said(Some(0xa19b_a7a2))), (None, None));
        let other = said(Some(0x2b2b_2b2b)).unwrap();
        for part in [
            "of another browser build",
            "Origin Trace v0.6.2 (V8 sources a19ba7a2)",
            "with the V8 sources 2b2b2b2b",
        ] {
            assert!(other.contains(part), "{other}");
        }
        assert!(said(Some(0)).unwrap().contains("older and names no V8"));
        assert_eq!(built.other_build(Some(1)), None);
    }
}
