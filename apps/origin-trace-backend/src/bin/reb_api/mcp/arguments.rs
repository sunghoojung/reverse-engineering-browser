//! The arguments of one call: a scalar read in either spelling, and, when the
//! arguments do not fit the tool's input schema, what each one accepts. No
//! message repeats a value the caller sent, which can be captured data.
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The largest integer every JSON reader keeps. A client that reads numbers as
/// floats has already rounded a larger one, so an ID that size has to be text.
const EXACT: u64 = (1 << 53) - 1;
/// Faults one refusal names.
const FAULTS: usize = 8;
/// Taken, but not listed: no answer gives a model an ETag to send back.
pub(super) const UNLISTED: &str = "If-None-Match";

/// `arguments` with each scalar in the type its schema lists, in a request body
/// too: `"10"` for an integer, `41` for an ID, `1` for a switch. A value the
/// type cannot hold without loss is left as it came, for the schema to refuse.
pub(super) fn accepted(schema: &Value, arguments: &Value) -> Value {
    let mut accepted = arguments.clone();
    read(schema, &mut accepted);
    accepted
}

fn read(schema: &Value, value: &mut Value) {
    let schema = form(schema, value).unwrap_or(schema);
    match value {
        // A document with a format of its own is judged as it came.
        Value::Object(_) if !schema["properties"]["format"]["const"].is_null() => {}
        Value::Object(fields) => {
            for (name, value) in fields {
                let field = &schema["properties"][name];
                read(
                    match field {
                        Value::Null => &schema["additionalProperties"],
                        field => field,
                    },
                    value,
                );
            }
        }
        Value::Array(items) => {
            for item in items {
                read(&schema["items"], item);
            }
        }
        scalar => {
            // A confirmation is given as itself or not at all.
            if !schema["const"].is_boolean()
                && let Some(read) = read_scalar(&kinds(schema), scalar)
            {
                *scalar = read;
            }
        }
    }
}

fn read_scalar(kinds: &[&str], value: &Value) -> Option<Value> {
    let listed = |kind| kinds.contains(&kind);
    let as_it_came = match value {
        Value::String(_) => listed("string"),
        Value::Bool(_) => listed("boolean"),
        Value::Number(number) => listed("number") || listed("integer") && !number.is_f64(),
        _ => true,
    };
    if as_it_came {
        return None;
    }
    kinds.iter().find_map(|kind| read_as(kind, value))
}

fn read_as(kind: &str, value: &Value) -> Option<Value> {
    match (kind, value) {
        ("integer", Value::String(text)) => {
            let number = text.parse::<i128>().ok()?;
            (number.to_string() == *text).then_some(())?;
            u64::try_from(number)
                .map(Value::from)
                .or_else(|_| i64::try_from(number).map(Value::from))
                .ok()
        }
        ("integer", Value::Number(number)) => whole(number).map(Value::from),
        ("number", Value::String(text)) if *text == *text.trim() => {
            serde_json::from_str(text).ok().map(Value::Number)
        }
        ("boolean", Value::String(text)) => match text.as_str() {
            "true" | "1" => Some(json!(true)),
            "false" | "0" => Some(json!(false)),
            _ => None,
        },
        ("boolean", Value::Number(number)) => match number.as_u64()? {
            0 => Some(json!(false)),
            1 => Some(json!(true)),
            _ => None,
        },
        ("string", Value::Number(number)) => {
            let number = number.as_i64().or_else(|| whole(number))?;
            (number.unsigned_abs() <= EXACT).then(|| json!(number.to_string()))
        }
        _ => None,
    }
}

/// A whole number a client wrote as a float, such as 10.0.
fn whole(number: &serde_json::Number) -> Option<i64> {
    let float = number.as_f64().filter(|_| number.is_f64())?;
    (float.fract() == 0.0 && float.abs() <= EXACT as f64).then_some(float as i64)
}

