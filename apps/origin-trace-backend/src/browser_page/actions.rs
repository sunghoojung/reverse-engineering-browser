//! One `browser_action` request, validated before anything platform
//! specific runs, and the time each action may take.
use super::*;

/// How a `wait` decides the page has settled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    /// The active tab's page reports it finished loading, then the network
    /// is quiet.
    Load,
    /// No new network record reaches the event store for `quiet_ms`.
    NetworkIdle,
}

/// Every browser action answers within this, below reb-api's default
/// 30-second client timeout, so the agent receives the outcome (settled,
/// events_after, why a replaced tab stayed open) instead of a client timeout
/// while the work goes on without it. The work runs on blocking threads that
/// cannot be stopped from outside, so it is one deadline that every step
/// stops at: the wait for another session's input, bringing the browser to
/// the front, finding the page, its controls, the tab strip or a menu item,
/// and each poll after.
pub const ACTION_BUDGET: std::time::Duration = std::time::Duration::from_secs(25);
pub const WAIT_DEFAULT_MS: u64 = 10_000;
/// The longest wait, its final poll included, well inside `ACTION_BUDGET`.
pub const WAIT_MAX_MS: u64 = 20_000;
pub const QUIET_DEFAULT_MS: u64 = 500;
pub const QUIET_MAX_MS: u64 = 10_000;

/// One validated `browser_action`.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// click, hover, type, press and scroll, which `native_input` sends.
    Input(native_input::Input),
    Navigate(url::Url),
    NewTab(url::Url),
    History(History),
    SwitchTab(usize),
    CloseTab(Option<usize>),
    /// Presses a button of the dialog the page has open, after writing
    /// `text` into a prompt.
    AnswerDialog {
        accept: bool,
        text: Option<String>,
    },
    Wait {
        until: Until,
        quiet_ms: u64,
        timeout_ms: u64,
    },
}

/// An HTTP or HTTPS URL without embedded credentials, as `open_url` takes.
pub fn web_url(value: &Value) -> Result<url::Url> {
    let text = validation::text(value, "URL", 4096, false, false)?;
    url::Url::parse(text)
        .ok()
        .filter(|url| {
            ["http", "https"].contains(&url.scheme())
                && url.username().is_empty()
                && url.password().is_none()
        })
        .ok_or_else(|| Error::bad("URL must be HTTP or HTTPS without embedded credentials"))
}

fn only(request: &Value, allowed: &[&str]) -> Result<()> {
    let object = request
        .as_object()
        .ok_or_else(|| Error::bad("Browser action must be an object"))?;
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(Error::bad(format!(
            "{key} is not a field of this browser action"
        )));
    }
    Ok(())
}

fn tab_index(value: &Value) -> Result<usize> {
    value
        .as_u64()
        .filter(|index| *index < TABS as u64)
        .map(|index| index as usize)
        .ok_or_else(|| Error::bad(format!("index must be a tab index below {TABS}")))
}

fn milliseconds(
    request: &Value,
    key: &str,
    default: u64,
    minimum: u64,
    maximum: u64,
) -> Result<u64> {
    match request.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|value| (minimum..=maximum).contains(value))
            .ok_or_else(|| Error::bad(format!("{key} must be between {minimum} and {maximum}"))),
    }
}

/// Validates a `browser_action` before anything platform specific runs.
pub fn parse_action(request: &Value) -> Result<Action> {
    match request["action"].as_str() {
        Some("click" | "hover" | "type" | "press" | "scroll") => {
            native_input::parse_on(request, Surface::Browser).map(Action::Input)
        }
        Some("navigate") => {
            only(request, &["action", "url"])?;
            web_url(&request["url"]).map(Action::Navigate)
        }
        Some("new_tab") => {
            only(request, &["action", "url"])?;
            web_url(&request["url"]).map(Action::NewTab)
        }
        Some("back") => only(request, &["action"]).map(|()| Action::History(History::Back)),
        Some("forward") => only(request, &["action"]).map(|()| Action::History(History::Forward)),
        Some("reload") => only(request, &["action"]).map(|()| Action::History(History::Reload)),
        Some("switch_tab") => {
            only(request, &["action", "index"])?;
            tab_index(&request["index"]).map(Action::SwitchTab)
        }
        Some("close_tab") => {
            only(request, &["action", "index"])?;
            match request.get("index") {
                None => Ok(Action::CloseTab(None)),
                Some(value) => tab_index(value).map(|index| Action::CloseTab(Some(index))),
            }
        }
        Some("answer_dialog") => {
            only(request, &["action", "accept", "text"])?;
            let accept = request["accept"]
                .as_bool()
                .ok_or_else(|| Error::bad("accept must be true or false"))?;
            let text = request
                .get("text")
                .map(|text| native_input::parse_text(text, 0))
                .transpose()?;
            if text.is_some() && !accept {
                return Err(Error::bad("text answers a prompt, so it needs accept true"));
            }
            Ok(Action::AnswerDialog { accept, text })
        }
        Some("wait") => {
            only(request, &["action", "until", "quiet_ms", "timeout_ms"])?;
            let until = match request.get("until").map(Value::as_str) {
                None | Some(Some("network_idle")) => Until::NetworkIdle,
                Some(Some("load")) => Until::Load,
                _ => return Err(Error::bad("until must be load or network_idle")),
            };
            let quiet_ms = milliseconds(request, "quiet_ms", QUIET_DEFAULT_MS, 100, QUIET_MAX_MS)?;
            let timeout_ms =
                milliseconds(request, "timeout_ms", WAIT_DEFAULT_MS, 100, WAIT_MAX_MS)?;
            Ok(Action::Wait {
                until,
                quiet_ms,
                timeout_ms,
            })
        }
        _ => Err(Error::bad("Browser action is invalid")),
    }
}
