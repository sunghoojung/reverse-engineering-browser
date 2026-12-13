//! Resolving a name or a position in a retained artifact to exactly one
//! site: the worker's answer, its validation, and the resolution document.
use super::{
    BOM, CANDIDATE_LIMIT, CONTEXT_CHARS, Saved, URL_BYTES, label, parse_sites_file, script_text,
    site, store::derived_label,
};
use crate::error::{Error, Result};
use reb_js_lexer::invocation_site::{self, Index, Query};
use serde_json::{Value, json};

/// A request to name one function in one retained artifact.
#[derive(Clone, Debug)]
pub enum Target {
    Name(String),
    /// A UTF-8 byte offset in the artifact bytes, BOM included.
    Offset(usize),
}

impl Target {
    /// Reads `name` or `byte_offset`, exactly one of them.
    pub fn from_fields(name: Option<&Value>, offset: Option<&Value>) -> Result<Self> {
        match (name, offset) {
            (Some(name), None) => {
                let name = name.as_str().unwrap_or_default();
                let valid = !name.is_empty()
                    && name.len() <= 256
                    && name.split('.').count() <= 8
                    && name.split('.').all(identifier);
                if !valid {
                    return Err(Error::bad(
                        "name must be 1 to 8 dot-separated JavaScript identifiers, such as window.hsw",
                    ));
                }
                Ok(Self::Name(name.to_owned()))
            }
            (None, Some(offset)) => offset
                .as_u64()
                // A site names its offset in 32 bits, as the browser's record does.
                .filter(|n| *n < u64::from(u32::MAX))
                .and_then(|n| usize::try_from(n).ok())
                .map(Self::Offset)
                .ok_or_else(|| {
                    Error::bad("byte_offset must be a UTF-8 byte offset in the artifact")
                }),
            _ => Err(Error::bad(
                "Name the function by exactly one of name and byte_offset",
            )),
        }
    }
    fn query(&self) -> Value {
        match self {
            Self::Name(name) => json!({"name": name}),
            Self::Offset(offset) => json!({"byte_offset": offset}),
        }
    }
}

fn identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|first| first == '$' || first == '_' || first.is_alphabetic())
        && chars.all(|c| c == '$' || c == '_' || c.is_alphanumeric())
}

/// The BOM-free script text the worker indexes.
pub fn indexed_text(raw: &[u8]) -> Result<&str> {
    script_text(raw)
        .map(|(text, _)| text)
        .ok_or_else(|| Error::bad("Artifact is not valid UTF-8 JavaScript"))
}

/// The answer to `target` from the index of the artifact's script text, in
/// the worker's `reb-invocation-site-worker-v1` shape, with offsets in the
/// BOM-free text. `index` is the worker's refusal when it could not index
/// the text. The answer is checked by [`validate_worker`] like any reply.
pub fn answer(
    raw: &[u8],
    target: &Target,
    index: &std::result::Result<Index, String>,
) -> Result<Value> {
    let (text, bom) =
        script_text(raw).ok_or_else(|| Error::bad("Artifact is not valid UTF-8 JavaScript"))?;
    if let Target::Offset(offset) = target
        && (*offset < bom || *offset >= raw.len() || !text.is_char_boundary(offset - bom))
    {
        return Err(Error::bad(
            "byte_offset must name a character of the script text in this artifact",
        ));
    }
    let response = match index {
        Err(message) => invocation_site::invalid(message, text.len()),
        Ok(index) => match target {
            Target::Name(name) => {
                let name = invocation_site::parse_name(name).ok_or_else(|| {
                    Error::bad("name must be 1 to 8 dot-separated JavaScript identifiers")
                })?;
                index.answer(Query::Name(&name))
            }
            Target::Offset(offset) => index.answer(Query::Offset((offset - bom) as u32)),
        },
    };
    Ok(serde_json::to_value(response)?)
}

fn invalid_worker() -> Error {
    Error::new(
        502,
        "The JavaScript analysis worker returned an invalid invocation site response",
    )
}

