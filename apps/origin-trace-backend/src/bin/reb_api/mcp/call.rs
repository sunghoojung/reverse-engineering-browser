//! One tools/call: argument checks, the request, and the content rules and
//! paging applied to its result before it is projected.
use super::admission::{Admission, refusal};
use super::content::{
    ANALYST_ARTIFACT_REFUSED, Boundary, FLOAT32_ARTIFACT_REFUSED, SOURCE_FORMAT_BODY_REFUSED,
    hidden_parameters, source_format_body,
};
use super::listing::binary_response;
use super::paging::{MAX_PAGE_ROUNDS, oversized, page_sizes, pin_pages, shrunk_pages};
use super::results::{Inline, image_policy, project_completed, project_image, tool_message};
use super::schema::{input_schema, schema_violation};
use super::{Connection, Operation, missing_parameter, projection};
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
    // A paged operation whose result would not be inlined is asked again
    // with its page parameters halved, until the result fits or no page can
    // shrink further; the structural summary is the last resort.
    let mut rounds = 0usize;
    let completed = loop {
        let mut completed = match super::exchange(super::ExchangeRequest {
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
        if name == "get_source_format"
            && !allow_content
            && completed.status == 200
            && !completed.unreadable
            && source_format_body(&completed.bytes)
        {
            return tool_message(SOURCE_FORMAT_BODY_REFUSED, true);
        }
        if name == "get_session_context" && completed.status == 200 && !completed.unreadable {
            let value = serde_json::from_slice::<Value>(&completed.bytes);
            if let Ok(mut value) = value
                && value.is_object()
            {
                value["endpoint"] = json!(base.trim_end_matches('/'));
                value["allow_effects"] = json!(allow_effects);
                value["effects_admission"] = json!(if allow_effects {
                    "effects_exposed_not_authorized"
                } else {
                    "read_only_projection"
                });
                value["mcp_admission"] = json!({
                    "permission": admission.permission,
                    "effects": allow_effects,
                    "session_start": admission.allow_session_start,
                    "content_reads": allow_content,
                    "content_omitted": !allow_content,
                });
                completed.bytes = serde_json::to_vec(&value).expect("session context JSON");
            }
        }
        // Gated on content admission itself, never on --omit-content: a
        // connection that names neither flag is not one that may read content.
        if !allow_content
            && (200..300).contains(&completed.status)
            && !completed.unreadable
            && let Ok(value) = serde_json::from_slice::<Value>(&completed.bytes)
        {
            let shown = Boundary::new(
                spec,
                name,
                definition,
                completed.status,
                projection.summary_string_chars,
            )
            .withhold(&value);
            completed.bytes = serde_json::to_vec(&shown).expect("withheld content JSON");
        }
        rounds += 1;
        if completed.status == 200
            && !completed.unreadable
            && rounds < MAX_PAGE_ROUNDS
            && oversized(&completed.bytes, projection.inline_limit)
            && let Some(mut shrunk) =
                shrunk_pages(&projection.page_extension, definition, &call_params)
        {
            pin_pages(
                spec,
                &projection.page_extension,
                definition,
                &completed.bytes,
                &mut shrunk,
            );
            call_params = shrunk;
            continue;
        }
        break completed;
    };
    // A screenshot is projected as an image before the inline limit applies;
    // it is admitted only with content, as content_reads lists it.
    if allow_content
        && completed.status == 200
        && !completed.unreadable
        && let Some(policy) = image_policy(spec, name)
    {
        return project_image(&completed.bytes, &policy, projection.inline_limit);
    }
    // With content admitted the document is still whole, and a summary of it
    // must not carry what its pages are for.
    let boundary = allow_content.then(|| {
        Boundary::new(
            spec,
            name,
            definition,
            completed.status,
            projection.summary_string_chars,
        )
    });
    project_completed(
        spec,
        completed.status,
        &completed.headers,
        &completed.bytes,
        completed.unreadable,
        Inline {
            limit: projection.inline_limit,
            string_chars: projection.summary_string_chars,
            withhold: boundary.as_ref(),
            lower: &page_sizes(definition),
        },
    )
}
