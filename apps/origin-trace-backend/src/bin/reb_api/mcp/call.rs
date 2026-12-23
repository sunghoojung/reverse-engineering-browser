//! One tools/call: argument checks, the request, and the content rules and
//! paging applied to its result before it is projected.
use super::admission::{Admission, refusal};
use super::arguments;
use super::content::{
    ANALYST_ARTIFACT_REFUSED, Boundary, FLOAT32_ARTIFACT_REFUSED, SOURCE_FORMAT_BODY_REFUSED,
    content_question, hidden_parameters, source_format_body,
};
use super::kept::shortened;
use super::listing::binary_response;
use super::paging::{MAX_PAGE_ROUNDS, Pages, narrowing};
use super::polled::Poll;
use super::results::{
    image_policy, inline, project_completed, project_document, project_image, project_part,
    sent_len, tool_message,
};
use super::schema::{PART, defaults, input_schema, is_switch, reads_again};
use super::session::START_TOOL;
use super::summary::{CutCall, KeptAs, read_part};
use super::{Connection, Operation, projection};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A checked argument as the HTTP API takes it.
fn param_text(definition: &Value, name: &str, value: &Value) -> Result<String, String> {
    let declared = definition["parameters"]
        .as_array()
        .and_then(|list| list.iter().find(|parameter| parameter["name"] == name))
        .map_or(&Value::Null, |parameter| &parameter["schema"]);
    match value {
        Value::String(text) if !text.contains(['\r', '\n']) => Ok(text.clone()),
        Value::String(_) => Err(format!(
            "{name} cannot hold a line break. No request was sent"
        )),
        Value::Bool(value) if is_switch(declared) => Ok(u8::from(*value).to_string()),
        value => Ok(value.to_string()),
    }
}

/// The refusal of a tool that does not exist, with the one it most likely
/// stands for.
pub(super) fn unknown_tool(ops: &BTreeMap<String, Operation>, name: &str) -> String {
    let names = ops.keys().map(String::as_str).chain([START_TOOL]);
    let near = arguments::nearest(name, &names.collect::<Vec<_>>())
        .map(|near| format!(" Did you mean {near}?"))
        .unwrap_or_default();
    format!("Unknown OpenAPI operationId.{near} No request was sent")
}

