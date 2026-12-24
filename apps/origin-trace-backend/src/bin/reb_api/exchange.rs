//! One HTTP request to the loopback API, shared by `reb-api call` and the MCP
//! tools: the response read within its limits, and errors reduced to known
//! fields.
use super::catalog::missing_parameter;
use super::endpoint::root_url;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom, Write},
    time::Duration,
};

/// Extra client time for an operation that deliberately waits on the server,
/// named by `x-reb-wait-parameter` in milliseconds, so the configured timeout
/// stays a bound on transport time rather than on the requested wait.
pub(super) fn wait_allowance(definition: &Value, params: &BTreeMap<String, String>) -> f64 {
    let Some(name) = definition["x-reb-wait-parameter"].as_str() else {
        return 0.0;
    };
    let default = definition["parameters"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["name"] == name))
        .and_then(|item| item["schema"]["default"].as_u64());
    let milliseconds = params
        .get(name)
        .and_then(|value| value.parse::<u64>().ok())
        .or(default)
        .unwrap_or(0)
        .min(60_000);
    milliseconds as f64 / 1000.0
}

/// A backend that predates filtered reads ignores the filter parameters and
/// returns the unfiltered tail. Operations that echo their filters declare the
/// echo key; its absence after a filtered call means the filters were ignored.
/// A spooled body is read from `spool` and left at its start.
pub(super) fn ignored_filters(
    definition: &Value,
    params: &BTreeMap<String, String>,
    completed: &CompletedExchange,
    spool: Option<&mut std::fs::File>,
) -> Option<String> {
    let key = definition["x-reb-filter-echo"].as_str()?;
    let filtered = params
        .keys()
        .any(|name| !matches!(name.as_str(), "limit" | "If-None-Match"));
    if !filtered || completed.status != 200 || completed.unreadable {
        return None;
    }
    let echoed = match spool.filter(|_| completed.spooled) {
        Some(file) => {
            let echoed = has_key(std::io::BufReader::new(&mut *file), key);
            file.seek(SeekFrom::Start(0)).ok()?;
            echoed
        }
        None => has_key(completed.bytes.as_slice(), key),
    };
    if echoed? {
        return None;
    }
    Some(format!(
        "The backend ignored the filters for {} and returned unfiltered records, so it predates filtered reads. Update Origin Trace. The unfiltered result was discarded.",
        definition["operationId"]
            .as_str()
            .unwrap_or("this operation")
    ))
}
/// Whether a JSON document is an object with top-level `key`, read as a
/// stream: a spooled body can be larger than memory. `None` when it is not
/// JSON.
fn has_key(body: impl Read, key: &str) -> Option<bool> {
    use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
    struct Keys<'a>(&'a str);
    impl<'de> Visitor<'de> for Keys<'_> {
        type Value = bool;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a JSON document")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<bool, A::Error> {
            let mut found = false;
            while let Some(name) = map.next_key::<String>()? {
                map.next_value::<IgnoredAny>()?;
                found |= name == self.0;
            }
            Ok(found)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<bool, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(false)
        }
        fn visit_bool<E>(self, _: bool) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_i64<E>(self, _: i64) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_u64<E>(self, _: u64) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_f64<E>(self, _: f64) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_str<E>(self, _: &str) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_unit<E>(self) -> Result<bool, E> {
            Ok(false)
        }
    }
    let mut deserializer = serde_json::Deserializer::from_reader(body);
    let found = serde::Deserializer::deserialize_any(&mut deserializer, Keys(key)).ok()?;
    deserializer.end().ok()?;
    Some(found)
}

pub(super) struct CompletedExchange {
    pub(super) status: u16,
    pub(super) headers: BTreeMap<String, String>,
    /// The body, unless it was spooled.
    pub(super) bytes: Vec<u8>,
    /// The success body was streamed whole to the request's spool, which is
    /// left at its start.
    pub(super) spooled: bool,
    /// The body could not be read. `bytes` is a fixed diagnostic, not a partial response.
    pub(super) unreadable: bool,
    /// The success body passed `MEMORY_RESPONSE_BYTES`, so none of it is kept:
    /// an operation that pages is asked for less.
    pub(super) too_large: bool,
}
/// What a call says when nothing listens at its endpoint any more.
pub(super) const NO_BACKEND: &str = "Nothing answers at the session's endpoint";

