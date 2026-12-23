//! HTTP results as MCP tool results: inline JSON, the start of an answer too
//! large to inline, a 304 status object, a bounded error, or an image checked
//! against its policy.
use super::summary::{CutCall, compact_len, result_text, structural_summary};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Where an answer says which page of its operation it is.
pub(super) const PAGE_KEY: &str = "mcp_page";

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
pub(super) fn project_image(mut value: Value, policy: &ImagePolicy, limit: usize) -> Value {
    use base64::Engine;
    let refused = |reason: &str| {
        tool_message(
            format!("The image result was not returned: {reason}. Nothing else was read"),
            true,
        )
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

/// A result that is not a document: a 304 status object or a bounded error.
pub(super) fn project_completed(spec: &Value, completed: &super::CompletedExchange) -> Value {
    if completed.status == 304 {
        return not_modified_result(&completed.headers);
    }
    let error = super::bounded_http_error(spec, completed.status, &completed.bytes);
    tool_message(error.to_string(), true)
}

/// A JSON value as a tool result, whose caller has checked that it fits.
pub(super) fn inline(value: Value, limit: usize) -> Value {
    let mut result = tool_message(result_text(&value, limit), false);
    if value.is_object() {
        result["structuredContent"] = value;
    }
    result
}

/// A document: inlined whole with its `mcp_page` when it fits the limit, else
/// cut to its start.
pub(super) fn project_document(document: Value, limit: usize, call: &CutCall<'_>) -> Value {
    let sentence = document["incomplete"].as_str().map(str::to_owned);
    let mut result = whole_or_cut(document, limit, call);
    add_incomplete(&mut result, sentence.as_deref());
    result
}

/// One part of a document, which is as incomplete as the document it is of.
pub(super) fn project_part(part: Value, document: &Value, limit: usize) -> Value {
    let mut result = inline(part, limit);
    add_incomplete(&mut result, document["incomplete"].as_str());
    result
}

/// The size of an answer as it is sent: with its `mcp_page`.
pub(super) fn sent_len(document: &Value, page: Option<&Value>) -> usize {
    let page = page.filter(|_| document.is_object()).map_or(0, |page| {
        // The key, its quotes and colon, and the comma before it.
        compact_len(page) + PAGE_KEY.len() + 4
    });
    compact_len(document).saturating_add(page)
}

fn whole_or_cut(mut document: Value, limit: usize, call: &CutCall<'_>) -> Value {
    let paged = match (&call.page, document.as_object_mut()) {
        (Some(page), Some(fields)) => {
            fields.insert(PAGE_KEY.to_owned(), page.clone());
            true
        }
        _ => false,
    };
    if compact_len(&document) <= limit {
        return inline(document, limit);
    }
    // A cut answer says it once, beside the document.
    if paged && let Some(fields) = document.as_object_mut() {
        fields.remove(PAGE_KEY);
    }
    inline(structural_summary(limit, &document, call), limit)
}

/// An answer the backend marks `incomplete`, such as a request index that was
/// behind its store, says so again as its own text block after the document,
/// where it is not one key among the rows.
fn add_incomplete(result: &mut Value, sentence: Option<&str>) {
    if let (Some(sentence), Some(content)) = (sentence, result["content"].as_array_mut()) {
        content.push(json!({"type": "text", "text": format!("Incomplete answer. {sentence}")}));
    }
}
