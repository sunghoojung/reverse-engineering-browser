//! Pages of a tool result: page parameters lowered until the answer fits the
//! inline limit, each smaller page pinned to the document it continues, and
//! the arguments that read the next page.
use super::content::hidden_parameters;
use super::schema::client_schema;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Rounds of smaller pages before the answer is cut instead: every round at
/// least halves each page parameter, so one of 2^20 or less reaches 1 well
/// within it.
pub(super) const MAX_PAGE_ROUNDS: usize = 24;

/// One operation's `x-reb-mcp-page` extension.
#[derive(Clone, Copy)]
pub(super) struct Pages<'a> {
    pub(super) spec: &'a Value,
    pub(super) definition: &'a Value,
    pub(super) extension: &'a Value,
}

impl<'a> Pages<'a> {
    /// `None` for an operation that declares no page parameters.
    pub(super) fn of(spec: &'a Value, definition: &'a Value, extension: &str) -> Option<Self> {
        let extension = definition.get(extension)?;
        extension["parameters"].as_array()?;
        Some(Self {
            spec,
            definition,
            extension,
        })
    }

    fn parameters(self) -> impl Iterator<Item = &'a str> {
        self.extension["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    }

    /// Whether `name` chooses a page rather than what is read.
    fn moves(self, name: &str) -> bool {
        self.parameters().any(|parameter| parameter == name)
            || !self.extension["pin"][name].is_null()
            || self.dropped().any(|parameter| parameter == name)
            || self.extension["next"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|rule| !rule["cursor"][name].is_null() || !rule["set"][name].is_null())
    }

    fn declared(self, name: &str) -> &'a Value {
        self.definition["parameters"]
            .as_array()
            .and_then(|list| list.iter().find(|parameter| parameter["name"] == name))
            .map_or(&Value::Null, |parameter| &parameter["schema"])
    }

    /// The value of page parameter `name` in a request of `params`: the one
    /// sent, else the schema default.
    fn current(self, params: &BTreeMap<String, String>, name: &str) -> Option<u64> {
        params
            .get(name)
            .and_then(|value| value.parse().ok())
            .or_else(|| plain(&self.declared(name)["default"])?.parse().ok())
    }

    /// `value` as the parameter's schema types it, so arguments built from a
    /// result can be sent back unchanged.
    fn typed(self, name: &str, value: &Value) -> Value {
        let schema = super::resolve(self.spec, self.declared(name)).unwrap_or(&Value::Null);
        match (schema["type"].as_str(), value) {
            (Some("string"), Value::Number(number)) => json!(number.to_string()),
            (Some("integer"), Value::String(text)) => {
                text.parse::<u64>().map_or(value.clone(), Value::from)
            }
            _ => value.clone(),
        }
    }

    /// The same request with every page parameter lowered in proportion to how
    /// far the answer of `size` bytes passes `limit`, and at least halved, down
    /// to 1. `None` when every one is already 1: no smaller page exists.
    pub(super) fn shrunk(
        self,
        params: &BTreeMap<String, String>,
        size: usize,
        limit: usize,
    ) -> Option<BTreeMap<String, String>> {
        let mut shrunk = params.clone();
        let mut changed = false;
        for name in self.parameters() {
            let Some(current) = self.current(params, name).filter(|current| *current > 1) else {
                continue;
            };
            // Nine tenths of the exact share, as rows differ in size.
            let share = u128::from(current) * limit as u128 * 9 / (size.max(1) as u128 * 10);
            let lowered = u64::try_from(share).unwrap_or(u64::MAX).min(current / 2);
            shrunk.insert(name.to_owned(), lowered.max(1).to_string());
            changed = true;
        }
        changed.then_some(shrunk)
    }

    /// The query parameters this operation pins, each with the value of the
    /// result field it names, by name or JSON pointer. A page asked with them
    /// continues that document instead of asking for a new one: a browser
    /// snapshot paged again reads the stored walk rather than walking the page
    /// once per round. A field is pinned only when its value is valid against
    /// the parameter's schema.
    fn pinned(self, result: &Value) -> Vec<(String, String)> {
        self.extension["pin"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(parameter, field)| {
                let field = field.as_str()?;
                let value = if field.starts_with('/') {
                    result.pointer(field)?
                } else {
                    result.get(field)?
                };
                let value = self.typed(parameter, value);
                let declared =
                    self.definition["parameters"]
                        .as_array()?
                        .iter()
                        .find(|declared| {
                            declared["name"] == parameter.as_str() && declared["in"] == "query"
                        })?;
                let schema = client_schema(self.spec, &declared["schema"]).ok()?;
                let validator = jsonschema::validator_for(&schema).ok()?;
                if !validator.is_valid(&value) {
                    return None;
                }
                Some((parameter.clone(), plain(&value)?))
            })
            .collect()
    }