/// The JSON types a schema lists, those of its forms too.
pub(super) fn kinds(schema: &Value) -> Vec<&str> {
    let mut kinds = match &schema["type"] {
        Value::String(kind) => vec![kind.as_str()],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ if schema["enum"][0].is_string() => vec!["string"],
        _ => Vec::new(),
    };
    kinds.extend(forms(schema).flat_map(self::kinds));
    kinds
}

/// What keeps `arguments` from the schema, as sentences, or `None` when they
/// fit. An error means the schema itself is broken.
pub(super) fn refusal(schema: &Value, arguments: &Value) -> Result<Option<String>, String> {
    if fits(schema, arguments)? {
        return Ok(None);
    }
    let mut faults = Vec::new();
    find(schema, arguments, "", &mut faults)?;
    faults.truncate(FAULTS);
    Ok(Some(format!(
        "Tool arguments do not match the input schema. {}",
        faults.join(" ")
    )))
}

fn fits(schema: &Value, value: &Value) -> Result<bool, String> {
    Ok(super::schema_validator(schema)?.is_valid(value))
}

/// Walks to the places where `value` breaks `schema` and says there what is
/// accepted. `path` is empty for the arguments themselves.
fn find(schema: &Value, value: &Value, path: &str, faults: &mut Vec<String>) -> Result<(), String> {
    if faults.len() >= FAULTS || fits(schema, value)? {
        return Ok(());
    }
    let known = faults.len();
    if let Some(form) = form(schema, value) {
        find(form, value, path, faults)?;
    } else if let (Some(fields), Some(properties)) =
        (value.as_object(), schema["properties"].as_object())
    {
        find_fields(schema, properties, fields, path, faults)?;
        if faults.len() == known {
            faults.extend(clash(schema, value).map(|clash| format!("In {path}, {clash}.")));
        }
    } else if let (Some(items), true) = (value.as_array(), schema["items"].is_object()) {
        let validator = super::schema_validator(&schema["items"])?;
        for (index, item) in items.iter().enumerate() {
            if faults.len() < FAULTS && !validator.is_valid(item) {
                find(&schema["items"], item, &format!("{path}[{index}]"), faults)?;
            }
        }
    }
    if faults.len() == known && !path.is_empty() {
        faults.push(match value.as_u64() {
            Some(number) if number > EXACT && digits(schema) => format!(
                "{path} must be sent as text: a JSON number above {EXACT} can lose digits on its way here."
            ),
            _ => format!("{path} must be {}.", accepts(schema)),
        });
    }
    Ok(())
}

/// The names and values of one object: what is missing, what it does not know
/// and what does not fit.
fn find_fields(
    schema: &Value,
    properties: &Map<String, Value>,
    fields: &Map<String, Value>,
    path: &str,
    faults: &mut Vec<String>,
) -> Result<(), String> {
    let place = |name: &str| match path {
        "" => name.to_owned(),
        _ => format!("{path}.{name}"),
    };
    let mut in_body = BTreeSet::new();
    if path.is_empty() && !fields.contains_key("body") {
        names_in(properties.get("body").unwrap_or(&Value::Null), &mut in_body);
    }
    let stray = fields
        .keys()
        .filter(|name| !properties.contains_key(*name) && schema["additionalProperties"] == false)
        .collect::<Vec<_>>();
    // The fields of a body, sent beside each other without it.
    let flat = stray.iter().any(|name| in_body.contains(name.as_str()));
    if flat {
        faults.push("This tool takes its fields under body: {\"body\": {...}}.".to_owned());
    }
    for name in required(schema) {
        if !fields.contains_key(name) && !(flat && name == "body") {
            let takes = accepts(properties.get(name).unwrap_or(&Value::Null));
            faults.push(format!("Missing parameter: {}, {takes}.", place(name)));
        }
    }
    let names = if flat {
        in_body.into_iter().collect::<Vec<_>>()
    } else {
        properties
            .keys()
            .map(String::as_str)
            .filter(|name| *name != UNLISTED)
            .collect()
    };
    let mut lost = false;
    for name in stray {
        if flat && names.contains(&name.as_str()) {
            continue;
        }
        let near = nearest(name, &names);
        lost |= near.is_none();
        // A name is the caller's own mistake, never captured data, as long as
        // it reads as a name.
        let mut fault = if readable(name) {
            format!("Unknown argument: {}.", place(name))
        } else {
            "An argument has an unknown name.".to_owned()
        };
        if name == "body" && path.is_empty() {
            fault.push_str(" This tool takes its arguments directly, without a body.");
        } else if let Some(near) = near {
            fault.push_str(&format!(" Did you mean {}?", place(near)));
        }
        faults.push(fault);
    }
    if lost {
        let names = names.join(", ");
        faults.push(match (names.as_str(), path) {
            ("", _) => "It takes no arguments.".to_owned(),
            _ if flat => format!("The fields of body are: {names}."),
            (_, "") => format!("The arguments are: {names}."),
            _ => format!("The fields of {path} are: {names}."),
        });
    }
    for (name, value) in fields {
        if let Some(schema) = properties.get(name) {
            find(schema, value, &place(name), faults)?;
        }
    }
    Ok(())
}

