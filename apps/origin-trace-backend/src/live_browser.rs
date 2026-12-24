//! Control of this backend's own live capture session for agents: open a URL
//! in the capture browser, or end the session. Both act only on the browser
//! profile and launcher this backend was started with. Neither touches another
//! browser, and neither runs page JavaScript.
use crate::{
    browser_page::{self, Action, Arriving, Followed, PageRequest, PageState, Sight, Until},
    capture::{Capture, State},
    config::Options,
    error::{Code, Error, Result},
    event_query, native_input, native_screen, validation,
};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

mod pages;
use pages::{Pages, Record};

/// Chromium hands a second launch with the same profile to the running browser
/// and exits; on a loaded machine that launch alone takes several seconds.
/// Chromium's relay waits 20 seconds for the running browser to acknowledge,
/// then kills it as unresponsive and starts a browser of its own, which would
/// not be captured. Stopping the relay before then keeps a busy capture
/// browser running.
const RELAY_DEADLINE: Duration = Duration::from_secs(15);
/// Launches of the relay while each one is killed before it can hand the URL
/// over. macOS can start a browser from the copy of its own bundle that
/// Chromium keeps while it runs, and a component build cannot load its
/// libraries from there.
const RELAY_LAUNCHES: u32 = 3;
/// Time for the end response to reach the caller before the launcher stops
/// this backend with the rest of the session.
const END_GRACE: Duration = Duration::from_millis(300);
/// How long an opened page has to produce its first stored record. Any new
/// record shows the browser is a connected capture browser; none does not.
const OBSERVE_DEADLINE: Duration = Duration::from_secs(10);
/// How long a history command has to start a navigation.
const NAVIGATION_DEADLINE: Duration = Duration::from_secs(5);
/// How long its page has to show, and how long after its server's answer the
/// tab shows that page and no longer the one from before.
const ARRIVAL_DEADLINE: Duration = Duration::from_millis(1500);
const ANSWER_SHOWN: Duration = Duration::from_millis(300);
/// Switches for the relay process. The running browser ignores them, since a
/// relayed command line only names what to open. If the relay ever starts a
/// browser of its own, they leave it with no network to reach.
const RELAY_ISOLATION: [&str; 8] = [
    "--no-first-run",
    "--no-default-browser-check",
    "--use-mock-keychain",
    "--disable-background-networking",
    "--disable-sync",
    "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=<-loopback>",
    "--host-resolver-rules=MAP * ~NOTFOUND",
];

pub struct LiveBrowser {
    binary: Option<PathBuf>,
    profile: Option<PathBuf>,
    launcher_pid: Option<i32>,
    store: PathBuf,
    wasm_budget_reset_file: Option<PathBuf>,
    /// The browser held its profile once, so without it now it was closed.
    seen: AtomicBool,
    /// The session was asked to end.
    ending: AtomicBool,
    /// The pages this session waits for.
    record: Arc<Record>,
}

impl LiveBrowser {
    pub fn new(options: &Options, capture: Arc<Capture>) -> Self {
        let records = move || capture.state() == State::Running;
        let record = Arc::new(Record::new(options.store.clone(), records));
        if options.brave_profile.is_some() {
            let record = record.clone();
            native_input::await_pages(move || record.awaited());
        }
        Self {
            binary: options.brave_binary.clone(),
            profile: options.brave_profile.clone(),
            launcher_pid: options.launcher_pid,
            store: options.store.clone(),
            wasm_budget_reset_file: options.wasm_budget_reset_file.clone(),
            seen: AtomicBool::new(false),
            ending: AtomicBool::new(false),
            record,
        }
    }