pub(super) async fn call_tool(
    spec: &Value,
    ops: &BTreeMap<String, Operation>,
    connection: Connection<'_>,
    params: &Value,
) -> Value {
    let Connection {
        base,
        admission,
        timeout,
        expected_instance,
        kept,
    } = connection;
    let allow_content = admission.allow_content;
    let projection = match projection(spec) {
        Ok(projection) => projection,
        Err(error) => return tool_message(error, true),
    };
    let name = params["name"].as_str().unwrap_or("");
    let Some((method, path, definition)) = ops.get(name) else {
        return tool_message(unknown_tool(ops, name), true);
    };
    if let Some(refusal) = refusal(spec, admission, name, definition) {
        return tool_message(refusal, true);
    }
    let arguments = if params.get("arguments").is_none() {
        json!({})
    } else if params["arguments"].is_object() {
        params["arguments"].clone()
    } else {
        return tool_message("Tool arguments must be a JSON object", true);
    };
    // With a part a call with effects is never sent: what it did is done.
    let again = reads_again(spec, definition);
    if !again && let Some(part) = arguments[PART].as_str() {
        return match kept.part(name, part, projection.inline_limit) {
            Ok((part, answer)) => project_part(part, &answer, projection.inline_limit),
            Err(error) => tool_message(error, true),
        };
    }
    let schema = match input_schema(spec, definition) {
        Ok(schema) => schema,
        Err(error) => return tool_message(error, true),
    };
    let arguments = arguments::accepted(&schema, &arguments);
    match arguments::refusal(&schema, &arguments) {
        Ok(None) => {}
        Ok(Some(error)) => {
            let error = format!("{error} No request was sent");
            let mut result = json!({"code":"invalid_request", "error":error, "details":{}});
            if let Some(guidance) = origin_trace_backend::action_guidance::action_guidance(
                &schema["properties"]["body"],
                &arguments["body"],
            ) {
                result["details"] =
                    serde_json::to_value(guidance).expect("contract action guidance");
            }
            let mut message = tool_message(result.to_string(), true);
            message["structuredContent"] = result;
            return message;
        }
        Err(error) => return tool_message(error, true),
    }
    let mut call_params = BTreeMap::new();
    let mut body = None;
    for (key, value) in arguments.as_object().into_iter().flatten() {
        if key == "body" {
            body = Some(match serde_json::to_vec(value) {
                Ok(bytes) => bytes,
                Err(error) => return tool_message(error.to_string(), true),
            });
            continue;
        }
        match param_text(definition, key, value) {
            Ok(text) => {
                call_params.insert(key.clone(), text);
            }
            Err(error) => return tool_message(error, true),
        }
    }
    if binary_response(definition) {
        return tool_message(
            "OpenAPI MCP projection does not inline binary responses. Use reb-api call with --output. No request was sent",
            true,
        );
    }
    let part = call_params.remove(PART);
    for (parameter, value) in defaults(definition) {
        call_params.entry(parameter).or_insert(value);
    }
    // Credential header and cookie values, and page text beyond control
    // names, go to the provider only at Full access.
    if allow_content {
        for parameter in hidden_parameters(spec, name) {
            call_params.insert(parameter.to_owned(), "1".to_owned());
        }
    }
    if !allow_content && let Some(refused) = content_question(definition, &call_params) {
        return tool_message(refused, true);
    }
    if name == "analyst_action"
        && !allow_content
        && arguments["body"]["action"] == "run_local_analyst_script"
        && !arguments["body"]["evidence"]["selected_artifact"].is_null()
    {
        return tool_message(
            format!("{ANALYST_ARTIFACT_REFUSED} No request was sent"),
            true,
        );
    }
    // Its rows hold the samples themselves, so an artifact named here would
    // come back byte for byte. Only what the caller sent may be compared.
    if name == "compare_float32"
        && !allow_content
        && ["input", "reference"].iter().any(|side| {
            let side = &arguments["body"][*side];
            !side.is_null() && !matches!(side["source"]["kind"].as_str(), Some("bits" | "bytes"))
        })
    {
        return tool_message(FLOAT32_ARTIFACT_REFUSED, true);
    }
    // Only a body can be laid out as JSON, so that form needs no request.
    if name == "get_source_format"
        && !allow_content
        && call_params.get("language").map(String::as_str) == Some("json")
    {
        return tool_message(
            format!("{SOURCE_FORMAT_BODY_REFUSED} No request was sent"),
            true,
        );
    }
    let pages = Pages::of(spec, definition, &projection.page_extension);
    let limit = projection.inline_limit;
    let given = arguments.as_object().expect("checked arguments");
    // A paged operation whose answer would not be inlined is asked again for
    // smaller pages until one fits or no page can shrink further. A part is
    // read from the answer to the arguments as given, so it asks once.
    let mut rounds = 0usize;
    let (document, page) = loop {
        let completed = match super::exchange(super::ExchangeRequest {
            method,
            path,
            definition,
            base,
            params: &call_params,
            body: body.clone(),
            timeout,
            json_errors: true,
            missing_body: "Operation requires a JSON object body",
            expected_instance,
            spool: None,
        })
        .await
        {
            Ok(completed) => completed,
            Err(error) => return tool_message(error.to_string(), true),
        };
        if let Some(error) = super::ignored_filters(definition, &call_params, &completed, None) {
            return tool_message(error, true);
        }
        rounds += 1;
        let smaller = pages.filter(|_| part.is_none() && rounds < MAX_PAGE_ROUNDS);
        if completed.too_large
            && let Some(shrunk) = smaller
                .and_then(|pages| pages.shrunk(&call_params, super::MEMORY_RESPONSE_BYTES, limit))
        {
            call_params = shrunk;
            continue;
        }
        if completed.too_large
            && let Some(skipped) = smaller.and_then(|pages| pages.past_row(given, &call_params))
        {
            let mut result = inline(skipped, limit);
            result["isError"] = json!(true);
            return result;
        }
        if completed.unreadable || !(200..300).contains(&completed.status) {
            return project_completed(spec, &completed);
        }
        if name == "get_source_format"
            && !allow_content
            && completed.status == 200
            && source_format_body(&completed.bytes)
        {
            return tool_message(SOURCE_FORMAT_BODY_REFUSED, true);
        }
        let document = match serde_json::from_slice::<Value>(&completed.bytes) {
            Ok(document) => document,
            Err(error) => return tool_message(error.to_string(), true),
        };
        let mut document = admitted_document(
            connection,
            document,
            &Boundary::new(
                spec,
                name,
                definition,
                completed.status,
                projection.summary_string_chars,
            ),
            name,
        );
        if let Some(poll) = Poll::of(connection.backend(), name, &arguments["body"]) {
            kept.polled.join(&poll, &mut document);
        }
        // Such as a 202 that says work goes on: it is no page of anything.
        if completed.status != 200 && again {
            let call = CutCall {
                arguments: None,
                kept: None,
                narrow: String::new(),
                page: None,
            };
            return project_document(document, limit, &call);
        }
        // Measured as it is sent, with what it says of its page: a page that
        // only its own mcp_page takes past the limit would be cut, and the next
        // one goes on after the rows that were cut out of it.
        let page = pages
            .filter(|pages| pages.continues(&document))
            .map(|pages| pages.describe(given, &call_params, &document));
        if let Some(pages) = smaller.filter(|_| page.is_some())
            && let size = sent_len(&document, page.as_ref())
            && size > limit
            && let Some(mut shrunk) = pages.shrunk(&call_params, size, limit)
        {
            pages.pin(&document, &mut shrunk);
            call_params = shrunk;
            continue;
        }
        break (document, page);
    };
    // A screenshot is projected as an image before the inline limit applies;
    // it is admitted only with content, as content_reads lists it.
    if allow_content && let Some(policy) = image_policy(spec, name) {
        return project_image(document, &policy, limit);
    }
    if let Some(part) = part {
        return match read_part(&document, limit, "", &part) {
            Ok(part) => project_part(part, &document, limit),
            Err(error) => tool_message(error, true),
        };
    }
    let settled = match pages {
        Some(pages) => pages.settled(given, &call_params, &document),
        None => given.clone(),
    };
    let pages = pages.filter(|_| page.is_some());
    let mut cut = CutCall {
        arguments: Some(&settled),
        kept: None,
        narrow: narrowing(spec, definition, pages, given, &call_params),
        page,
    };
    let short;
    if !again && sent_len(&document, cut.page.as_ref()) > limit {
        let (name, dropped) = kept.keep(name, &document, projection.kept);
        cut.kept = Some(KeptAs { name, dropped });
        short = settled
            .iter()
            .map(|(name, value)| {
                let value = shortened(value, projection.summary_string_chars);
                (name.clone(), value)
            })
            .collect();
        cut.arguments = Some(&short);
    }
    project_document(document, limit, &cut)
}

/// What a connection may read of an answer: the session context with this
/// connection's own admission, and content only where it is admitted. The rule
/// is content admission itself, never --omit-content: a connection that names
/// neither flag is not one that may read content. It holds for the whole
/// answer before it is paged, cut or read in parts, so none of those can show
/// more than it.
fn admitted_document(
    connection: Connection<'_>,
    mut document: Value,
    boundary: &Boundary<'_>,
    name: &str,
) -> Value {
    let Admission {
        allow_effects,
        allow_content,
        allow_session_start,
        ..
    } = connection.admission;
    if name == "get_session_context" && document.is_object() {
        document["endpoint"] = json!(connection.base.trim_end_matches('/'));
        document["allow_effects"] = json!(allow_effects);
        document["effects_admission"] = json!(if allow_effects {
            "effects_exposed_not_authorized"
        } else {
            "read_only_projection"
        });
        document["mcp_admission"] = json!({
            "permission": connection.admission.permission,
            "effects": allow_effects,
            "session_start": allow_session_start,
            "content_reads": allow_content,
            "content_omitted": !allow_content,
        });
    }
    if allow_content {
        document
    } else {
        boundary.withhold(&document)
    }
}
