//! Which loopback API a command talks to, and whether it is still the backend
//! that was selected: endpoint files, session directories, the health probe and
//! the guard that retires an MCP connection when its endpoint changes.
use serde_json::Value;
use std::{
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

pub(super) fn root_url(value: &str) -> Result<Url, Box<dyn std::error::Error>> {
    let url = Url::parse(value.trim())?;
    if url.scheme() != "http"
        || !["127.0.0.1", "localhost", "[::1]"].contains(&url.host_str().unwrap_or(""))
        || url.port().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API URL must be an HTTP loopback server root with a port".into());
    }
    Ok(url)
}

pub(super) fn endpoint_text(
    base_url: Option<String>,
    endpoint_file: Option<PathBuf>,
) -> Result<String, Box<dyn std::error::Error>> {
    if let Some(url) = base_url {
        return Ok(url);
    }
    let path = endpoint_file.ok_or("Pass --base-url or --endpoint-file. No request was sent.")?;
    std::fs::read_to_string(&path).map_err(|error| {
        let path = path.display();
        if error.kind() == std::io::ErrorKind::NotFound {
            format!(
                "Cannot read endpoint file {path}: there is none, so the session that published it has ended or never started. Its evidence is kept. Start one with reb-api session start or the Origin Trace app, or name a running session with --base-url or --endpoint-file. No request was sent."
            )
        } else {
            format!("Cannot read endpoint file {path}: {error}. No request was sent.")
        }
        .into()
    })
}

pub(super) fn validated_loopback_root(text: &str) -> Result<String, Box<dyn std::error::Error>> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.lines().nth(1).is_some() {
        return Err(
            "Endpoint must be one HTTP loopback server root. No tools were advertised.".into(),
        );
    }
    root_url(trimmed).map_err(|_| {
        "Endpoint is not an HTTP loopback server root with a port. A native UI URL with a query is not the API root. Use the selected session's research-ui.endpoint. No tools were advertised."
    })?;
    Ok(trimmed.to_owned())
}

pub(super) fn read_endpoint_file(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Symlink aliases are allowed; a replaced FIFO must not hang reconnect.
        options.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "Endpoint file does not exist: {}. Start the selected Origin Trace session, or pass that session's research-ui.endpoint. No tools were advertised.",
                path.display()
            )
            .into());
        }
        Err(error) => {
            return Err(format!("Cannot read endpoint file {}: {error}.", path.display()).into());
        }
    };
    if !file.metadata()?.is_file() {
        return Err("Endpoint path must be a regular file. No tools were advertised.".into());
    }
    let mut bytes = Vec::new();
    (&file).take(1025).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 {
        return Err(format!(
            "Endpoint file {} is larger than 1024 bytes. No tools were advertised.",
            path.display()
        )
        .into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        format!(
            "Endpoint file {} is not UTF-8. No tools were advertised.",
            path.display()
        )
    })?;
    let root = validated_loopback_root(text)?;
    // A backend holds the file it published until it exits, even when it is
    // killed. Without that hold the URL may now reach another process.
    if !origin_trace_backend::has_live_publisher(&file) {
        return Err(format!(
            "Endpoint file {} is stale: the backend that published it is no longer running. Start the session again, or select a running session's endpoint. No tools were advertised.",
            path.display()
        )
        .into());
    }
    Ok(root)
}

pub(super) fn read_session_endpoint(dir: &Path) -> Result<String, Box<dyn std::error::Error>> {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(format!(
                "Session directory is a symlink: {}. Pass the selected directory itself. No other session was selected.",
                dir.display()
            )
            .into());
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(format!(
                "Session path is not a directory: {}. No other session was selected.",
                dir.display()
            )
            .into());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "Session directory does not exist: {}. No other session was selected.",
                dir.display()
            )
            .into());
        }
        Err(error) => {
            return Err(format!(
                "Cannot read session directory {}: {error}. No other session was selected.",
                dir.display()
            )
            .into());
        }
    }
    let path = dir.join("research-ui.endpoint");
    read_endpoint_file(&path).map_err(|error| {
        format!("{error} This directory was selected explicitly; no newer session was considered.")
            .into()
    })
}

pub(super) fn resolve_mcp_endpoint(
    base_url: Option<String>,
    endpoint_file: Option<PathBuf>,
    session_dir: Option<PathBuf>,
) -> Result<String, Box<dyn std::error::Error>> {
    match (base_url, endpoint_file, session_dir) {
        (Some(base_url), None, None) => validated_loopback_root(&base_url),
        (None, Some(path), None) => read_endpoint_file(&path),
        (None, None, Some(dir)) => read_session_endpoint(&dir),
        _ => Err(
            "Pass exactly one of --base-url, --endpoint-file, or --session-dir. No session was selected.".into(),
        ),
    }
}

pub(super) struct LiveRefusal {
    pub(super) code: &'static str,
    pub(super) capture_mode: String,
    pub(super) broker_connected: Option<bool>,
    pub(super) message: String,
}
pub(super) struct McpHealth {
    pub(super) instance_id: Option<String>,
    pub(super) live_refusal: Option<LiveRefusal>,
}