    /// Reads on in what the session recorded of its pages until `deadline`,
    /// for a backend that has a browser.
    pub fn follower(&self) -> impl FnOnce(std::time::Instant) + Send + 'static {
        let record = self.profile.as_ref().map(|_| self.record.clone());
        move |deadline| {
            if let Some(record) = record {
                record.follow(deadline);
            }
        }
    }

    /// The process that holds the profile's singleton lock, when it is alive.
    /// Chromium's lock is a symlink whose target is `<host>-<pid>`.
    fn holder(profile: &Path) -> Option<i32> {
        let target = std::fs::read_link(profile.join("SingletonLock")).ok()?;
        let pid = target
            .to_str()?
            .rsplit_once('-')?
            .1
            .parse::<i32>()
            .ok()
            .filter(|pid| *pid > 0)?;
        alive(pid).then_some(pid)
    }

    /// `starting` until the browser first holds its profile, then `running`,
    /// and `closed` once it does not any more. `None` when this backend was not
    /// started with a browser.
    pub fn state(&self) -> Option<&'static str> {
        Some(match self.held()? {
            (Some(_), _) => "running",
            (None, true) => "closed",
            (None, false) => "starting",
        })
    }

    /// The browser's process, and whether it held its profile before.
    fn held(&self) -> Option<(Option<i32>, bool)> {
        let holder = Self::holder(self.profile.as_ref()?);
        let seen = self.seen.fetch_or(holder.is_some(), Ordering::Relaxed);
        Some((holder, seen))
    }

    /// `recording` is true while native capture is live and not stopped.
    pub async fn action(&self, request: &Value, recording: bool) -> Result<Value> {
        match request["action"].as_str() {
            Some("open_url") => {
                // Driving the browser while nothing records it would produce
                // activity with no evidence, so a page opens only under capture.
                if !recording {
                    return Err(Error::conflict(
                        "Native capture is not running, so the page would not be captured. No URL was opened.",
                    )
                    .with_code(Code::NativeCaptureUnavailable));
                }
                self.open_url(request).await
            }
            Some("end") => self.end(request),
            Some("reset_wasm_sample_budgets") => self.reset_wasm_sample_budgets(request, recording),
            Some("list_inputs") => self.input(request, recording).await,
            Some("click") => self.input(request, recording).await,
            Some("type") => self.input(request, recording).await,
            Some("press") => self.input(request, recording).await,
            Some("scroll") => self.input(request, recording).await,
            _ => Err(Error::bad("Session action is invalid")),
        }
    }

    fn reset_wasm_sample_budgets(&self, request: &Value, recording: bool) -> Result<Value> {
        validation::fields(request, &["action"], "Reset Wasm sample budgets")?;
        if !recording {
            return Err(Error::conflict(
                "Native capture is not running, so the Wasm sample budgets were not reset.",
            )
            .with_code(Code::NativeCaptureUnavailable));
        }
        let Some(path) = &self.wasm_budget_reset_file else {
            return Err(Error::conflict(
                "This backend was not started with a Wasm sample-budget reset file.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        let Some(profile) = &self.profile else {
            return Err(Error::conflict(
                "This backend was not started with its capture browser and profile.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        if Self::holder(profile).is_none() {
            return Err(Error::conflict(
                "The capture browser is not running, so the Wasm sample budgets were not reset.",
            )
            .with_code(Code::TargetUnavailable));
        }
        let generation = bump_wasm_budget_reset(path)?;
        Ok(json!({
            "ok": true,
            "action": "reset_wasm_sample_budgets",
            "generation": generation,
        }))
    }

    async fn open_url(&self, request: &Value) -> Result<Value> {
        validation::fields(request, &["action", "url"], "Open URL")?;
        let url = browser_page::web_url(&request["url"])?;
        // Counted from here: a browser that is busy starting can take seconds
        // to answer the first question.
        let until = std::time::Instant::now() + browser_page::ACTION_BUDGET;
        if let Ok(pid) = self.browser_pid("") {
            Self::blocking(move || native_input::refuse_under_dialog(pid)).await?;
        }
        // The launcher opens a session's first page with it, when the browser
        // may not have shown a window yet.
        self.open_tab(&url, "open_url", Duration::from_secs(4), until)
            .await
    }

    /// Hands a validated URL to this session's running capture browser, which
    /// opens it in a new tab, and reports what the tab shows and whether a
    /// new record reached the store within `OBSERVE_DEADLINE`. Nothing types
    /// into the address bar.
    async fn open_tab(
        &self,
        url: &url::Url,
        action: &str,
        patience: Duration,
        until: std::time::Instant,
    ) -> Result<Value> {
        // Without Accessibility the page still opens, and only what it shows
        // is not known.
        let opening = match self.browser_pid("") {
            Ok(pid) => {
                Self::blocking(move || Ok((pid, native_input::opening(pid, patience, until)?)))
                    .await
                    .ok()
            }
            Err(_) => None,
        };
        let (before, handed) = self.hand_over(url, until).await?;
        let mut result = json!({"ok": true, "action": action, "opened": "new_tab"});
        if let Some((pid, opening)) = opening {
            let opened =
                Self::blocking(move || Ok(native_input::opened(pid, opening, false, until)))
                    .await?;
            describe(&mut result, opened);
        }
        let deadline = tokio::time::Instant::from_std(until).min(handed + OBSERVE_DEADLINE);
        result["capture_observed"] = json!(self.observed(before, deadline).await);
        Ok(result)
    }

    /// The relay without its observation: returns the store boundary before
    /// the URL was handed over and when the browser took it.
    async fn hand_over(
        &self,
        url: &url::Url,
        until: std::time::Instant,
    ) -> Result<(u64, tokio::time::Instant)> {
        let (Some(binary), Some(profile)) = (&self.binary, &self.profile) else {
            return Err(Error::conflict(
                "This backend was not started with its capture browser and profile. Restart the session with a current launcher.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        let holder = self.browser_pid("No URL was opened.")?;
        let before = self.store_end();
        let deadline =
            tokio::time::Instant::from_std(until).min(tokio::time::Instant::now() + RELAY_DEADLINE);
        let mut launches = 1;
        loop {
            let mut relay = tokio::process::Command::new(binary)
                .arg(format!("--user-data-dir={}", profile.display()))
                .args(RELAY_ISOLATION)
                .arg(url.as_str())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()?;
            match tokio::time::timeout_at(deadline, relay.wait()).await {
                Ok(Ok(status)) if status.success() => break,
                Ok(Ok(status)) if status.signal().is_some() && launches < RELAY_LAUNCHES => {
                    launches += 1;
                }
                Ok(Ok(_)) | Ok(Err(_)) => {
                    return Err(Error::new(
                        502,
                        "The capture browser did not accept the URL. Nothing else was started.",
                    )
                    .with_code(Code::DependencyUnavailable));
                }
                // The relay may have handed the URL over before it was stopped,
                // so the page can still open; nothing else about the session
                // changed.
                Err(_) => {
                    let _ = relay.kill().await;
                    return Err(Error::conflict(
                        "The capture browser did not take the URL in time, so the launch relaying it was stopped before Chromium could replace a busy browser. The page may still open, and the session is still running.",
                    )
                    .with_code(Code::CommandOutcomeUnknown));
                }
            }
        }
        if Self::holder(profile) != Some(holder) {
            return Err(Error::conflict(
                "The capture browser changed while the URL was opening. Start a new live session.",
            )
            .with_code(Code::StateConflict));
        }
        Ok((before, tokio::time::Instant::now()))
    }

    /// Where the store ends before an action.
    fn store_end(&self) -> u64 {
        event_query::current_boundary(&self.store).unwrap_or(0)
    }

    /// Whether a record past `before` reaches the store by `deadline`. The
    /// broker socket proves only that the broker is listening. A new stored
    /// record proves the browser is a connected capture browser.
    async fn observed(&self, before: u64, deadline: tokio::time::Instant) -> bool {
        loop {
            if event_query::current_boundary(&self.store).is_ok_and(|end| end > before) {
                return true;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100).min(deadline - now)).await;
        }
    }

    /// What followed a history command by `until`: the tab in front shows
    /// another page than `shown`, or it loads and a page was requested. Another
    /// tab can request a page just then, so a request alone does not count.
    async fn followed(
        &self,
        pid: i32,
        before: u64,
        shown: Option<&Sight>,
        until: std::time::Instant,
    ) -> Result<Followed> {
        let mut cursor = before;
        let mut requested = false;
        loop {
            let path = self.store.clone();
            let (found, end) = Self::blocking(move || page_requested(&path, cursor)).await?;
            cursor = end;
            requested |= found;
            let now = Self::blocking(move || native_input::sight(pid, until)).await;
            if let (Some(shown), Ok(Some(now))) = (shown, now)
                && (shown.moved(&now) || requested && shown.began_to_load(&now))
            {
                return Ok(Followed::Navigation);
            }
            if self
                .dialog()
                .await
                .is_some_and(|dialog| dialog["kind"] != "browser")
            {
                return Ok(Followed::Asked);
            }
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(if requested {
                    Followed::Requested
                } else {
                    Followed::Nothing
                });
            }
            tokio::time::sleep(Duration::from_millis(100).min(left)).await;
        }
    }

    /// What the tab shows of the page a history command went to. A server that
    /// refuses and a page whose process dies on it show soon, and a slow one
    /// can take as long as it likes, so this waits only for the first signs.
    async fn arrived(
        &self,
        pid: i32,
        before: u64,
        shown: Option<Sight>,
        until: std::time::Instant,
    ) -> Result<PageState> {
        let until = until.min(std::time::Instant::now() + ARRIVAL_DEADLINE);
        let (mut arriving, mut pages) = (Arriving::after(shown), Pages::after(before));
        let mut answered = None;
        let mut state = PageState::Loading;
        loop {
            let path = self.store.clone();
            pages = Self::blocking(move || pages.read(&path).map(|_| pages)).await?;
            let now = std::time::Instant::now();
            if !pages.pending() {
                answered.get_or_insert(now);
            }
            let answer_shown = answered.is_some_and(|at| now - at >= ANSWER_SHOWN);
            if let Ok(Some(sight)) = Self::blocking(move || native_input::sight(pid, until)).await {
                if let Some(state) = arriving.see(&sight, answer_shown) {
                    return Ok(state);
                }
                state = match sight.state {
                    PageState::Unknown => PageState::Unknown,
                    _ => PageState::Loading,
                };
            }
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(state);
            }
            tokio::time::sleep(Duration::from_millis(100).min(left)).await;
        }
    }

    /// The process holding this session's profile: its capture browser.
    fn browser_pid(&self, nothing: &str) -> Result<i32> {
        let Some((holder, seen)) = self.held() else {
            return Err(Error::conflict(format!(
                "This backend was not started with its capture browser profile. {nothing}"
            ))
            .with_code(Code::DependencyUnavailable));
        };
        holder.ok_or_else(|| {
            let why = if seen {
                "it was closed, so this session is ending. What it recorded is kept"
            } else {
                "it has not finished starting. Try again in a moment"
            };
            Error::conflict(format!(
                "The capture browser is not running: {why}. {nothing}"
            ))
            .with_code(Code::TargetUnavailable)
        })
    }

    async fn blocking<T: Send + 'static>(
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|_| Error::new(500, "Browser task failed"))?
    }

    /// The tab strip of this session's capture browser.
    pub async fn tabs(&self) -> Result<Value> {
        let pid = self.browser_pid("Nothing was read.")?;
        let record = self.record.clone();
        Self::blocking(move || {
            let mut tabs = native_input::tabs(pid)?;
            tabs["pages_awaited"] = json!(record.awaited());
            if let Some(dialog) = native_input::dialog(pid)? {
                tabs["dialog"] = dialog;
            }
            Ok(tabs)
        })
        .await
    }

    /// The dialog that is open in the capture browser, for work that found it
    /// not answering. `None` also when that cannot be read.
    pub async fn dialog(&self) -> Option<Value> {
        let pid = self.browser_pid("").ok()?;
        Self::blocking(move || native_input::dialog(pid))
            .await
            .ok()
            .flatten()
    }

    /// A page snapshot of the active tab, or another page of the latest one.
    pub async fn snapshot(&self, request: PageRequest) -> Result<Value> {
        let pid = self.browser_pid("Nothing was read.")?;
        Self::blocking(move || native_input::snapshot(pid, &request)).await
    }

    /// A bounded screenshot of the active tab's page, as base64 in JSON.
    pub async fn screenshot(&self, request: native_screen::ShotRequest) -> Result<Value> {
        let pid = self.browser_pid("Nothing was captured.")?;
        let (layout, shot) = Self::blocking(move || {
            native_screen::granted()?;
            let layout = native_input::screen_layout(pid, request.refs)?;
            let shot = native_screen::capture(pid, &layout, &request)?;
            Ok((layout, shot))
        })
        .await?;
        let round = |value: f64| value.round();
        let mut result = json!({
            "ok": true,
            "action": "screenshot",
            "url": layout.url,
            "viewport": {"width": round(layout.viewport.width), "height": round(layout.viewport.height)},
            "scale": (f64::from(shot.width) / layout.viewport.width.max(1.0) * 1000.0).round() / 1000.0,
            "refs_drawn": layout.refs.len(),
            "snapshot_id": layout.snapshot_id.map(|id| id.to_string()),
            "image": {
                "media_type": shot.media_type,
                "width": shot.width,
                "height": shot.height,
                "bytes": shot.bytes.len(),
                "base64": base64::engine::general_purpose::STANDARD.encode(&shot.bytes),
            },
        });
        if let Some(dialog) = layout.dialog {
            result["dialog"] = dialog;
        }
        Ok(result)
    }

    /// One `browser_action`. Every result carries `events_after`, the store
    /// boundary before the action, from which get_events or wait_for_events
    /// read what was stored since. That is a position, not an attribution:
    /// other tabs and timers write there too.
    pub async fn browser_action(&self, request: &Value, recording: bool) -> Result<Value> {
        let action = browser_page::parse_action(request)?;
        // Driving the browser while nothing records it would produce
        // activity with no evidence.
        if !recording {
            return Err(Error::conflict(
                "Native capture is not running, so the browser was not driven. Nothing was sent.",
            )
            .with_code(Code::NativeCaptureUnavailable));
        }
        let pid = self.browser_pid("Nothing was sent.")?;
        let before = self.store_end();
        let budget = std::time::Instant::now() + browser_page::ACTION_BUDGET;
        let deadline = tokio::time::Instant::from_std(budget);
        // An input refuses under a dialog itself.
        if !matches!(
            action,
            Action::Input(_) | Action::AnswerDialog { .. } | Action::Wait { .. }
        ) {
            Self::blocking(move || native_input::refuse_under_dialog(pid)).await?;
        }
        // And names the one it opened.
        let names_dialog = matches!(action, Action::Input(_));
        let mut result = match action {
            Action::Input(_) => {
                let request = request.clone();
                Self::blocking(move || {
                    native_input::act(pid, &request, native_input::Surface::Browser, budget)
                })
                .await?
            }
            Action::NewTab(url) => {
                self.open_tab(&url, "new_tab", Duration::ZERO, budget)
                    .await?
            }
            Action::Navigate(url) => {
                // Accessibility and the tab strip are checked before anything
                // opens, so a refusal changes nothing.
                let opening =
                    Self::blocking(move || native_input::opening(pid, Duration::ZERO, budget))
                        .await?;
                let (start, handed) = self.hand_over(&url, budget).await?;
                // The old tab is closed within the budget, and the store is
                // checked after, by when the new page has usually recorded.
                let opened =
                    Self::blocking(move || Ok(native_input::opened(pid, opening, true, budget)))
                        .await?;
                let mut result = json!({
                    "ok": true,
                    "action": "navigate",
                    "opened": "new_tab",
                    "previous_tab_closed": opened.kept.is_none(),
                    "previous_tab_kept": opened.kept,
                });
                describe(&mut result, opened);
                result["capture_observed"] = json!(
                    self.observed(start, (handed + OBSERVE_DEADLINE).min(deadline))
                        .await
                );
                result
            }
            Action::History(command) => {
                let shown = Self::blocking(move || native_input::sight(pid, budget))
                    .await
                    .ok()
                    .flatten();
                let mut result =
                    Self::blocking(move || native_input::history(pid, command, budget)).await?;
                let until = budget.min(std::time::Instant::now() + NAVIGATION_DEADLINE);
                let followed = self.followed(pid, before, shown.as_ref(), until).await?;
                browser_page::note_followed(&mut result, shown.as_ref(), followed);
                if followed == Followed::Navigation {
                    let state = self.arrived(pid, before, shown, budget).await?;
                    browser_page::note_arrived(&mut result, state, self.dialog().await);
                }
                result
            }
            Action::SwitchTab(index) => {
                Self::blocking(move || native_input::switch_tab(pid, index, budget)).await?
            }
            Action::CloseTab(index) => {
                Self::blocking(move || native_input::close_tab(pid, index, budget)).await?
            }
            Action::AnswerDialog { accept, text } => {
                Self::blocking(move || {
                    native_input::answer_dialog(pid, accept, text.as_deref(), budget)
                })
                .await?
            }
            Action::Wait {
                until,
                quiet_ms,
                timeout_ms,
            } => self.wait(pid, until, quiet_ms, timeout_ms, before).await?,
        };
        // What the action opened, or left open. Not worth failing a finished
        // action for.
        if !names_dialog
            && result.get("dialog").is_none()
            && std::time::Instant::now() < budget
            && let Ok(Some(dialog)) = Self::blocking(move || native_input::dialog(pid)).await
        {
            result["dialog"] = dialog;
        }
        result["events_after"] = json!(before.to_string());
        Ok(result)
    }

    /// Waits until the page settles: for `load`, the active tab's page says
    /// it loaded and no other one is on its way, and for both, no network
    /// record reaches the store for `quiet_ms`; at most `timeout_ms`. A tab
    /// that nothing tells of never settles.
    async fn wait(
        &self,
        pid: i32,
        until: Until,
        quiet_ms: u64,
        timeout_ms: u64,
        start: u64,
    ) -> Result<Value> {
        let began = std::time::Instant::now();
        // Every poll, the load check included, ends by this, so the answer
        // comes within timeout_ms and not one poll after it.
        let deadline = began + Duration::from_millis(timeout_ms);
        let quiet = Duration::from_millis(quiet_ms);
        let mut cursor = start;
        let mut last_network = Duration::ZERO;
        let mut network_records = 0u64;
        // What the tab shows, and how many pages were awaited a moment before.
        let mut seen: Option<(Sight, Option<usize>)> = None;
        let settled = loop {
            let path = self.store.clone();
            let (count, end) = Self::blocking(move || network_after(&path, cursor)).await?;
            let now = began.elapsed();
            if count > 0 {
                last_network = now;
                network_records += count;
            }
            cursor = end;
            // A look that the deadline cut short is none: the answer tells of
            // the last whole one, and only a fresh one ends the wait.
            let mut fresh = None;
            if until == Until::Load && std::time::Instant::now() < deadline {
                let record = self.record.clone();
                let look = move || {
                    let awaited = record.awaited();
                    Ok(native_input::sight(pid, deadline)?.map(|sight| (sight, awaited)))
                };
                fresh = Self::blocking(look).await?;
            }
            let silence = now.saturating_sub(last_network);
            let ends = match (until, &fresh) {
                (Until::NetworkIdle, _) => (silence >= quiet).then_some(true),
                (Until::Load, Some((sight, awaited))) => sight.settles(*awaited, silence, quiet),
                (Until::Load, None) => None,
            };
            seen = fresh.or(seen);
            if let Some(settled) = ends {
                break settled;
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(100).min(left)).await;
        };
        let mut result = json!({
            "ok": true,
            "action": "wait",
            "until": match until { Until::Load => "load", Until::NetworkIdle => "network_idle" },
            "settled": settled,
            "waited_ms": began.elapsed().as_millis() as u64,
            "network_records": network_records,
            "quiet_ms": quiet_ms,
            "timeout_ms": timeout_ms,
        });
        if let Some((sight, awaited)) = seen {
            let part = settled && sight.loads_a_part(awaited);
            let loaded = if part { Some(true) } else { sight.finished() };
            let state = if part { PageState::Loaded } else { sight.state };
            let pending = if settled {
                Some(false)
            } else {
                sight.awaits_a_page(awaited)
            };
            result["loaded"] = json!(loaded);
            result["page_state"] = json!(state.name());
            result["url"] = json!(sight.url.as_deref().map(browser_page::bounded_url));
            result["navigation_pending"] = json!(pending);
            if part {
                result["note"] = json!(
                    "The page has loaded. The tab still loads something, which is not another page as far as the recorded requests tell: a frame or a part of this one."
                );
            } else if pending == Some(true) && sight.finished_page() {
                result["note"] = json!(
                    "The tab loads, and a page was requested whose server has not answered yet. Until it does the tab still shows the page at url. Wait on, or stop it with press Escape."
                );
            } else if !settled {
                result["note"] = json!(sight.explained());
            }
        } else if until == Until::Load {
            result["page_state"] = json!(PageState::Unknown.name());
            result["note"] = json!(
                "The time was over before the browser's window could be read, so nothing is known of the page. Wait again with a longer timeout_ms."
            );
        }
        Ok(result)
    }

    /// Trusted input to this session's own capture browser, found by the
    /// process that holds its profile. See `native_input`.
    async fn input(&self, request: &Value, recording: bool) -> Result<Value> {
        native_input::parse(request)?;
        if !recording {
            return Err(Error::conflict(
                "Native capture is not running, so input would not be captured. No input was sent.",
            )
            .with_code(Code::NativeCaptureUnavailable));
        }
        let pid = self.browser_pid("No input was sent.")?;
        let request = request.clone();
        // The same deadline as a browser_action, so a session input answers
        // before the client gives up too.
        let until = std::time::Instant::now() + browser_page::ACTION_BUDGET;
        tokio::task::spawn_blocking(move || {
            native_input::act(pid, &request, native_input::Surface::Session, until)
        })
        .await
        .map_err(|_| Error::new(500, "Input task failed"))?
    }

    /// Asks the launcher that started this backend to stop the session. The
    /// launcher closes the capture browser and every helper, including this
    /// process. Stored evidence stays on disk.
    fn end(&self, request: &Value) -> Result<Value> {
        validation::fields(request, &["action", "confirm"], "End session")?;
        if request["confirm"] != true {
            return Err(Error::bad(
                "Confirm that ending the session closes the capture browser",
            ));
        }
        let Some(launcher) = self.launcher_pid else {
            return Err(Error::conflict(
                "This backend was not started by a live-session launcher, so it cannot end the session.",
            )
            .with_code(Code::DependencyUnavailable));
        };
        // The launcher is this process's parent. A different parent means the
        // launcher is gone and the PID may now name an unrelated process.
        #[cfg(unix)]
        if unsafe { libc::getppid() } != launcher {
            return Err(Error::conflict(
                "The live-session launcher is no longer running; nothing was stopped.",
            )
            .with_code(Code::TargetUnavailable));
        }
        tokio::spawn(async move {
            tokio::time::sleep(END_GRACE).await;
            #[cfg(unix)]
            unsafe {
                libc::kill(launcher, libc::SIGTERM);
            }
        });
        let mut result = json!({"ok": true, "action": "end", "ending": true});
        if self.ending.swap(true, Ordering::Relaxed) {
            result["already_ending"] = json!(true);
        }
        Ok(result)
    }
}

/// Adds what the tab of a URL that was handed over shows, and which tab is in
/// front now.
fn describe(result: &mut Value, opened: native_input::Opened) {
    browser_page::note_opened(result, opened.kept, opened.state, opened.url.as_deref());
    browser_page::note_place(result, opened.place);
}

/// Network records stored after `cursor`, and where the read stopped. One
/// bounded page per call; a wait reads the rest on its next poll.
fn network_after(path: &Path, cursor: u64) -> Result<(u64, u64)> {
    counted_after(path, cursor, |event| event["category"] == "network")
}

/// Whether the browser requested the main document of a tab after `cursor`,
/// and where the read stopped. `resource_type` is Blink's, and 0 a main frame.
fn page_requested(path: &Path, cursor: u64) -> Result<(bool, u64)> {
    let (count, end) = counted_after(path, cursor, |event| {
        event["type"] == "request_started" && event["resource_type"] == 0
    })?;
    Ok((count > 0, end))
}

fn counted_after(path: &Path, cursor: u64, counts: impl Fn(&Value) -> bool) -> Result<(u64, u64)> {
    let page = event_query::read_page(
        path,
        event_query::Cursor::After(cursor),
        5000,
        event_query::SCAN_BYTES,
        event_query::EVENT_RECORD_BYTES,
        |line| {
            let counted = serde_json::from_slice::<Value>(line).is_ok_and(|event| counts(&event));
            Ok(counted.then_some(Value::Null))
        },
    )?;
    Ok((page.records.len() as u64, page.scan_end))
}

/// Writes the next generation beside the file and renames it into place. The
/// browser applies a generation only when it is greater than the last one it
/// saw, on its writer wake of about 250ms. An exclusive lock covers the
/// read-modify-rename so two resets cannot publish the same generation or
/// overwrite a newer one. The rename itself is what the browser reads, so it
/// never observes a torn decimal.
pub fn bump_wasm_budget_reset(path: &Path) -> Result<u64> {
    let lock_path = path.with_extension("lock");
    let lock = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|_| {
                Error::conflict("The Wasm sample-budget reset file could not be updated.")
                    .with_code(Code::DependencyUnavailable)
            })?
    };
    lock_wasm_budget_reset(&lock)?;
    let result = bump_wasm_budget_reset_locked(path);
    unlock_wasm_budget_reset(&lock);
    result
}

