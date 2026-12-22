//! HTTP results as MCP tool results: inline JSON, the structural summary, a
//! 304 status object, a bounded error, or an image checked against its policy.
use super::content::Boundary;
use super::summary::{structural_summary, summary_text};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How a result is brought within the inline limit.
#[derive(Clone, Copy)]
pub(super) struct Inline<'a> {
    pub limit: usize,
    pub string_chars: usize,
    /// The rules a structural summary applies first, or `None` when the
    /// document already went through them.
    pub withhold: Option<&'a Boundary<'a>>,
    /// The query parameters a caller lowers to be answered in full.
    pub lower: &'a [&'a str],
}

/// `x-reb-mcp.image_results` for one operation: the result field that holds
/// the image, the media types it may have and its largest decoded size.
pub(super) struct ImagePolicy {
    field: String,
    media_types: Vec<String>,
    max_bytes: usize,
}

pub(super) fn image_policy(spec: &Value, name: &str) -> Option<ImagePolicy> {
    let policy = &spec["x-reb-mcp"]["image_results"];
    let listed = policy["operations"]
        .as_array()
        .is_some_and(|operations| operations.iter().any(|listed| listed == name));
    if policy["flag"] != "--allow-content" || !listed {
        return None;
    }
    Some(ImagePolicy {
        field: policy["field"].as_str()?.to_owned(),
        media_types: policy["media_types"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        max_bytes: usize::try_from(policy["max_bytes"].as_u64()?).ok()?,
    })
}

/// The leading bytes each declared image type starts with, so a result is
/// passed on as an image only when its bytes are one.
fn image_signature(media_type: &str) -> Option<&'static [u8]> {
    match media_type {
        "image/jpeg" => Some(&[0xff, 0xd8, 0xff]),
        "image/png" => Some(b"\x89PNG\r\n\x1a\n"),
        _ => None,
    }
}

/// A result that carries one image becomes an MCP image block, and the rest
/// of the result follows as JSON text. The image is checked against the
/// policy first; anything else is refused rather than inlined, so this never
/// becomes a path for other binary content.
pub(super) fn project_image(bytes: &[u8], policy: &ImagePolicy, limit: usize) -> Value {
    use base64::Engine;
    let refused = |reason: &str| {
        tool_message(
            format!("The image result was not returned: {reason}. Nothing else was read"),
            true,
        )
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(bytes) else {
        return refused("the result is not JSON");
    };
    let Some(image) = value.get_mut(&policy.field).and_then(Value::as_object_mut) else {
        return refused("the result has no image");
    };
    let Some(media_type) = image
        .get("media_type")
        .and_then(Value::as_str)
        .filter(|kind| policy.media_types.iter().any(|listed| listed == kind))
        .map(str::to_owned)
    else {
        return refused("the image type is not one the contract declares");
    };
    let Some(Value::String(data)) = image.remove("base64") else {
        return refused("the image has no base64 data");
    };
    // At most four encoded bytes per three decoded, so an oversized image is
    // refused before it is decoded.
    if data.len() > policy.max_bytes.div_ceil(3) * 4 {
        return refused("the image is larger than the contract allows");
    }
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&data) else {
        return refused("the image data is not base64");
    };
    if decoded.is_empty()
        || decoded.len() > policy.max_bytes
        || !image_signature(&media_type).is_some_and(|magic| decoded.starts_with(magic))
    {
        return refused("the image bytes do not match their declared type and size");
    }
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    if text.len() > limit {
        return refused("the result beside the image exceeds the inline limit");
    }
    json!({
        "content": [
            {"type": "image", "data": data, "mimeType": media_type},
            {"type": "text", "text": text}
        ],
        "structuredContent": value,
        "isError": false
    })
}

pub(super) fn tool_message(text: impl Into<String>, is_error: bool) -> Value {
    json!({
        "content": [{"type": "text", "text": text.into()}],
        "isError": is_error
    })
}

fn not_modified_result(headers: &BTreeMap<String, String>) -> Value {
    let mut body = json!({"http_status": 304});
    if let Some(etag) = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("etag"))
        .map(|(_, value)| value)
        && !etag.is_empty()
        && etag.len() <= 256
        && !etag.chars().any(char::is_control)
    {
        body["etag"] = json!(etag);
    }
    let mut result = tool_message(
        serde_json::to_string(&body).unwrap_or_else(|_| "{\"http_status\":304}".to_owned()),
        false,
    );
    result["structuredContent"] = body;
    result
}

pub(super) fn project_completed(
    spec: &Value,
    status: u16,
    headers: &BTreeMap<String, String>,
    bytes: &[u8],
    unreadable: bool,
    inline: Inline<'_>,
) -> Value {
    if status == 304 {
        return not_modified_result(headers);
    }
    if unreadable || !(200..300).contains(&status) {
        let error = super::bounded_http_error(spec, status, bytes);
        return tool_message(error.to_string(), true);
    }
    project_success_body(bytes, inline)
}

pub(super) fn project_success_body(bytes: &[u8], inline: Inline<'_>) -> Value {
    let Inline {
        limit,
        string_chars,
        withhold,
        lower,
    } = inline;
    let value: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(error) => {
            if bytes.len() > limit {
                return tool_message(
                    json!({
                        "error": "response exceeds the OpenAPI MCP inline limit",
                        "bytes": bytes.len(),
                        "limit": limit
                    })
                    .to_string(),
                    true,
                );
            }
            return tool_message(error.to_string(), true);
        }
    };
    let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
    if bytes.len() <= limit && pretty.len() <= limit {
        let mut result = tool_message(pretty, false);
        add_incomplete(&mut result, &value);
        if value.is_object() {
            result["structuredContent"] = value;
        }
        return result;
    }
    let value = withhold.map_or_else(|| value.clone(), |boundary| boundary.withhold(&value));
    let summary = structural_summary(bytes, limit, string_chars, lower, &value);
    let text = summary_text(&summary, limit);
    if text.len() > limit || text.is_empty() {
        return tool_message(
            json!({
                "error": "response exceeds the OpenAPI MCP inline limit",
                "bytes": bytes.len(),
                "limit": limit
            })
            .to_string(),
            true,
        );
    }
    let mut result = tool_message(text, false);
    add_incomplete(&mut result, &value);
    result["structuredContent"] = summary;
    result
}

/// An answer the backend marks `incomplete`, such as a request index that was
/// behind its store, says so again as its own text block after the document,
/// where it is not one key among the rows or lost in a structural summary.
fn add_incomplete(result: &mut Value, value: &Value) {
    let Some(sentence) = value["incomplete"].as_str() else {
        return;
    };
    if let Some(content) = result["content"].as_array_mut() {
        content.push(json!({"type": "text", "text": format!("Incomplete answer. {sentence}")}));
    }
}