/// Fields that do not go together, for an object whose fields fit one by one.
fn clash(schema: &Value, value: &Value) -> Option<String> {
    let excluded = required(&schema["not"]).collect::<Vec<_>>();
    if !excluded.is_empty() && excluded.iter().all(|name| !value[*name].is_null()) {
        return Some(format!("{} do not go together", excluded.join(" and ")));
    }
    let choices = forms(schema)
        .map(|form| required(form).collect::<Vec<_>>().join(" and "))
        .collect::<Vec<_>>();
    (!choices.is_empty() && choices.iter().all(|choice| !choice.is_empty())).then(|| {
        let count = if schema["oneOf"].is_array() {
            "exactly"
        } else {
            "at least"
        };
        format!("give {count} one of {}", choices.join(", "))
    })
}

fn required(schema: &Value) -> impl Iterator<Item = &str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// The form of a `oneOf` or `anyOf` the value stands for: the one whose fixed
/// fields, such as `action`, it has, or the only one of its JSON type.
fn form<'a>(schema: &'a Value, value: &Value) -> Option<&'a Value> {
    let fixed = |form: &&Value| {
        let mut fixed = form["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, field)| field["const"].is_string())
            .peekable();
        fixed.peek().is_some() && fixed.all(|(name, field)| value[name] == field["const"])
    };
    let object = |form: &&Value| {
        value.is_object()
            && form["properties"]["action"]["const"].is_null()
            && form["type"] == "object"
    };
    only(forms(schema).filter(fixed)).or_else(|| only(forms(schema).filter(object)))
}

fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn forms(schema: &Value) -> impl Iterator<Item = &Value> + Clone {
    ["oneOf", "anyOf"]
        .into_iter()
        .filter_map(|key| schema[key].as_array())
        .flatten()
}

/// The fields an object of this schema has in any of its forms.
fn names_in<'a>(schema: &'a Value, names: &mut BTreeSet<&'a str>) {
    let fields = schema["properties"].as_object();
    names.extend(fields.into_iter().flat_map(Map::keys).map(String::as_str));
    for form in forms(schema) {
        names_in(form, names);
    }
}

fn readable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

/// The known name a wrong one most likely stands for: the same letters in
/// another spelling, a longer or shorter form of it, or a few letters away.
pub(super) fn nearest<'a>(wrong: &str, names: &[&'a str]) -> Option<&'a str> {
    let plain = |name: &str| name.replace(['_', '-'], "").to_ascii_lowercase();
    let wrong = plain(wrong);
    let within = |name: &str| {
        wrong.len().min(name.len()) >= 4 && (name.contains(&wrong) || wrong.contains(name))
    };
    let names = || names.iter().copied();
    names()
        .filter(|name| within(&plain(name)))
        .min_by_key(|name| plain(name).len().abs_diff(wrong.len()))
        .or_else(|| {
            names()
                .map(|name| (strsim::levenshtein(&plain(name), &wrong), name))
                .filter(|(distance, name)| *distance <= 1.max(name.len() / 3))
                .min_by_key(|(distance, _)| *distance)
                .map(|(_, name)| name)
        })
}