// Health runs before stdio so a client cannot list tools for a missing session.
// The document names local evidence paths. Only allowlisted health fields enter
// diagnostics; the body is never printed. `no_proxy` keeps the probe on loopback.
pub(super) async fn probe_mcp_health(
    base: &str,
    timeout: f64,
) -> Result<McpHealth, Box<dyn std::error::Error>> {
    let mut url = root_url(base)?;
    url.set_path("/api/health");
    let response = match super::exchange::loopback_client()?
        .get(url)
        .timeout(Duration::from_secs_f64(timeout))
        .header("accept", "application/json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return Err(format!(
                "Selected loopback API {base} did not answer /api/health within {timeout} s, reb-api's own --timeout. It is stuck or the machine is very busy: health waits for no other call. Pass a larger --timeout SECONDS (at most 3600), or restart that session. No tool request was sent."
            )
            .into());
        }
        Err(error) => {
            return Err(format!(
                "Selected loopback API {base} did not respond at /api/health ({error}). Reconnect after starting the intended session. No tool request was sent."
            )
            .into());
        }
    };
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!(
            "Selected loopback API /api/health returned HTTP {status}. No tools were advertised."
        )
        .into());
    }
    let bytes = read_capped_body(response, 64 * 1024).await?;
    let value: Value = serde_json::from_slice(&bytes).map_err(
        |_| "Selected loopback API /api/health was not a JSON object. No tools were advertised.",
    )?;
    if value.get("status").and_then(Value::as_str) != Some("ok") {
        return Err(
            "Selected loopback API /api/health did not report status ok. No tools were advertised."
                .into(),
        );
    }
    let instance_id = value["instance_id"]
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|byte| byte.is_ascii_digit() || byte == b':')
        })
        .map(str::to_owned);
    Ok(McpHealth {
        instance_id,
        live_refusal: live_refusal(base, &value),
    })
}

pub(super) async fn confirm_mcp_health(
    base: &str,
    timeout: f64,
    require_live: bool,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let health = probe_mcp_health(base, timeout).await?;
    if require_live {
        if let Some(refusal) = health.live_refusal {
            return Err(refusal.message.into());
        }
        if health.instance_id.is_none() {
            return Err(format!("Live endpoint {base} has no supported instance_id. Update Origin Trace before connecting with --require-live. No tool request was sent.").into());
        }
    }
    Ok(health.instance_id)
}

// Live means native capture: a live-mode backend whose native event broker is
// connected. The CDP debugger fields in health are retired and never consulted.
fn live_refusal(base: &str, value: &Value) -> Option<LiveRefusal> {
    let capture = value["capture_mode"]
        .as_str()
        .filter(|mode| matches!(*mode, "live" | "idle" | "demo"))
        .unwrap_or("unknown");
    let broker = value["broker_connected"].as_bool();
    if capture == "live" && broker == Some(true) {
        return None;
    }
    let code = if capture == "idle" {
        "idle_backend"
    } else if capture == "live" {
        "native_capture_unavailable"
    } else {
        "state_conflict"
    };
    let broker_label = match broker {
        Some(true) => "true",
        Some(false) => "false",
        None => "unknown",
    };
    Some(LiveRefusal {
        code,
        capture_mode: capture.to_owned(),
        broker_connected: broker,
        message: format!(
            "code={code} Live capture is unavailable at {base}: capture_mode={capture}, broker_connected={broker_label}. Reconnect after the native capture session is connected to its event broker, or explicitly select a stored-evidence endpoint without --require-live. No tool request was sent."
        ),
    })
}

#[derive(Clone)]
pub(super) struct McpEndpointGuard {
    pub(super) endpoint_file: Option<PathBuf>,
    pub(super) require_live: bool,
    pub(super) retired: bool,
    pub(super) instance_id: Option<String>,
}

impl McpEndpointGuard {
    /// Moves the connection to a session it started itself. Only the exact
    /// instance the launch reported is accepted; any other change still
    /// retires the connection.
    pub(super) fn rebind(&mut self, endpoint_file: PathBuf, instance_id: String) {
        self.endpoint_file = Some(endpoint_file);
        self.instance_id = Some(instance_id);
        self.retired = false;
    }
    pub(super) fn verify_instance(
        &mut self,
        base: &str,
        current: Option<String>,
    ) -> Result<(), String> {
        if self.instance_id != current {
            self.retired = true;
        }
        self.verify_endpoint(base)
    }
    pub(super) fn verify_endpoint(&mut self, base: &str) -> Result<(), String> {
        if !self.retired
            && let Some(path) = &self.endpoint_file
        {
            // Never transfer a pending operation to a new session. A fresh
            // stdio process resolves the file again after client reconnect.
            self.retired = !read_endpoint_file(path).is_ok_and(|current| current == base);
        }
        if self.retired {
            return Err(format!(
                "Selected endpoint file or backend instance changed or became unavailable (connected endpoint {base}). Reconnect the MCP server to resolve the current endpoint and reselect evidence before acting. No tool request was sent."
            ));
        }
        Ok(())
    }
}

async fn read_capped_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(
            |_| "Selected loopback API /api/health could not be read. No tools were advertised.",
        )?;
        let Some(chunk) = chunk else {
            break;
        };
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(
                "Selected loopback API /api/health exceeded 64 KiB. No tools were advertised."
                    .into(),
            );
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
