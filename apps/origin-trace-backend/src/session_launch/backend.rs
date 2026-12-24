//! The started session's backend: the health read that says capture is
//! live, and the first page it opens.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// The process-lifetime instance identity of a healthy backend in this capture
/// mode: `idle`, or `live` with a connected broker and a browser that holds its
/// profile, as before that every browser action is refused.
pub(super) async fn instance(
    client: &reqwest::Client,
    endpoint: &str,
    mode: &str,
) -> Option<String> {
    let health: Value = client
        .get(format!("{endpoint}/api/health"))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    (health["status"] == "ok"
        && health["capture_mode"] == mode
        && (mode != "live"
            || (health["broker_connected"] == true && health["browser_state"] != "starting")))
        .then(|| health["instance_id"].as_str().map(str::to_owned))
        .flatten()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
        })
}

/// What came of the first page.
pub(super) struct FirstPage {
    /// Capture recorded something after it opened.
    pub(super) observed: bool,
    /// What its tab shows, when the browser could be asked.
    pub(super) state: Option<String>,
    /// Why the tab does not show the page.
    pub(super) error: Option<String>,
}

/// Opens the first page. A browser that holds its profile can still need a
/// moment to take a URL, so one it could not open is retried briefly.
pub(super) async fn open_url(
    client: &reqwest::Client,
    endpoint: &str,
    instance: &str,
    url: &str,
) -> Result<FirstPage, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let response = client
            .post(format!("{endpoint}/api/session/actions"))
            .header("x-reb-expected-instance", instance)
            .timeout(Duration::from_secs(30))
            .json(&json!({"action": "open_url", "url": url}))
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    "the capture browser gave no answer within 30 seconds. The page may still open, and the session is running: get_browser_tabs shows what is open".to_owned()
                } else {
                    error.to_string()
                }
            })?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(FirstPage {
                observed: body["capture_observed"] == true,
                state: body["page_state"].as_str().map(str::to_owned),
                error: (body["ok"] == false)
                    .then(|| body["unconfirmed"].as_str().map(str::to_owned))
                    .flatten(),
            });
        }
        if status == 409 && body["code"] == "target_unavailable" && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
            continue;
        }
        return Err(format!(
            "HTTP {status}: {}",
            body["error"]
                .as_str()
                .unwrap_or("the capture browser did not open the URL")
                .chars()
                .take(500)
                .collect::<String>()
        ));
    }
}