/// Checks the worker's reply against the text it was given, so no offset it
/// reports is trusted before it names a character of this artifact.
pub fn validate_worker(raw: &[u8], target: &Target, response: &Value) -> Result<()> {
    let (text, _) = script_text(raw).ok_or_else(invalid_worker)?;
    if response["schema"] != "reb-invocation-site-worker-v1"
        || response["source_bytes"].as_u64() != Some(text.len() as u64)
        || !response["ok"].is_boolean()
    {
        return Err(invalid_worker());
    }
    if response["ok"] == false {
        return response["error"]
            .as_str()
            .filter(|message| message.len() <= 200)
            .map(drop)
            .ok_or_else(invalid_worker);
    }
    let offset = |value: &Value| {
        value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= text.len() && text.is_char_boundary(*n))
    };
    let candidate = |value: &Value| -> bool {
        let start = offset(&value["start"]);
        let end = offset(&value["end"]);
        let anchor_ok = match &value["anchor_byte"] {
            Value::Null => true,
            anchor => offset(anchor).is_some_and(|n| text.as_bytes().get(n) == Some(&b'(')),
        };
        matches!((start, end), (Some(s), Some(e)) if s < e)
            && anchor_ok
            && value["kind"].as_str().is_some_and(|k| {
                [
                    "function",
                    "arrow",
                    "method",
                    "getter",
                    "setter",
                    "generator",
                    "constructor",
                ]
                .contains(&k)
            })
            && (value["binding"].is_null()
                || value["binding"].as_str().is_some_and(|b| b.len() <= 512))
            && (value["unsupported"].is_null()
                || value["unsupported"]
                    .as_str()
                    .is_some_and(|u| refusal(u).is_some()))
    };
    let list = |key: &str, count: &str| {
        response[key].as_array().is_some_and(|items| {
            items.len() <= CANDIDATE_LIMIT
                && items.iter().all(candidate)
                && response[count]
                    .as_u64()
                    .is_some_and(|n| items.len() == (n as usize).min(CANDIDATE_LIMIT))
        })
    };
    let valid = match target {
        Target::Name(_) => list("matches", "match_count") && list("related", "related_count"),
        Target::Offset(_) => match (&response["selected"], response["reason"].as_str()) {
            (Value::Null, Some("no_function" | "class_initializer")) => true,
            (selected, None) => candidate(selected),
            _ => false,
        },
    };
    valid.then_some(()).ok_or_else(invalid_worker)
}

fn refusal(code: &str) -> Option<&'static str> {
    Some(match code {
        "arrow_bare_parameter" => {
            "An arrow function with a bare parameter starts at that parameter, not at a `(`, so it cannot be tracked from here. Author its site by hand (protocol/native-js-invocation-v1.md)."
        }
        "async_arrow" => {
            "An async arrow function starts at `async`, not at a `(`, so it cannot be tracked from here. Author its site by hand (protocol/native-js-invocation-v1.md)."
        }
        "generator" => {
            "Generators and async generators are never armed; the capture would only report an unsupported function."
        }
        "class_constructor" => {
            "Class constructors are never armed; the capture would only report an unsupported function."
        }
        "no_parameter_list" => "This function has no `(` parameter list to anchor its site at.",
        _ => return None,
    })
}

/// One-based line and column of each sorted byte offset in the artifact text
/// as Sources shows it: strict UTF-8 with the BOM kept, lines split at LF,
/// columns in UTF-16 code units. One pass over the text.
pub(super) fn positions(text: &str, offsets: &[usize]) -> Vec<(usize, usize)> {
    let mut result = Vec::with_capacity(offsets.len());
    let (mut at, mut line, mut column) = (0usize, 1usize, 1usize);
    for &offset in offsets {
        for c in text[at..offset].chars() {
            if c == '\n' {
                line += 1;
                column = 1;
            } else {
                column += c.len_utf16();
            }
        }
        at = offset;
        result.push((line, column));
    }
    result
}

/// A short single line around `at`, as inert display text.
pub(super) fn context(text: &str, at: usize) -> String {
    let clean = |c: char| if c.is_control() { ' ' } else { c };
    let before = text[..at]
        .chars()
        .rev()
        .take_while(|c| *c != '\n')
        .take(CONTEXT_CHARS + 1)
        .collect::<Vec<_>>();
    let after = text[at..]
        .chars()
        .take_while(|c| *c != '\n')
        .take(CONTEXT_CHARS + 1)
        .collect::<Vec<_>>();
    let mut line = String::new();
    if before.len() > CONTEXT_CHARS {
        line.push('…');
    }
    line.extend(before.iter().take(CONTEXT_CHARS).rev().map(|c| clean(*c)));
    line.extend(after.iter().take(CONTEXT_CHARS).map(|c| clean(*c)));
    if after.len() > CONTEXT_CHARS {
        line.push('…');
    }
    line
}

fn candidates(raw: &[u8], items: &[&Value]) -> Vec<Value> {
    let text = std::str::from_utf8(raw).expect("validated UTF-8");
    let bom = if raw.starts_with(BOM) { BOM.len() } else { 0 };
    let at = |item: &Value| {
        bom + item["anchor_byte"]
            .as_u64()
            .or_else(|| item["start"].as_u64())
            .unwrap() as usize
    };
    let mut order = (0..items.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| at(items[*index]));
    let sorted = order
        .iter()
        .map(|index| at(items[*index]))
        .collect::<Vec<_>>();
    let located = positions(text, &sorted);
    let mut result = vec![Value::Null; items.len()];
    for (rank, index) in order.into_iter().enumerate() {
        let item = items[index];
        let unsupported = item["unsupported"].as_str();
        result[index] = json!({
            "byte_offset": item["anchor_byte"].as_u64().map(|n| n as usize + bom),
            "start_byte": item["start"].as_u64().unwrap() as usize + bom,
            "line": located[rank].0,
            "column": located[rank].1,
            "kind": item["kind"],
            "binding": item["binding"],
            "context": context(text, sorted[rank]),
            "supported": unsupported.is_none(),
            "refusal": unsupported.and_then(refusal),
        });
    }
    result
}

