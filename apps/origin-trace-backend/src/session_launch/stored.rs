//! A backend over the files of a session that is over, for the connection that
//! started it. A live session's backend stops with the session, and a recording
//! can be read whole, and replayed, only after that. This one captures nothing,
//! publishes no endpoint, and ends when the process that opened it does.
use super::{Started, backend::instance, kit::kit, stores::saved_sites};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

/// How long the backend has to come up. It does not wait for an index.
const START: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The backend of an ended session. Dropped, it is asked to stop.
#[derive(Debug)]
pub struct Stored {
    pub endpoint: String,
    pub endpoint_file: PathBuf,
    pub instance_id: String,
    _child: Owned,
}

#[derive(Debug)]
struct Owned(Option<Child>);

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // It ends a replay it runs before it goes, so it is asked and not killed.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            std::thread::spawn(move || child.wait());
        }
    }
}

impl Started {
    /// Whether the launcher is done within `patience`. It ends after the session's
    /// backend: a recording is closed and checked in between.
    pub async fn is_over(&self, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        while !self.launcher_ended.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        true
    }

    /// Opens what the session stored. Only after `is_over`.
    pub async fn reopen(&self) -> Result<Stored, String> {
        let kit = kit()?;
        let missing = || "The session's folder is not where it was.".to_owned();
        let sessions = self.session_dir.parent().ok_or_else(missing)?;
        let own = self.log_file.parent().ok_or_else(missing)?;
        if !self.session_dir.is_dir() || !own.is_dir() {
            return Err(missing());
        }
        // The stores of its session: its own, and the shared ones as the launcher
        // printed them. One that printed none keeps them beside all sessions.
        let shared = |name: &str, file: &str| match self.stores[name].as_str() {
            Some(path) => PathBuf::from(path),
            None => sessions.parent().unwrap_or(sessions).join(file),
        };
        let sites = match self.stores["invocation_sites"].as_str() {
            Some(path) => PathBuf::from(path),
            None => saved_sites(own.parent().unwrap_or(own)),
        };
        let endpoint_file = own.join("stored.endpoint");
        let _ = std::fs::remove_file(&endpoint_file);
        let mut command = Command::new(kit.backend());
        command
            .args(["--host", "127.0.0.1", "--port", "0"])
            .arg("--endpoint-file")
            .arg(&endpoint_file)
            .args(["--owner-pid", &std::process::id().to_string()]);
        for (flag, name) in [
            ("--store", "events.jsonl"),
            ("--trace-store", "origin-trace.jsonl"),
            ("--signal-store", "request-signals.jsonl"),
            ("--artifacts", "artifacts"),
        ] {
            command.arg(flag).arg(self.session_dir.join(name));
        }
        command
            .arg("--api-collection")
            .arg(shared("api_collection", "api-collection-v1.json"))
            .arg("--local-analyst")
            .arg(shared(
                "names_and_comments",
                "local-analyst-workspace-v1.json",
            ))
            .arg("--js-invocation-site-store")
            .arg(sites);
        // The program of its replays stands beside the browser that recorded. The
        // browser itself is not for this backend to start.
        if let Some(browser) = &self.browser {
            command.arg("--replay-browser").arg(browser);
        }
        command.env_remove("REB_BRAVE_BINARY");
        {
            use std::os::unix::process::CommandExt;
            // A signal to the client's process group is not for it.
            command.process_group(0);
        }
        let log = own.join("stored.log");
        let output = std::fs::File::create(&log).map_err(|error| error.to_string())?;
        let child = command
            .current_dir(own)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(output)
            .spawn()
            .map_err(|error| format!("The backend over its files did not start: {error}."))?;
        let mut child = Owned(Some(child));
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + START;
        loop {
            if let Ok(endpoint) = std::fs::read_to_string(&endpoint_file) {
                let endpoint = endpoint.trim().to_owned();
                if let Some(instance_id) = instance(&client, &endpoint, "idle").await {
                    return Ok(Stored {
                        endpoint,
                        endpoint_file,
                        instance_id,
                        _child: child,
                    });
                }
            }
            if let Some(Ok(Some(status))) = child.0.as_mut().map(Child::try_wait) {
                child.0 = None;
                let said = std::fs::read_to_string(&log).unwrap_or_default();
                let last: String = said.trim().chars().take(500).collect();
                return Err(format!(
                    "The backend over its files ended ({status}): {last}."
                ));
            }
            if Instant::now() >= deadline {
                return Err("The backend over its files did not answer within a minute.".into());
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }
}