/// Why a call got no whole answer. reqwest reports its own deadline as "error
/// sending request for url", which reads as if the backend had failed.
/// `waited` is the part of the limit that the call asked the server to wait.
/// A Console command runs for as long as the page lets it, so its text says
/// what ends one.
pub(super) fn transport_error(
    error: &reqwest::Error,
    operation: &Value,
    timeout: f64,
    waited: f64,
) -> String {
    if error.is_connect() {
        return format!(
            "{NO_BACKEND}: its backend has stopped, as it does when the session ends. What it recorded is kept. No request was sent."
        );
    }
    if !error.is_timeout() {
        return format!(
            "The connection to the backend closed before the answer came ({error}). Its session may have ended. The call may have been received, so check before you repeat an action."
        );
    }
    let limit = if waited > 0.0 {
        format!(
            "{} s: its own --timeout of {timeout} s plus the {waited} s this call asked to wait",
            timeout + waited
        )
    } else {
        format!("{timeout} s, its own --timeout")
    };
    format!(
        "reb-api stopped waiting after {limit}. The backend may still be working on the call, so check before you repeat an action. Start reb-api with a larger --timeout SECONDS (at most 3600) to wait longer. get_health shows the call that has waited longest and the free reader slots.{}",
        if operation == "native_console_action" {
            " A Console command waits for a page that is busy, then runs until it returns: native_console_action interrupt stops it. In a page that is paused in the debugger it waits until native_debugger_action resume."
        } else {
            ""
        }
    )
}
/// The most of a body read into memory: an error body, or a success body
/// the MCP projection parses whole to omit content and summarize. A CLI
/// success body is spooled instead, with no limit.
pub(super) const MEMORY_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const TOO_LARGE: &str = r#"{"error":"The answer exceeds the 64 MiB that is read into memory. Narrow the read with the operation's view, filter, limit or paging parameters"}"#;
pub(super) struct ExchangeRequest<'a> {
    pub(super) method: &'a str,
    pub(super) path: &'a str,
    pub(super) definition: &'a Value,
    pub(super) base: &'a str,
    pub(super) params: &'a BTreeMap<String, String>,
    pub(super) body: Option<Vec<u8>>,
    /// Seconds for the transport. A wait the call asks of the server is added.
    pub(super) timeout: f64,
    pub(super) json_errors: bool,
    pub(super) missing_body: &'a str,
    pub(super) expected_instance: Option<&'a str>,
    /// Where a success body streams. Evidence package exports and
    /// comparisons are validated in memory within their own byte limits.
    pub(super) spool: Option<&'a mut std::fs::File>,
}
/// The one HTTP client of this process, so the calls of an MCP connection share
/// a kept-alive connection to the backend. A client for each call left a closed
/// socket behind each time, and a team of agents used up every local port of the
/// machine. Each request sets its own timeout.
pub(super) fn loopback_client() -> reqwest::Result<&'static reqwest::Client> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(CLIENT.get_or_init(|| client))
}

