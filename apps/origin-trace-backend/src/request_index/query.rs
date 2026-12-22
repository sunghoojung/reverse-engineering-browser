//! One parsed request list query: its page, sort, tab scope, search tokens
//! and filters, and the keys a page and an export take.
use super::{DEFAULT_PAGE, MAX_LOCATE, MAX_NAMED, MAX_PAGE, MAX_TEXT, TYPES, js_space};
use crate::{
    app::Query,
    error::{Error, Result},
};
use serde_json::json;

pub(super) const QUERY_KEYS: [&str; 18] = [
    "limit",
    "offset",
    "through",
    "since",
    "sort",
    "order",
    "q",
    "tab_id",
    "domain",
    "type",
    "named",
    "locate",
    "failed",
    "invert",
    "hide_internal",
    "third_party",
    "from_ns",
    "to_ns",
];
const SORTS: [&str; 10] = [
    "capture",
    "name",
    "status",
    "type",
    "method",
    "time",
    "size",
    "initiator",
    "start",
    "protocol",
];
const FILTER_KEYS: [&str; 5] = [
    "domain",
    "method",
    "status-code",
    "larger-than",
    "mime-type",
];

/// A `tab_id` filter: a tab (0 selects rows with no owner) or an extension.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum TabScope {
    Tab(u64),
    Extension(String),
}

