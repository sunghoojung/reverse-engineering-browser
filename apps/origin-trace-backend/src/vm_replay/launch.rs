//! Runs the launcher of the replays, and stops it.
use super::STATES;
use crate::{config::Options, recording_stream::replays};
use serde_json::{Value, json};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const LOOK_EVERY: Duration = Duration::from_millis(50);
const TELL_EVERY: Duration = Duration::from_millis(500);
/// How long the launcher has to end the program it started when it is asked to.
const GRACE: Duration = Duration::from_secs(10);
/// How much of what the launcher prints is kept.
const MOST_SAID: u64 = 1 << 20;

const PROGRAM: &str = "reb-replay/reb-replay";
const LAUNCHER: &str = "replay-recording.py";

/// The programs and dumps a replay takes.
#[derive(Clone, Debug)]
pub struct Tools {
    pub launcher: PathBuf,
    pub program: PathBuf,
    /// The program was named, and not looked for.
    pub named: bool,
    pub global: Option<PathBuf>,
    pub worker_global: Option<PathBuf>,
}

/// How a replay ended.
pub struct Ended {
    pub number: u64,
    pub folder: PathBuf,
    /// `matched`, `matched_incomplete` or `left`.
    pub verdict: &'static str,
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

/// Where the replay program is looked for, best first. It belongs to one build
/// of the browser, so it stands beside the browser: in a folder `reb-replay` with
/// its dumps, or as the build leaves it in its output folder.
fn programs(own: Option<&Path>, browser: Option<&Path>) -> Vec<PathBuf> {
    let mut all = Vec::new();
    all.extend(own.and_then(Path::parent).map(|own| own.join(PROGRAM)));
    for folder in [own, browser].into_iter().flatten().filter_map(beside) {
        all.extend([folder.join(PROGRAM), folder.join("reb-replay")]);
    }
    all
}

impl Tools {
    pub fn new(options: &Options) -> Self {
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
        let program = options.replay_program.clone().unwrap_or_else(|| {
            let all = programs(own.as_deref(), browser.map(PathBuf::as_path));
            first(all, source("build/reb-replay/reb-replay"))
        });
        let launcher = options.replay_launcher.clone().unwrap_or_else(|| {
            // Beside the backend, or in the resources of the app it is part of.
            let folder = own.as_deref().and_then(Path::parent);
            let all = folder.map(|own| ["", "../Resources"].map(|at| own.join(at).join(LAUNCHER)));
            first(
                all.into_iter().flatten().collect(),
                source("tools/replay-recording.py"),
            )
        });
        // The dumps belong to one build of the browser, as the program does.
        let dump = |named: &Option<PathBuf>, name: &str| {
            let beside = || Some(program.with_file_name(name)).filter(|path| path.is_file());
            named.clone().or_else(beside)
        };
        Self {
            named: options.replay_program.is_some(),
            global: dump(&options.replay_global, "window.json"),
            worker_global: dump(&options.replay_worker_global, "worker.json"),
            launcher,
            program,
        }
    }

    /// Why no replay can be started here, when none can.
    pub fn missing(&self) -> Option<String> {
        if !self.program.is_file() {
            return Some(match self.named {
                true => format!(
                    "The replay program is not here: there is no {}",
                    plain(&self.program).display()
                ),
                false => "The replay program is not installed: there is no reb-replay beside the browser or beside Origin Trace. It is built with the browser and plays only what that build recorded (docs/product/vm-states-v1.md, Setting it up). Put it there, or name it with --replay-program or REB_REPLAY_PROGRAM".into(),
            });
        }
        if !self.launcher.is_file() {
            return Some(format!(
                "The launcher of replays is not here: there is no {}. Name it with --replay-launcher or REB_REPLAY_LAUNCHER",
                plain(&self.launcher).display()
            ));
        }
        for dump in [&self.global, &self.worker_global].into_iter().flatten() {
            if !dump.is_file() {
                return Some(format!(
                    "The dump of the browser's global is not here: there is no {}",
                    plain(dump).display()
                ));
            }
        }
        None
    }

    pub fn describe(&self) -> Value {
        let missing = self.missing();
        json!({
            "ready": missing.is_none(), "missing": missing,
            "browser_global": self.global.is_some(), "worker_global": self.worker_global.is_some(),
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
        let mut command = Command::new("/usr/bin/python3");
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
        for (name, path) in [
            ("--global", &self.global),
            ("--worker-global", &self.worker_global),
        ] {
            if let Some(path) = path {
                command.arg(name).arg(path);
            }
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
        let status = loop {
            if stop.load(Ordering::Relaxed) {
                return Err("It was stopped".into());
            }
            match running.0.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(why) => return Err(format!("The launcher of replays was lost: {why}")),
            }
            if told.elapsed() >= TELL_EVERY {
                told = Instant::now();
                progress(written(session));
            }
            std::thread::sleep(LOOK_EVERY);
        };
        let said = |reader: Option<std::thread::JoinHandle<String>>| {
            reader.and_then(|one| one.join().ok()).unwrap_or_default()
        };
        let (out, errors) = (said(out), said(errors));
        let folder = out
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .map(|line| PathBuf::from(line.trim()));
        let number = folder.as_deref().and_then(|folder| {
            let ours = folder.parent()?.file_name()? == replays::FOLDER;
            folder.file_name()?.to_str()?.parse().ok().filter(|_| ours)
        });
        let verdict = match status.code() {
            Some(0) => "matched",
            Some(3) => "left",
            Some(5) => "matched_incomplete",
            _ => {
                let text = if errors.trim().is_empty() {
                    &out
                } else {
                    &errors
                };
                let text = text.trim();
                return Err(match text.is_empty() {
                    true => format!("The replay ended with {status}"),
                    false => text.chars().take(2000).collect(),
                });
            }
        };
        let (Some(folder), Some(number)) = (folder, number) else {
            return Err("The launcher did not say where the replay is".into());
        };
        Ok(Ended {
            number,
            folder: session
                .join(replays::FOLDER)
                .join(folder.file_name().unwrap_or_default()),
            verdict,
        })
    }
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

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let Ok(launcher) = i32::try_from(self.0.id()) else {
            return;
        };
        // Python ends the program it started before it goes.
        unsafe { libc::kill(launcher, libc::SIGINT) };
        let until = Instant::now() + GRACE;
        while Instant::now() < until {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(LOOK_EVERY);
        }
        unsafe { libc::kill(-launcher, libc::SIGKILL) };
        let _ = self.0.wait();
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
            "/Apps/reb-replay/reb-replay",
            "/Apps/reb-replay",
            "/out/reb-replay/reb-replay",
            "/out/reb-replay",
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
        for path in ["reb-replay/reb-replay", "reb-replay/window.json"] {
            std::fs::create_dir_all(at(path).parent().unwrap()).unwrap();
            std::fs::write(at(path), "").unwrap();
        }
        let mut options = Options::parse_from([Path::new("backend")]);
        options.replay_program = None;
        options.replay_browser = Some(browser);
        let tools = Tools::new(&options);
        assert_eq!(tools.program, at("reb-replay/reb-replay"));
        assert_eq!(tools.global, Some(at("reb-replay/window.json")));
        assert_eq!(tools.worker_global, None);
        assert!(tools.launcher.is_file(), "{}", tools.launcher.display());
        // A named one wins, and is not looked for elsewhere when it is not there.
        options.replay_program = Some(at("other"));
        assert!(Tools::new(&options).missing().unwrap().contains("other"));
    }
}