fn bump_wasm_budget_reset_locked(path: &Path) -> Result<u64> {
    let text = std::fs::read_to_string(path).map_err(|_| {
        Error::conflict("The Wasm sample-budget reset file could not be read.")
            .with_code(Code::DependencyUnavailable)
    })?;
    let current = parse_wasm_budget_generation(&text).ok_or_else(|| {
        Error::conflict("The Wasm sample-budget reset file is not a generation.")
            .with_code(Code::DependencyUnavailable)
    })?;
    let next = current.checked_add(1).ok_or_else(|| {
        Error::conflict("The Wasm sample-budget reset generation cannot increase.")
            .with_code(Code::DependencyUnavailable)
    })?;
    let temporary = path.with_extension("tmp");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|_| {
                Error::conflict("The Wasm sample-budget reset file could not be updated.")
                    .with_code(Code::DependencyUnavailable)
            })?;
        writeln!(file, "{next}").map_err(|_| {
            Error::conflict("The Wasm sample-budget reset file could not be updated.")
                .with_code(Code::DependencyUnavailable)
        })?;
        file.sync_all().map_err(|_| {
            Error::conflict("The Wasm sample-budget reset file could not be updated.")
                .with_code(Code::DependencyUnavailable)
        })?;
    }
    std::fs::rename(&temporary, path).map_err(|_| {
        Error::conflict("The Wasm sample-budget reset file could not be updated.")
            .with_code(Code::DependencyUnavailable)
    })?;
    Ok(next)
}