pub struct RequestQuery {
    pub(super) limit: usize,
    pub(super) offset: usize,
    pub(super) through: Option<usize>,
    pub(super) since: Option<usize>,
    pub(super) sort: &'static str,
    pub(super) descending: bool,
    pub(super) needle: String,
    pub(super) tab: Option<TabScope>,
    pub(super) domain: Option<String>,
    pub(super) kind: Option<&'static str>,
    pub(super) named: Vec<(String, u32, String)>,
    pub(super) locate: Vec<String>,
    pub(super) filter: Filter,
    pub(super) failed: bool,
    pub(super) invert: bool,
    pub(super) hide_internal: bool,
    pub(super) third_party: bool,
    pub(super) from: u64,
    pub(super) to: u64,
    /// An export's exact rows by ID, in their order, in place of a selection.
    pub(super) rows: Vec<String>,
    pub(super) raw: String,
}
/// The `q` grammar Traffic search uses; port of `trafficParseFilter`.
#[derive(Default)]
pub(super) struct Filter {
    pub(super) text: String,
    pub(super) exclude: Vec<String>,
    pub(super) tokens: Vec<Token>,
}
pub(super) struct Token {
    pub(super) key: &'static str,
    pub(super) value: String,
    pub(super) negated: bool,
    pub(super) bytes: u64,
}
impl Filter {
    fn parse(needle: &str) -> Self {
        let mut filter = Self::default();
        let mut free = Vec::new();
        for word in needle.split(js_space).filter(|word| !word.is_empty()) {
            let negated = word.len() > 1 && word.starts_with('-');
            let body = if negated { &word[1..] } else { word };
            let token = body.split_once(':').and_then(|(key, value)| {
                let key = FILTER_KEYS.iter().copied().find(|known| *known == key)?;
                filter_bytes(key, value).map(|bytes| Token {
                    key,
                    value: value.into(),
                    negated,
                    bytes,
                })
            });
            match token {
                Some(token) => filter.tokens.push(token),
                None if negated => filter.exclude.push(body.into()),
                None => free.push(word),
            }
        }
        filter.text = free.join(" ");
        filter
    }
    pub(super) fn active(&self) -> bool {
        !self.text.is_empty() || !self.exclude.is_empty() || !self.tokens.is_empty()
    }
}
/// Validates a token value; `larger-than` yields its byte count.
fn filter_bytes(key: &str, value: &str) -> Option<u64> {
    if value.is_empty() {
        return None;
    }
    match key {
        "status-code" => {
            (value.len() <= 3 && value.bytes().all(|b| b.is_ascii_digit())).then_some(0)
        }
        "larger-than" => {
            let (digits, unit) = match value.as_bytes()[value.len() - 1] {
                b'k' => (&value[..value.len() - 1], 1024),
                b'm' => (&value[..value.len() - 1], 1024 * 1024),
                _ => (value, 1),
            };
            (!digits.is_empty() && digits.len() <= 9 && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| digits.parse::<u64>().unwrap() * unit)
        }
        "method" => value.chars().all(token_char).then_some(0),
        _ => Some(0),
    }
}
pub(super) fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(c)
}
/// `*` matches any run of characters; port of `trafficGlob`.
pub(super) fn glob(pattern: &str, text: &str) -> bool {
    let parts = pattern.split('*').collect::<Vec<_>>();
    if parts.len() == 1 {
        return pattern == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) {
        return false;
    }
    let mut at = first.len();
    for part in &parts[1..parts.len() - 1] {
        match text[at..].find(part) {
            Some(found) => at += found + part.len(),
            None => return false,
        }
    }
    text.len() >= at + last.len() && text.ends_with(last)
}
/// The keys an export takes: a whole selection in list order, never a page.
pub(super) const EXPORT_KEYS: [&str; 14] = [
    "through",
    "sort",
    "order",
    "q",
    "tab_id",
    "domain",
    "type",
    "named",
    "failed",
    "invert",
    "hide_internal",
    "third_party",
    "from_ns",
    "to_ns",
];
impl RequestQuery {
    pub fn parse(q: &Query, raw: &str) -> Result<Self> {
        // `wait_ms` delays the read and selects nothing; the route reads it.
        q.only(&QUERY_KEYS, &["wait_ms"])?;
        Self::read(q, raw)
    }
    /// The selection of an export, which also takes `extra` keys of its own,
    /// or with `rows` the exact rows it names, in that order.
    pub fn parse_export(q: &Query, raw: &str, extra: &[&str]) -> Result<Self> {
        let mut keys = extra.to_vec();
        keys.push("rows");
        q.only(&EXPORT_KEYS, &keys)?;
        let mut query = Self::read(q, raw)?;
        if let Some(list) = q.one("rows")? {
            if EXPORT_KEYS
                .iter()
                .any(|key| q.one(key).is_ok_and(|value| value.is_some()))
            {
                return Err(Error::bad(
                    "rows names the exact rows to export; pass no selection parameter with it",
                ));
            }
            query.rows = list.split(',').map(str::to_owned).collect();
            if query
                .rows
                .iter()
                .any(|id| id.is_empty() || id.len() > MAX_TEXT)
            {
                return Err(Error::bad("rows lists request row IDs separated by commas"));
            }
        }
        Ok(query)
    }
    fn read(q: &Query, raw: &str) -> Result<Self> {
        let count = |key: &str| -> Result<Option<usize>> {
            q.one(key)?
                .map(|_| q.number(key, None, 64, false).map(|n| n as usize))
                .transpose()
        };
        let text = |key: &str| -> Result<Option<String>> {
            match q.one(key)? {
                Some(value) if value.chars().count() > MAX_TEXT => Err(Error::bad(format!(
                    "{key} is longer than {MAX_TEXT} characters"
                ))),
                value => Ok(value.map(str::to_owned)),
            }
        };
        let sort =
            match q.one("sort")? {
                None => "capture",
                Some(value) => SORTS.iter().copied().find(|s| *s == value).ok_or_else(|| {
                    Error::bad(format!("sort must be one of {}", SORTS.join(", ")))
                })?,
            };
        let descending = match q.one("order")? {
            None | Some("asc") => false,
            Some("desc") => true,
            Some(_) => return Err(Error::bad("order must be asc or desc")),
        };
        let tab = match q.one("tab_id")? {
            None => None,
            Some("unattributed") => Some(TabScope::Tab(0)),
            Some(value) if value.starts_with("extension:") => {
                let id = &value["extension:".len()..];
                if id.len() != 32 || !id.bytes().all(|byte| (b'a'..=b'p').contains(&byte)) {
                    return Err(Error::bad(
                        "tab_id extension: must name a 32-letter extension id",
                    ));
                }
                Some(TabScope::Extension(id.to_owned()))
            }
            Some(_) => Some(TabScope::Tab(q.number("tab_id", None, 32, true)?)),
        };
        let kind = match q.one("type")? {
            None => None,
            Some(value) => Some(
                TYPES
                    .iter()
                    .find(|(id, _)| *id == value)
                    .map(|t| t.0)
                    .ok_or_else(|| {
                        Error::bad("type must be a Traffic resource type such as xhr, doc or wasm")
                    })?,
            ),
        };
        let bound = |key: &str| -> Result<Option<u64>> {
            q.one(key)?
                .map(|_| q.number(key, None, 64, false))
                .transpose()
        };
        let (from, to) = (bound("from_ns")?, bound("to_ns")?);
        if from.zip(to).is_some_and(|(from, to)| from > to) {
            return Err(Error::bad("from_ns must not exceed to_ns"));
        }
        let needle = text("q")?.unwrap_or_default().trim().to_lowercase();
        let mut named = Vec::new();
        if let Some(list) = q.one("named")? {
            for item in list.split(',') {
                let parts = item.split(':').collect::<Vec<_>>();
                let valid = |text: &str, bits| {
                    crate::validation::canonical(&json!(text), bits, true, "named").is_ok()
                };
                if named.len() == MAX_NAMED
                    || parts.len() != 3
                    || !valid(parts[0], 64)
                    || !valid(parts[1], 32)
                    || !valid(parts[2], 64)
                {
                    return Err(Error::bad(format!(
                        "named lists 1 to {MAX_NAMED} session:process:sequence root events"
                    )));
                }
                named.push((parts[0].into(), parts[1].parse().unwrap(), parts[2].into()));
            }
        }
        Ok(Self {
            limit: q.limit(DEFAULT_PAGE, MAX_PAGE)?,
            offset: count("offset")?.unwrap_or(0),
            through: count("through")?,
            since: count("since")?,
            sort,
            descending,
            filter: Filter::parse(&needle),
            needle,
            failed: q.flag("failed")?,
            invert: q.flag("invert")?,
            hide_internal: q.flag("hide_internal")?,
            third_party: q.flag("third_party")?,
            from: from.unwrap_or(0),
            to: to.unwrap_or(u64::MAX),
            tab,
            domain: text("domain")?,
            kind,
            named,
            locate: match text("locate")? {
                None => Vec::new(),
                Some(list) => {
                    let ids = list.split(',').map(str::to_owned).collect::<Vec<_>>();
                    if ids.len() > MAX_LOCATE || ids.iter().any(String::is_empty) {
                        return Err(Error::bad(format!(
                            "locate lists 1 to {MAX_LOCATE} request IDs"
                        )));
                    }
                    ids
                }
            },
            rows: Vec::new(),
            raw: raw.into(),
        })
    }
    pub(super) fn order_key(&self, through: usize) -> String {
        format!(
            "{}:{}:{}:{:?}:{:?}:{:?}:{:?}:{:?}:{through}",
            self.sort,
            self.descending,
            self.needle,
            self.tab,
            self.domain,
            self.kind,
            self.named,
            (
                self.failed,
                self.invert,
                self.hide_internal,
                self.third_party,
                self.from,
                self.to
            )
        )
    }
}
