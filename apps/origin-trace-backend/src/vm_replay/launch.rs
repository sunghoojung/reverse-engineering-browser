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

/// The programs and dumps a replay takes.
#[derive(Clone, Debug)]
pub struct Tools {
    pub launcher: PathBuf,
    pub program: PathBuf,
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

impl Tools {
    pub fn new(options: &Options) -> Self {
        let program = options.worker(
            &options.replay_program,
            "reb-replay/reb-replay",
            "build/reb-replay/reb-replay",
        );
        // The dumps belong to one build of the browser, as the program does.
        let dump = |named: &Option<PathBuf>, name: &str| {
            let beside = || Some(program.with_file_name(name)).filter(|path| path.is_file());
            named.clone().or_else(beside)
        };
        Self {
            launcher: options.worker(
                &options.replay_launcher,
                "replay-recording.py",
                "tools/replay-recording.py",
            ),
            global: dump(&options.replay_global, "window.json"),
            worker_global: dump(&options.replay_worker_global, "worker.json"),
            program,
        }
    }

    /// Why no replay can be started here, when none can.
    pub fn missing(&self) -> Option<String> {
        if !self.program.is_file() {
            return Some(format!(
                "The replay program is not installed: there is no {}. It is built with the browser (docs/product/replay-tool-v1.md); name it with --replay-program or REB_REPLAY_PROGRAM",
                plain(&self.program).display()
            ));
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