fn lock_wasm_budget_reset(file: &std::fs::File) -> Result<()> {
    use std::os::unix::io::AsRawFd;
    // Blocking is safe: each critical section is one small read and rename.
    let status = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if status == 0 {
        Ok(())
    } else {
        Err(
            Error::conflict("The Wasm sample-budget reset file could not be updated.")
                .with_code(Code::DependencyUnavailable),
        )
    }
}

fn unlock_wasm_budget_reset(file: &std::fs::File) {
    use std::os::unix::io::AsRawFd;
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
}

fn parse_wasm_budget_generation(text: &str) -> Option<u64> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    if text.is_empty() || text.len() > 20 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn alive(pid: i32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_singleton_holder_is_the_live_pid_in_the_lock() {
        let profile = tempfile::tempdir().unwrap();
        assert_eq!(LiveBrowser::holder(profile.path()), None);
        let me = std::process::id() as i32;
        std::os::unix::fs::symlink(
            format!("host.local-{me}"),
            profile.path().join("SingletonLock"),
        )
        .unwrap();
        assert_eq!(LiveBrowser::holder(profile.path()), Some(me));
        std::fs::remove_file(profile.path().join("SingletonLock")).unwrap();
        std::os::unix::fs::symlink("host-2147483646", profile.path().join("SingletonLock"))
            .unwrap();
        assert_eq!(LiveBrowser::holder(profile.path()), None);
    }

    #[test]
    fn only_a_tabs_main_document_is_a_page_that_was_requested() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let store = |kinds: &[(&str, u64)]| {
            let lines = kinds.iter().map(|(kind, resource)| {
                format!(
                    "{}\n",
                    json!({"category": "network", "type": kind, "resource_type": resource})
                )
            });
            std::fs::write(file.path(), lines.collect::<String>()).unwrap();
        };
        // What a timer of another tab stores: a script, a fetch, and records
        // without a resource type of their own.
        let others = [
            ("request_started", 3),
            ("request_started", 13),
            ("request_target", 0),
        ];
        store(&others);
        let (requested, end) = page_requested(file.path(), 0).unwrap();
        assert!(!requested);
        store(&[&others[..], &[("request_started", 0)]].concat());
        assert!(page_requested(file.path(), end).unwrap().0);
        assert_eq!(network_after(file.path(), 0).unwrap().0, 4);
    }

    #[test]
    fn bump_wasm_budget_reset_increases_the_generation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wasm-sample-budget-reset");
        std::fs::write(&path, "0\n").unwrap();
        assert_eq!(bump_wasm_budget_reset(&path).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "1\n");
        assert_eq!(bump_wasm_budget_reset(&path).unwrap(), 2);
        assert!(bump_wasm_budget_reset(&directory.path().join("missing")).is_err());
        std::fs::write(&path, "x\n").unwrap();
        assert!(bump_wasm_budget_reset(&path).is_err());
    }

    #[test]
    fn bump_wasm_budget_reset_serializes_concurrent_increments() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wasm-sample-budget-reset");
        std::fs::write(&path, "0\n").unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..25 {
                        bump_wasm_budget_reset(&path).unwrap();
                    }
                });
            }
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "100");
    }
}