    /// Parameters only the first page needs: one that finds a page, such as a
    /// byte offset, which the pinned ones then replace, or a wait for the
    /// document that the pages after it continue.
    fn dropped(self) -> impl Iterator<Item = &'a str> {
        self.extension["drop"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    }

    pub(super) fn pin(self, result: &Value, params: &mut BTreeMap<String, String>) {
        for name in self.dropped() {
            params.remove(name);
        }
        params.extend(self.pinned(result));
    }

    /// What `mcp_page` says of an answer: the page parameters it was read
    /// with, the ones the call asked for when they were lowered, and the whole
    /// arguments of the next page, or null when this is the last one. The next
    /// page asks for as many rows as this call did, as one large row lowers
    /// only the page it is in.
    pub(super) fn describe(
        self,
        arguments: &Map<String, Value>,
        params: &BTreeMap<String, String>,
        result: &Value,
    ) -> Value {
        let mut limits = Map::new();
        let mut lowered = Map::new();
        for name in self.parameters() {
            let Some(used) = self.current(params, name) else {
                continue;
            };
            let asked = arguments
                .get(name)
                .or_else(|| self.definition["x-reb-mcp-defaults"].get(name))
                .and_then(|value| plain(value)?.parse().ok())
                .or_else(|| self.current(&BTreeMap::new(), name));
            if let Some(asked) = asked.filter(|asked: &u64| *asked > used) {
                lowered.insert(name.to_owned(), json!(asked));
            }
            limits.insert(name.to_owned(), json!(used));
        }
        let mut page = json!({"limits": limits});
        if !lowered.is_empty() {
            page["lowered_from"] = Value::Object(lowered);
        }
        page["next"] = self.next(arguments, result);
        page
    }

    /// What to say of a page of one row that alone passes what is read into
    /// memory: it is not in the answer, the command line writes it whole, and
    /// `mcp_page.next` goes on after it. `None` unless rows are counted by an
    /// `offset`.
    pub(super) fn past_row(
        self,
        arguments: &Map<String, Value>,
        params: &BTreeMap<String, String>,
    ) -> Option<Value> {
        self.declared("offset")["type"].as_str()?;
        let offset = self.current(params, "offset").unwrap_or(0);
        let mut page = self.describe(arguments, params, &Value::Null);
        let mut next = arguments.clone();
        next.insert("offset".to_owned(), json!(offset + 1));
        page["next"] = Value::Object(next);
        let name = self.definition["operationId"].as_str()?;
        Some(json!({
            "error": format!(
                "The row at offset {offset} alone is over the 64 MiB that one answer is read into memory with, so it is not here. reb-api call {name} with --output writes it whole. mcp_page.next goes on after it"
            ),
            "mcp_page": page,
        }))
    }

    /// The arguments that read this same page again: the call's own, with the
    /// page parameters it was lowered to and the document it is pinned to.
    pub(super) fn settled(
        self,
        arguments: &Map<String, Value>,
        params: &BTreeMap<String, String>,
        result: &Value,
    ) -> Map<String, Value> {
        let mut settled = self.continued(arguments, result);
        for name in self.parameters() {
            if let Some(used) = params.get(name) {
                settled.insert(name.to_owned(), self.typed(name, &json!(used)));
            }
        }
        settled
    }

    /// The call's arguments, pinned to the document `result` is a page of.
    fn continued(self, arguments: &Map<String, Value>, result: &Value) -> Map<String, Value> {
        let mut pinned = arguments.clone();
        for name in self.dropped() {
            pinned.remove(name);
        }
        for (name, value) in self.pinned(result) {
            let value = self.typed(&name, &json!(value));
            pinned.insert(name, value);
        }
        pinned
    }

    fn next(self, arguments: &Map<String, Value>, result: &Value) -> Value {
        let Some(cursors) = self.cursors(arguments, result) else {
            return Value::Null;
        };
        let mut next = self.continued(arguments, result);
        for (name, value) in cursors {
            if value.is_null() {
                next.remove(name);
            } else {
                next.insert(name.to_owned(), self.typed(name, value));
            }
        }
        Value::Object(next)
    }

    /// Whether `result` is of a form that pages: it has the cursor field of
    /// some rule, null on the last page. A lowered page of any other form would
    /// lose rows that nothing leads to.
    pub(super) fn continues(self, result: &Value) -> bool {
        let mut pointers = self.extension["next"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| rule["cursor"].as_object())
            .flat_map(Map::values)
            .flat_map(|pointers| match pointers {
                Value::Array(pointers) => pointers.iter().collect(),
                pointer => vec![pointer],
            })
            .filter_map(Value::as_str);
        pointers.any(|pointer| stands(result, pointer))
    }

