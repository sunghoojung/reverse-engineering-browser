//! The started session's backend: the health read that says capture is
//! live, and the first page it opens.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Waits for `/api/health` to report a live capture with a connected broker,
/// and returns its process-lifetime instance identity.
pub(super) async fn live_instance(client: &reqwest::Client, endpoint: &str) -> Option<String> {
    let health: Value = client
        .get(format!("{endpoint}/api/health"))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    (health["status"] == "ok"
        && health["capture_mode"] == "live"
        && health["broker_connected"] == true)
        .then(|| health["instance_id"].as_str().map(str::to_owned))
        .flatten()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
        })
}

/// Opens the first page. The ready line can come a moment before the browser
/// holds its profile, so a not-yet-running browser is retried briefly.
/// Returns whether capture recorded anything after the page opened.
pub(super) async fn open_url(
    client: &reqwest::Client,
    endpoint: &str,
    instance: &str,
    url: &str,
) -> Result<bool, String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let response = client
            .post(format!("{endpoint}/api/session/actions"))
            .header("x-reb-expected-instance", instance)
            .timeout(Duration::from_secs(30))
            .json(&json!({"action": "open_url", "url": url}))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status().as_u16();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok(body["capture_observed"] == true);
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