/// The resolution document for a validated worker reply: exactly one site,
/// or a refusal with its reason and the bounded candidate list. Never a guess.
pub fn resolution(
    raw: &[u8],
    artifact: &Value,
    target: &Target,
    response: &Value,
    requested_label: Option<&str>,
    saved: &[Saved],
    applies: &str,
) -> Result<Value> {
    let mut document = json!({
        "format": "reb-js-invocation-site-resolution-v1",
        "status": "refused",
        "reason": Value::Null,
        "message": "",
        "query": target.query(),
        "artifact": crate::evidence::public_artifact(artifact),
        "function": Value::Null,
        "candidates": [],
        "candidate_relation": Value::Null,
        "candidate_count": 0,
        "candidates_truncated": false,
        "site": Value::Null,
        "label": Value::Null,
        "saved": false,
        "next_capture": applies,
    });
    let refuse = |document: &mut Value, reason: &str, message: String| {
        document["reason"] = json!(reason);
        document["message"] = json!(message);
    };
    if response["ok"] == false {
        refuse(
            &mut document,
            "source_unavailable",
            format!(
                "This JavaScript could not be analyzed: {}. Nothing was guessed.",
                response["error"].as_str().unwrap_or("unknown failure")
            ),
        );
        return Ok(document);
    }
    let chosen = match target {
        Target::Name(name) => {
            let matches = response["matches"].as_array().unwrap();
            let count = response["match_count"].as_u64().unwrap();
            if count == 1 {
                Some((matches[0].clone(), name.clone()))
            } else {
                let (items, total, relation, message) = if count == 0 {
                    let related = response["related"].as_array().unwrap();
                    let total = response["related_count"].as_u64().unwrap();
                    (
                        related,
                        total,
                        "same_final_name",
                        format!(
                            "No function definition in this artifact binds {name}; text in strings and comments never matches.{}",
                            if total > 0 {
                                " Definitions bound to a name with the same final segment are listed; choose one by its position."
                            } else {
                                ""
                            }
                        ),
                    )
                } else {
                    (
                        matches,
                        count,
                        "matches",
                        format!(
                            "{count} function definitions bind {name}. Choose one by its position; nothing was guessed."
                        ),
                    )
                };
                let listed = items.iter().collect::<Vec<_>>();
                document["candidates"] = json!(candidates(raw, &listed));
                document["candidate_relation"] = json!(relation);
                document["candidate_count"] = json!(total);
                document["candidates_truncated"] = json!(total as usize > listed.len());
                refuse(
                    &mut document,
                    if count == 0 { "no_match" } else { "ambiguous" },
                    message,
                );
                None
            }
        }
        Target::Offset(_) => match response["reason"].as_str() {
            Some("class_initializer") => {
                refuse(
                    &mut document,
                    "class_initializer",
                    "This position is in a class field initializer or static block, which V8 compiles as a synthesized function that is never armed.".into(),
                );
                None
            }
            Some(_) => {
                refuse(
                    &mut document,
                    "no_function",
                    "No function encloses this position; top-level script code is never armed."
                        .into(),
                );
                None
            }
            None => {
                let selected = response["selected"].clone();
                let label = selected["binding"].as_str().map(str::to_owned);
                Some((selected, label.unwrap_or_default()))
            }
        },
    };
    let Some((chosen, name)) = chosen else {
        return Ok(document);
    };
    let function = candidates(raw, &[&chosen]).remove(0);
    document["function"] = function.clone();
    if let Some(reason) = function["refusal"].as_str() {
        refuse(&mut document, "unsupported_function", reason.to_owned());
        return Ok(document);
    }
    let anchor = function["byte_offset"].as_u64().unwrap() as usize;
    let artifact_id = artifact["artifact_id"].as_str().unwrap_or_default();
    let site = site(raw, artifact_id, anchor).map_err(|_| invalid_worker())?;
    let label = match requested_label {
        Some(value) => label(value)?,
        None if !name.is_empty() => derived_label(&name),
        None => format!(
            "Function at line {}, column {}",
            function["line"], function["column"]
        ),
    };
    document["status"] = json!("resolved");
    document["message"] = json!(format!(
        "Resolved to the function at line {}, column {}. {applies}",
        function["line"], function["column"]
    ));
    document["saved"] = json!(saved.iter().any(|prior| prior.site.same_function(&site)));
    document["site"] = site.value();
    document["label"] = json!(label);
    Ok(document)
}

/// The saved entry for a resolved document.
pub fn saved_from(document: &Value, artifact: &Value) -> Option<Saved> {
    let site = parse_sites_file(&format!(
        r#"{{"sites":[{}],"version":1}}"#,
        serde_json::to_string(&document["site"]).ok()?
    ))?
    .remove(0);
    Some(Saved {
        site,
        label: document["label"].as_str()?.to_owned(),
        source_url: artifact["url"]
            .as_str()
            .filter(|url| !url.is_empty() && url.len() <= URL_BYTES)
            .map(str::to_owned),
        session_id: artifact["session_id"].as_str().map(str::to_owned),
    })
}