    /// The parameters of the next page, from the first `next` rule that
    /// continues. `None` when no rule does: this is the last page.
    fn cursors(
        self,
        arguments: &Map<String, Value>,
        result: &'a Value,
    ) -> Option<Vec<(&'a str, &'a Value)>> {
        let asked = |rule: &Value| {
            rule["given"].as_object().is_none_or(|given| {
                given
                    .iter()
                    .all(|(name, wanted)| arguments.contains_key(name) == (*wanted == true))
            })
        };
        self.extension["next"]
            .as_array()?
            .iter()
            .filter(|rule| asked(rule))
            .find_map(|rule| rule_cursors(rule, result))
    }
}

/// What one `next` rule changes for the page after `result`. `None` when the
/// rule is about another form of answer (`when`), its `more` flags are all
/// false, or every cursor field is null. In an answer of several lists a
/// finished one takes its `end` field, the list's total, so that the pages
/// after it do not repeat its rows.
fn rule_cursors<'a>(rule: &'a Value, result: &'a Value) -> Option<Vec<(&'a str, &'a Value)>> {
    let field = |pointer: &Value| found(result, pointer.as_str()?);
    let applies = rule["when"].as_object().is_none_or(|when| {
        when.iter()
            .all(|(pointer, expected)| result.pointer(pointer) == Some(expected))
    });
    let more = rule["more"].as_array().is_none_or(|more| {
        more.iter()
            .any(|pointer| field(pointer) == Some(&Value::Bool(true)))
    });
    if !applies || !more {
        return None;
    }
    let mut cursors = Vec::new();
    let mut continues = false;
    for (name, pointers) in rule["cursor"].as_object()? {
        let value = match pointers {
            Value::Array(pointers) => pointers.iter().find_map(field),
            pointer => field(pointer),
        };
        continues |= value.is_some();
        if let Some(value) = value.or_else(|| field(&rule["end"][name])) {
            cursors.push((name.as_str(), value));
        }
    }
    let set = rule["set"].as_object().into_iter().flatten();
    cursors.extend(set.map(|(name, value)| (name.as_str(), value)));
    continues.then_some(cursors)
}

/// Whether a result has the field of a cursor, which is null, or below a null,
/// where the list has ended.
fn stands(result: &Value, pointer: &str) -> bool {
    let mut place = result;
    for step in pointer.split('/').skip(1) {
        if place.is_null() {
            return true;
        }
        let below = if step == "*" {
            place.get(0)
        } else {
            place.get(step)
        };
        let Some(below) = below else { return false };
        place = below;
    }
    true
}

/// The value at a JSON pointer whose `*` step stands for the first row that
/// has one.
fn found<'a>(value: &'a Value, pointer: &str) -> Option<&'a Value> {
    match pointer.split_once("/*") {
        None => value.pointer(pointer).filter(|value| !value.is_null()),
        Some((rows, rest)) => value
            .pointer(rows)?
            .as_array()?
            .iter()
            .find_map(|row| found(row, rest)),
    }
}

fn plain(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// What makes the answer smaller: the filters and page parameters the call left
/// out. A paged answer that is still cut has its page parameters at 1.
pub(super) fn narrowing(
    spec: &Value,
    definition: &Value,
    pages: Option<Pages<'_>>,
    arguments: &Map<String, Value>,
    params: &BTreeMap<String, String>,
) -> String {
    let mut text = String::new();
    let lowest = |name: &str| pages.is_some_and(|pages| pages.current(params, name) == Some(1));
    let names = pages
        .into_iter()
        .flat_map(Pages::parameters)
        .filter(|name| lowest(name))
        .collect::<Vec<_>>();
    if !names.is_empty() {
        let names = names.join(", ");
        text.push_str(&format!(
            " One row is this large, so {names} cannot be lower."
        ));
    }
    let hidden = hidden_parameters(spec, definition["operationId"].as_str().unwrap_or(""));
    let sizes = |name: &str| {
        pages.is_some_and(|pages| pages.parameters().any(|size| size == name)) && !lowest(name)
    };
    let filters = definition["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|parameter| parameter["in"] == "query" && parameter["required"] != true)
        .filter_map(|parameter| parameter["name"].as_str())
        .filter(|name| !arguments.contains_key(*name) && !hidden.contains(name))
        .filter(|name| definition["x-reb-mcp-defaults"].get(*name).is_none())
        .filter(|name| sizes(name) || !pages.is_some_and(|pages| pages.moves(name)))
        .collect::<Vec<_>>();
    if !filters.is_empty() {
        text.push_str(&format!(" To read less, set {}.", filters.join(", ")));
    }
    text
}
