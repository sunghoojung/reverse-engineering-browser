//! One tools/call: argument checks, the request, and the content rules and
//! paging applied to its result before it is projected.
use super::admission::{Admission, CONTENT_REFUSED, admitted};
use super::content::{
    ANALYST_ARTIFACT_REFUSED, SOURCE_FORMAT_BODY_REFUSED, drop_keys, hidden_parameters,
    omit_content_fields, paused_value_keys, policy_keys, researcher_text_key, source_format_body,
};
use super::listing::binary_response;
use super::paging::{MAX_PAGE_ROUNDS, Pages, narrowing};
use super::results::{
    image_policy, inline, project_completed, project_document, project_image, tool_message,
};
use super::schema::{PART, defaults, input_schema, reads_parts, schema_violation};
use super::summary::{CutCall, compact_len, read_part};
use super::{Connection, Operation, Projection, missing_parameter, projection, read_only_eligible};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn param_text(value: &Value) -> Result<String, String> {
    match value {
        Value::String(text) if !text.contains(['\r', '\n']) => Ok(text.clone()),
        Value::String(_) => Err("line break in parameter".into()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(value) => Ok(value.to_string()),
        _ => Err("parameter must be a string, number, or boolean".into()),
    }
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
    } = connection;
    let Admission {
        allow_effects,
        omit_content,
        allow_content,
        ..
    } = admission;
    let projection = match projection(spec) {
        Ok(projection) => projection,
        Err(error) => return tool_message(error, true),
    };
    let name = params["name"].as_str().unwrap_or("");
    let Some((method, path, definition)) = ops.get(name) else {
        return tool_message("Unknown OpenAPI operationId. No request was sent", true);
    };
    if !allow_effects && !read_only_eligible(spec, definition) {
        return tool_message(
            "Operation is outside the read-only OpenAPI projection. No request was sent",
            true,
        );
    }
    if !admitted(spec, admission, name, definition) {
        return tool_message(CONTENT_REFUSED, true);
    }
    let arguments = if params.get("arguments").is_none() {
        json!({})
    } else if params["arguments"].is_object() {
        params["arguments"].clone()
    } else {
        return tool_message("Tool arguments must be a JSON object", true);
    };
    let mut call_params = BTreeMap::new();
    let mut body = None;
    for (key, value) in arguments.as_object().unwrap() {
        if key == "body" {
            if definition.get("requestBody").is_none() {
                return tool_message("Operation does not accept a body", true);
            }
            if !value.is_object() {
                return tool_message("Request body must be a JSON object", true);
            }
            body = Some(match serde_json::to_vec(value) {
                Ok(bytes) => bytes,
                Err(error) => return tool_message(error.to_string(), true),
            });
            continue;
        }
        match param_text(value) {
            Ok(text) => {
                call_params.insert(key.clone(), text);
            }
            Err(error) => return tool_message(error, true),
        }
    }
    if let Some(parameters) = definition.get("parameters").and_then(Value::as_array) {
        for parameter in parameters {
            if parameter["required"] == true
                && !call_params.contains_key(parameter["name"].as_str().unwrap_or(""))
            {
                let name = parameter["name"].as_str().unwrap_or("");
                return tool_message(missing_parameter(definition, name), true);
            }
        }
    }
    if definition.get("requestBody").is_some() && body.is_none() {
        return tool_message("Operation requires a JSON object body", true);
    }
    let schema = match input_schema(spec, definition) {
        Ok(schema) => schema,
        Err(error) => return tool_message(error, true),
    };
    match schema_violation(&schema, &arguments) {
        Ok(None) => {}
        Ok(Some(error)) => {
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
    if binary_response(definition) {
        return tool_message(
            "OpenAPI MCP projection does not inline binary responses. Use reb-api call with --output. No request was sent",
            true,
        );
    }
    let part = reads_parts(spec, definition)
        .then(|| call_params.remove(PART))
        .flatten();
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
    // A paged operation whose answer would not be inlined is asked again for
    // smaller pages until one fits or no page can shrink further. A part is
    // read from the answer to the arguments as given, so it asks once.
    let mut rounds = 0usize;
    let document = loop {
        let completed = match super::exchange(super::ExchangeRequest {
            method,
            path,
            definition,
            base,
            params: &call_params,
            body: body.clone(),
            timeout: timeout + super::wait_allowance(definition, &call_params),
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
            && let Some(skipped) = smaller
                .zip(arguments.as_object())
                .and_then(|(pages, given)| pages.past_row(given, &call_params))
        {
            let mut result = inline(skipped, limit);
            result["isError"] = json!(true);
            return result;
        }
        if completed.status != 200 || completed.unreadable {
            return project_completed(spec, &completed, limit);
        }
        if name == "get_source_format" && !allow_content && source_format_body(&completed.bytes) {
            return tool_message(SOURCE_FORMAT_BODY_REFUSED, true);
        }
        let document = match serde_json::from_slice::<Value>(&completed.bytes) {
            Ok(document) => document,
            Err(error) => return tool_message(error.to_string(), true),
        };
        let document = admitted_document(spec, name, connection, document, &projection);
        if let Some(pages) = smaller
            && let size = compact_len(&document)
            && size > limit
            && let Some(mut shrunk) = pages.shrunk(&call_params, size, limit)
        {
            pages.pin(&document, &mut shrunk);
            call_params = shrunk;
            continue;
        }
        break document;
    };
    // A screenshot is projected as an image before the inline limit applies;
    // it is admitted only with content, as content_reads lists it.
    if allow_content && let Some(policy) = image_policy(spec, name) {
        return project_image(document, &policy, limit);
    }
    // Only a result that is cut or read in parts leaves the content rule of an
    // inlined one, so there it holds whatever flags the connection has.
    let omitted = |document: Value| {
        if allow_content || omit_content {
            return document;
        }
        omit_content_fields(
            &document,
            None,
            projection.summary_string_chars,
            &[],
            researcher_text_key(spec, name),
            true,
        )
    };
    if let Some(part) = part {
        return match read_part(&omitted(document), limit, &part) {
            Ok(part) => inline(part, limit),
            Err(error) => tool_message(error, true),
        };
    }
    let given = arguments.as_object().expect("checked arguments");
    let page = pages.map(|pages| pages.describe(given, &call_params, &document));
    let document = if compact_len(&document) > limit {
        omitted(document)
    } else {
        document
    };
    let settled = match pages {
        Some(pages) => pages.settled(given, &call_params, &document),
        None => given.clone(),
    };
    project_document(
        document,
        limit,
        &CutCall {
            arguments: reads_parts(spec, definition).then_some(&settled),
            narrow: narrowing(spec, definition, pages, given),
            page,
        },
    )
}

/// What a connection may read of a 200 document: the session context with this
/// connection's own admission, and content omitted by its level.
fn admitted_document(
    spec: &Value,
    name: &str,
    connection: Connection<'_>,
    mut document: Value,
    projection: &Projection,
) -> Value {
    let Admission {
        allow_effects,
        omit_content,
        allow_content,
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
            "session_start": connection.admission.allow_session_start,
            "content_reads": allow_content,
            "content_omitted": omit_content,
        });
    }
    // Values read out of a paused page, and the page-derived names they are
    // keyed by, are gated on content admission itself rather than on the omit
    // flag: `--allow-effects` alone sets neither flag, and without this the
    // raw-flag path would hand a model exactly what `--permission full` is
    // required for.
    let page_keys = paused_value_keys(spec, name);
    if omit_content || (!allow_content && !page_keys.is_empty()) {
        document = omit_content_fields(
            &document,
            None,
            projection.summary_string_chars,
            &page_keys,
            researcher_text_key(spec, name),
            omit_content,
        );
    }
    // Values a captured module computed, and digests of its memory, are
    // admitted with content itself, like paused values above.
    let run_keys = policy_keys(spec, "run_values", name);
    if !allow_content && !run_keys.is_empty() {
        document = drop_keys(&document, &run_keys);
    }
    document
}