pub(super) async fn exchange(
    request: ExchangeRequest<'_>,
) -> Result<CompletedExchange, Box<dyn std::error::Error>> {
    let ExchangeRequest {
        method,
        path,
        definition,
        base,
        params,
        body,
        timeout,
        json_errors,
        missing_body,
        expected_instance,
        spool,
    } = request;
    let waited = wait_allowance(definition, params);
    let failed = |error: reqwest::Error| {
        transport_error(&error, &definition["operationId"], timeout, waited)
    };
    let mut url = root_url(base)?;
    let mut route = path.to_owned();
    let definitions = definition["parameters"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for parameter in &definitions {
        if parameter["required"] == true
            && !params.contains_key(parameter["name"].as_str().unwrap())
        {
            let name = parameter["name"].as_str().unwrap_or("");
            return Err(missing_parameter(definition, name).into());
        }
    }
    let mut headers = Vec::new();
    let mut query = Vec::new();
    for (name, value) in params {
        let parameter = definitions
            .iter()
            .find(|parameter| parameter["name"] == name.as_str())
            .ok_or_else(|| format!("Unknown parameter: {name}"))?;
        match parameter["in"].as_str() {
            Some("path") => {
                if value.is_empty() {
                    return Err("Path parameter cannot be empty".into());
                }
                let encoded = url::form_urlencoded::byte_serialize(value.as_bytes())
                    .collect::<String>()
                    .replace('+', "%20");
                route = route.replace(&format!("{{{name}}}"), &encoded);
            }
            Some("query") => query.push((name.clone(), value.clone())),
            Some("header") => headers.push((name.clone(), value.clone())),
            _ => return Err("Unsupported parameter location".into()),
        }
    }
    url = url.join(&route)?;
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let binary = definition["responses"]["200"]["content"]
        .get("application/octet-stream")
        .is_some();
    let export_package = definition["operationId"] == "export_evidence_package";
    let mut request = loopback_client()?
        .request(method.parse()?, url)
        .timeout(Duration::from_secs_f64(timeout + waited))
        .header(
            "accept",
            if binary {
                "application/octet-stream"
            } else {
                "application/json"
            },
        );
    for (name, value) in headers {
        request = request.header(name, value);
    }
    if let Some(instance) = expected_instance {
        request = request.header("x-reb-expected-instance", instance);
    }
    if definition.get("requestBody").is_some() {
        let raw = body.ok_or(missing_body)?;
        let limit = definition["x-max-body-bytes"]
            .as_u64()
            .unwrap_or(2 * 1024 * 1024);
        if raw.len() as u64 > limit {
            return Err("Request body exceeds its byte limit".into());
        }
        if definition["operationId"] == "compare_evidence_packages" {
            origin_trace_backend::evidence_comparison::preflight(&raw)?;
            request = request.header("content-type", "application/json").body(raw);
        } else if matches!(
            definition["operationId"].as_str(),
            Some("validate_evidence_package" | "export_evidence_package" | "compare_float32")
        ) {
            if definition["operationId"] == "compare_float32" {
                origin_trace_backend::float32::validate_request_bytes(&raw)?;
            } else {
                origin_trace_backend::evidence_package::parse_bytes(&raw)?;
            }
            request = request.header("content-type", "application/json").body(raw);
        } else {
            let parsed: Value = serde_json::from_slice(&raw)?;
            if !parsed.is_object() {
                return Err("Request body must be a JSON object".into());
            }
            request = request.json(&parsed);
        }
    } else if body.is_some() {
        return Err("Operation does not accept a body".into());
    }
    let mut response = request.send().await.map_err(failed)?;
    let status = response.status();
    let response_headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                value.to_str().unwrap_or("").to_owned(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    if status.as_u16() == 304 {
        return Ok(CompletedExchange {
            status: 304,
            headers: response_headers,
            bytes: Vec::new(),
            spooled: false,
            unreadable: false,
            too_large: false,
        });
    }
    let compare = definition["operationId"] == "compare_evidence_packages";
    if let Some(file) = spool.filter(|_| status.is_success() && !export_package && !compare) {
        let mut writer = std::io::BufWriter::new(&mut *file);
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            writer.write_all(&chunk)?;
        }
        writer.flush()?;
        drop(writer);
        file.seek(SeekFrom::Start(0))?;
        if !binary {
            serde_json::from_reader::<_, serde::de::IgnoredAny>(std::io::BufReader::new(
                &mut *file,
            ))?;
            file.seek(SeekFrom::Start(0))?;
        }
        return Ok(CompletedExchange {
            status: status.as_u16(),
            headers: response_headers,
            bytes: Vec::new(),
            spooled: true,
            unreadable: false,
            too_large: false,
        });
    }
    let mut bytes = Vec::new();
    // An exported package is validated whole before it is written, and a
    // comparison page is parsed whole, so both are read at any size.
    let response_limit = if (export_package || compare) && status.is_success() {
        usize::MAX
    } else {
        MEMORY_RESPONSE_BYTES
    };
    loop {
        let chunk = match response.chunk().await {
            Ok(chunk) => chunk,
            Err(error) if json_errors && !status.is_success() && !error.is_timeout() => {
                return Ok(CompletedExchange {
                    status: status.as_u16(),
                    headers: response_headers,
                    bytes: br#"{"error":"API error response could not be read"}"#.to_vec(),
                    spooled: false,
                    unreadable: true,
                    too_large: false,
                });
            }
            Err(error) => return Err(failed(error).into()),
        };
        let Some(chunk) = chunk else {
            break;
        };
        if bytes.len().saturating_add(chunk.len()) > response_limit {
            if json_errors && !status.is_success() {
                return Ok(CompletedExchange {
                    status: status.as_u16(),
                    headers: response_headers,
                    bytes: br#"{"error":"API response exceeds 64 MiB"}"#.to_vec(),
                    spooled: false,
                    unreadable: true,
                    too_large: false,
                });
            }
            if status.is_success() {
                return Ok(CompletedExchange {
                    status: status.as_u16(),
                    headers: response_headers,
                    bytes: TOO_LARGE.as_bytes().to_vec(),
                    spooled: false,
                    unreadable: true,
                    too_large: true,
                });
            }
            return Err("API response exceeds 64 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if status.is_success() && !binary {
        if export_package {
            let result = origin_trace_backend::evidence_package::validate_bytes(&bytes)?;
            if result["status"] != "valid" {
                return Err("The exported evidence package failed validation".into());
            }
        } else {
            let _: Value = serde_json::from_slice(&bytes)?;
        }
    }
    Ok(CompletedExchange {
        status: status.as_u16(),
        headers: response_headers,
        bytes,
        spooled: false,
        unreadable: false,
        too_large: false,
    })
}

/// The bytes of an error text that are shown. The longest one of the API lists
/// every event type.
const ERROR_BYTES: usize = 2048;

// This mode projects known fields only. A legacy or non-JSON response must
// never turn into a raw body/header dump or a prose-derived reason.
pub(super) fn bounded_http_error(spec: &Value, status: u16, bytes: &[u8]) -> Value {
    let value = serde_json::from_slice::<Value>(bytes).unwrap_or(Value::Null);
    let message = value["error"]
        .as_str()
        .unwrap_or("API returned an unrecognized error response");
    let mut end = message.len().min(ERROR_BYTES);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let mut result = json!({"http_status":status,"code":"unspecified","details":{},
        "error":&message[..end],"error_truncated":end < message.len()});
    if value["error"].is_string()
        && spec["components"]["schemas"]["ErrorCode"]["enum"]
            .as_array()
            .is_some_and(|codes| codes.contains(&value["code"]))
    {
        result["code"] = value["code"].clone();
        let schema =
            json!({"$ref":"#/components/schemas/ErrorDetails","components":spec["components"]});
        if jsonschema::validator_for(&schema)
            .is_ok_and(|validator| validator.is_valid(&value["details"]))
            && origin_trace_backend::action_guidance::valid_details(spec, &value["details"])
        {
            result["details"] = value["details"].clone();
        }
    }
    result
}
