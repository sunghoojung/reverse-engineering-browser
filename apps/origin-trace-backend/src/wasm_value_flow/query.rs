//! Route queries: the value-flow and call-sites query strings, read into
//! requests with every key, page and limit checked.
use super::{
    DEFAULT_END_LIMIT, DEFAULT_JOIN_LIMIT, DEFAULT_NODE_LIMIT, DEFAULT_SITE_LIMIT, Direction,
    Options, QUERY_KEYS, SITES_QUERY_KEYS, Seed,
};
use crate::{
    error::{Error, Result},
    wasm_def_use::NodeKind,
};
use std::collections::HashMap;

/// One page of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Page {
    pub offset: usize,
    pub limit: usize,
}

impl Page {
    pub(super) fn of<T: Copy>(self, items: &[T]) -> (&[T], Option<usize>) {
        let start = self.offset.min(items.len());
        let end = start.saturating_add(self.limit).min(items.len());
        (&items[start..end], (end < items.len()).then_some(end))
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub artifact_id: Option<String>,
    pub function: u32,
    pub seed: Seed,
    pub options: Options,
    pub nodes: Page,
    pub sources: Page,
    pub source_kind: Option<String>,
    pub sinks: Page,
    pub sink_kind: Option<String>,
    pub joins: Page,
}

#[derive(Clone, Debug)]
pub struct SitesRequest {
    pub artifact_id: Option<String>,
    pub function: u32,
    pub page: Page,
}

fn integer<T: std::str::FromStr>(name: &str, text: &str) -> Result<T> {
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err(Error::bad(format!(
            "{name} is a canonical unsigned integer"
        )));
    }
    text.parse()
        .map_err(|_| Error::bad(format!("{name} is out of range")))
}

fn flag(values: &HashMap<String, String>, name: &str, default: bool) -> Result<bool> {
    match values.get(name).map(String::as_str) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(Error::bad(format!("{name} is true or false"))),
    }
}

fn page(values: &HashMap<String, String>, prefix: &str, default: usize) -> Result<Page> {
    let offset = values
        .get(&format!("{prefix}_offset"))
        .map(|text| integer::<usize>(&format!("{prefix}_offset"), text))
        .transpose()?
        .unwrap_or(0);
    let limit = values
        .get(&format!("{prefix}_limit"))
        .map(|text| integer::<usize>(&format!("{prefix}_limit"), text))
        .transpose()?
        .unwrap_or(default);
    if limit == 0 {
        return Err(Error::bad(format!("{prefix}_limit is at least 1")));
    }
    Ok(Page { offset, limit })
}

fn kind_filter(values: &HashMap<String, String>, name: &str) -> Result<Option<String>> {
    let Some(kind) = values.get(name) else {
        return Ok(None);
    };
    if !KINDS.iter().any(|known| known.name() == kind) {
        return Err(Error::bad(format!("{name} is not a node kind")));
    }
    Ok(Some(kind.clone()))
}

const KINDS: [NodeKind; 27] = [
    NodeKind::Param,
    NodeKind::LocalInit,
    NodeKind::Phi,
    NodeKind::ExceptionValue,
    NodeKind::Unknown,
    NodeKind::Const,
    NodeKind::LocalGet,
    NodeKind::LocalSet,
    NodeKind::LocalTee,
    NodeKind::GlobalGet,
    NodeKind::GlobalSet,
    NodeKind::Load,
    NodeKind::Store,
    NodeKind::Atomic,
    NodeKind::Memory,
    NodeKind::Table,
    NodeKind::Call,
    NodeKind::ImportCall,
    NodeKind::CallIndirect,
    NodeKind::CallRef,
    NodeKind::Select,
    NodeKind::Operation,
    NodeKind::Branch,
    NodeKind::Return,
    NodeKind::Throw,
    NodeKind::Drop,
    NodeKind::MemoryCell,
];

fn parse_pairs(raw: &str, keys: &[&str], what: &str) -> Result<HashMap<String, String>> {
    let mut values: HashMap<String, String> = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        if !keys.contains(&key.as_ref()) {
            return Err(Error::bad(format!(
                "{what} takes {}; {key} is not one of them",
                keys.join(", ")
            )));
        }
        if values.insert(key.to_string(), value.to_string()).is_some() {
            return Err(Error::bad(format!("{key} is given more than once")));
        }
    }
    Ok(values)
}

/// Parses the route's query. Unknown or repeated parameters are refused so a
/// misspelled seed never widens into a different slice.
pub fn parse_query(raw: &str) -> Result<Request> {
    let values = parse_pairs(raw, &QUERY_KEYS, "WASM value flow")?;
    let function = integer::<u32>(
        "function",
        values
            .get("function")
            .ok_or_else(|| Error::bad("function is required"))?,
    )?;
    let seed = match (values.get("offset"), values.get("local")) {
        (Some(offset), None) => Seed::Instruction {
            offset: integer("offset", offset)?,
            operand: values
                .get("operand")
                .map(|operand| integer("operand", operand))
                .transpose()?,
        },
        (None, Some(local)) => {
            if values.contains_key("operand") {
                return Err(Error::bad("operand applies only to an offset seed"));
            }
            Seed::Local(integer("local", local)?)
        }
        _ => return Err(Error::bad("Give exactly one of offset or local")),
    };
    let direction = match values.get("direction").map(String::as_str) {
        None | Some("both") => Direction::Both,
        Some("backward") => Direction::Backward,
        Some("forward") => Direction::Forward,
        Some(_) => return Err(Error::bad("direction is backward, forward or both")),
    };
    Ok(Request {
        artifact_id: values.get("artifact_id").cloned(),
        function,
        seed,
        options: Options {
            direction,
            control: flag(&values, "control", false)?,
            interprocedural: flag(&values, "interprocedural", true)?,
        },
        nodes: page(&values, "node", DEFAULT_NODE_LIMIT)?,
        sources: page(&values, "source", DEFAULT_END_LIMIT)?,
        source_kind: kind_filter(&values, "source_kind")?,
        sinks: page(&values, "sink", DEFAULT_END_LIMIT)?,
        sink_kind: kind_filter(&values, "sink_kind")?,
        joins: page(&values, "join", DEFAULT_JOIN_LIMIT)?,
    })
}

/// Parses the call sites route's query.
pub fn parse_sites_query(raw: &str) -> Result<SitesRequest> {
    let values = parse_pairs(raw, &SITES_QUERY_KEYS, "WASM call sites")?;
    let function = integer::<u32>(
        "function",
        values
            .get("function")
            .ok_or_else(|| Error::bad("function is required"))?,
    )?;
    let offset = values
        .get("offset")
        .map(|text| integer::<usize>("offset", text))
        .transpose()?
        .unwrap_or(0);
    let limit = values
        .get("limit")
        .map(|text| integer::<usize>("limit", text))
        .transpose()?
        .unwrap_or(DEFAULT_SITE_LIMIT);
    if limit == 0 {
        return Err(Error::bad("limit is at least 1"));
    }
    Ok(SitesRequest {
        artifact_id: values.get("artifact_id").cloned(),
        function,
        page: Page { offset, limit },
    })
}