/// Whether a string schema takes decimal digits only: its pattern is made of
/// digits and the signs that repeat and choose them.
pub(super) fn digits(schema: &Value) -> bool {
    schema["pattern"].as_str().is_some_and(|pattern| {
        let pattern = pattern.replace("(?:", "(");
        pattern.contains("0-9")
            && pattern
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b"^$()[]{}|?*+,-".contains(&byte))
    })
}

/// What a schema accepts, in words.
fn accepts(schema: &Value) -> String {
    let listed = |values: &[Value]| {
        values
            .iter()
            .map(|value| value.as_str().map_or(value.to_string(), str::to_owned))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if !schema["const"].is_null() {
        return listed(std::slice::from_ref(&schema["const"]));
    }
    if let Some(values) = schema["enum"].as_array() {
        return format!("one of {}", listed(values));
    }
    let mut forms = forms(schema).peekable();
    if forms.peek().is_some() {
        let actions = forms
            .clone()
            .map(|form| &form["properties"]["action"]["const"])
            .collect::<Vec<_>>();
        if actions.iter().all(|action| action.is_string()) {
            let actions = actions.into_iter().cloned().collect::<Vec<_>>();
            return format!("a JSON object whose action is one of {}", listed(&actions));
        }
        let mut accepted = Vec::new();
        for form in forms.map(accepts) {
            if !accepted.contains(&form) {
                accepted.push(form);
            }
        }
        return accepted.join(", or ");
    }
    match &schema["type"] {
        Value::String(kind) => accepts_kind(kind, schema),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .map(|kind| accepts_kind(kind, schema))
            .collect::<Vec<_>>()
            .join(", or "),
        _ => "what the input schema lists".to_owned(),
    }
}

fn accepts_kind(kind: &str, schema: &Value) -> String {
    let between = |what: &str, low: &str, high: &str, unit: &str| {
        let unit = if unit.is_empty() {
            String::new()
        } else {
            format!(" {unit}")
        };
        match (&schema[low], &schema[high]) {
            (Value::Null, Value::Null) => what.to_owned(),
            (low, Value::Null) => format!("{what} of at least {low}{unit}"),
            (Value::Null, high) => format!("{what} of at most {high}{unit}"),
            (low, high) => format!("{what} of {low} to {high}{unit}"),
        }
    };
    match kind {
        "integer" => between("an integer", "minimum", "maximum", ""),
        "number" => between("a number", "minimum", "maximum", ""),
        "boolean" => "true or false".to_owned(),
        "array" => between("a list", "minItems", "maxItems", "items"),
        "object" => "a JSON object".to_owned(),
        "null" => "null".to_owned(),
        _ if digits(schema) => {
            let zero = schema["pattern"]
                .as_str()
                .and_then(|pattern| regex::Regex::new(pattern).ok())
                .is_some_and(|pattern| pattern.is_match("0"));
            let low = if zero { 0 } else { 1 };
            format!("a whole number of {low} or more as text, such as \"12\"")
        }
        _ => match schema["pattern"].as_str() {
            Some(pattern) => match names_of(pattern) {
                Some(names) => format!("one or more of {}, separated by commas", names.join(", ")),
                None => format!("text that matches {pattern}"),
            },
            None => between("text", "minLength", "maxLength", "characters"),
        },
    }
}

/// The names of a pattern that takes a comma-separated list of them:
/// `^(a|b)(,(a|b))*$`.
pub(super) fn names_of(pattern: &str) -> Option<Vec<&str>> {
    let names = pattern.strip_prefix("^(")?.split_once(')')?.0;
    (pattern == format!("^({names})(,({names}))*$")).then(|| names.split('|').collect())
}
