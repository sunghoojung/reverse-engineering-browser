//! What one connection may list and call: the `--permission` levels, the
//! individual flags and the content-read gate. None of it authorizes anything.
use super::read_only_eligible;
use serde_json::Value;

/// What this connection may list and call. None of it authorizes anything.
#[derive(Clone, Copy, Default)]
pub struct Admission {
    pub allow_effects: bool,
    pub allow_session_start: bool,
    /// Lists the content reads and returns content below the inline limit.
    /// Without it every result has captured content withheld.
    pub allow_content: bool,
    /// The `--permission` level this admission stands for, if one was named.
    pub permission: Option<&'static str>,
}

/// The ordered `--permission` levels, lowest first.
const PERMISSION_LEVELS: [&str; 4] = ["read-only", "ask", "auto", "full"];

impl Admission {
    /// The individual flags, as before `--permission` existed.
    pub fn flags(allow_effects: bool, allow_session_start: bool, allow_content: bool) -> Self {
        Self {
            allow_effects,
            allow_session_start,
            allow_content,
            permission: None,
        }
    }

    /// The flags one `--permission` level stands for, read from
    /// `x-reb-mcp.permission`, so the contract and the server cannot disagree.
    pub fn for_level(spec: &Value, level: &str) -> Result<Self, String> {
        let name = PERMISSION_LEVELS
            .iter()
            .copied()
            .find(|name| *name == level)
            .ok_or("Unknown --permission level. Use read-only, ask, auto or full.")?;
        let policy = &spec["x-reb-mcp"]["permission"];
        let levels = policy["levels"].as_array().cloned().unwrap_or_default();
        let names = levels
            .iter()
            .map(|entry| entry["name"].as_str().unwrap_or(""))
            .collect::<Vec<_>>();
        if policy["flag"] != "--permission" || names != PERMISSION_LEVELS {
            return Err("Unsupported x-reb-mcp permission".into());
        }
        let entry = &levels[PERMISSION_LEVELS.iter().position(|n| *n == name).unwrap()];
        let flags = entry["flags"]
            .as_array()
            .ok_or("Unsupported x-reb-mcp permission flags")?
            .iter()
            .map(|flag| flag.as_str().unwrap_or(""))
            .collect::<Vec<_>>();
        let known = [
            "--allow-effects",
            "--allow-session-start",
            "--omit-content",
            "--allow-content",
        ];
        if flags.iter().any(|flag| !known.contains(flag)) {
            return Err("Unsupported x-reb-mcp permission flags".into());
        }
        let has = |flag: &str| flags.contains(&flag);
        let admission = Self {
            allow_effects: has("--allow-effects"),
            allow_session_start: has("--allow-session-start"),
            allow_content: has("--allow-content"),
            permission: Some(name),
        };
        if (admission.allow_session_start && !admission.allow_effects)
            || (has("--omit-content") && admission.allow_content)
        {
            return Err("Unsupported x-reb-mcp permission flags".into());
        }
        Ok(admission)
    }
}

/// Operations whose purpose is captured content, listed only with
/// `--allow-content`.
pub(super) fn content_operations(spec: &Value) -> Vec<String> {
    let policy = &spec["x-reb-mcp"]["content_reads"];
    if policy["flag"] != "--allow-content" {
        return Vec::new();
    }
    policy["operations"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// One rule for listing and calling: effects need `--allow-effects`, content
/// reads need `--allow-content`. Session operations have their own gate.
pub(super) fn admitted(spec: &Value, admission: Admission, name: &str, definition: &Value) -> bool {
    (admission.allow_effects || read_only_eligible(spec, definition))
        && (admission.allow_content || !content_operations(spec).iter().any(|op| op == name))
}

const CONTENT_REFUSED: &str = "This content read is listed only with --allow-content (--permission full), which sends captured content to the model provider. No request was sent";
const EFFECTS_REFUSED: &str = "This tool is outside the read-only list. It is listed with --allow-effects (--permission ask, auto or full). No request was sent";

/// Why this connection does not list `name`, with the flag and the levels that
/// do, or `None` when it does.
pub(super) fn refusal(
    spec: &Value,
    admission: Admission,
    name: &str,
    definition: &Value,
) -> Option<&'static str> {
    if admitted(spec, admission, name, definition) {
        return None;
    }
    let content = !admission.allow_content && content_operations(spec).iter().any(|op| op == name);
    Some(if content {
        CONTENT_REFUSED
    } else {
        EFFECTS_REFUSED
    })
}
