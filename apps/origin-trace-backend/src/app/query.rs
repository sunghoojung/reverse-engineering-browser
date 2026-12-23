//! Query string parsing and the checks every GET route applies to it.

use crate::{
    error::{Error, Result},
    list_page::{DEFAULT_ROWS, ListPage},
    request_headers, validation,
};
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) struct Query(pub(super) BTreeMap<String, Vec<String>>);
impl Query {
    pub(crate) fn new(raw: &str) -> Self {
        let mut values = BTreeMap::<String, Vec<String>>::new();
        for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
            values
                .entry(key.into_owned())
                .or_default()
                .push(value.into_owned());
        }
        Self(values)
    }
    pub(crate) fn one(&self, key: &str) -> Result<Option<&str>> {
        match self.0.get(key) {
            None => Ok(None),
            Some(values) if values.len() == 1 => Ok(Some(&values[0])),
            _ => Err(Error::bad(format!("Specify {key} only once"))),
        }
    }
    pub(super) fn required(&self, key: &str) -> Result<&str> {
        self.one(key)?
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::bad(format!("{key} is required")))
    }
    pub(crate) fn number(
        &self,
        key: &str,
        default: Option<&str>,
        bits: u32,
        nonzero: bool,
    ) -> Result<u64> {
        validation::canonical(
            &json!(
                self.one(key)?
                    .or(default)
                    .ok_or_else(|| Error::bad(format!("{key} is required")))?
            ),
            bits,
            nonzero,
            key,
        )
    }
    /// A 0 or 1 switch, off when absent.
    pub(crate) fn flag(&self, key: &str) -> Result<bool> {
        match self.one(key)? {
            None | Some("0") => Ok(false),
            Some("1") => Ok(true),
            Some(_) => Err(Error::bad(format!("{key} must be 0 or 1"))),
        }
    }
    /// The credential mode a header, cookie or text read asked for.
    pub(super) fn credentials(&self) -> Result<request_headers::Credentials> {
        Ok(if self.flag("credential_values")? {
            request_headers::Credentials::Returned
        } else {
            request_headers::Credentials::Withheld
        })
    }
    /// Rejects any key outside the listed ones.
    pub(crate) fn only(&self, keys: &[&str], extra: &[&str]) -> Result<()> {
        match self
            .0
            .keys()
            .find(|key| !keys.contains(&key.as_str()) && !extra.contains(&key.as_str()))
        {
            Some(key) => Err(Error::bad(format!(
                "Unknown query parameter {key}. Accepted: {}",
                keys.iter()
                    .chain(extra)
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
            None => Ok(()),
        }
    }
    /// The page `offset` and `limit` ask for of an answer that is whole
    /// without either.
    pub(crate) fn page(&self) -> Result<Option<ListPage>> {
        if !self.any(&["offset", "limit"]) {
            return Ok(None);
        }
        Ok(Some(ListPage {
            offset: self.number("offset", Some("0"), 32, false)? as usize,
            limit: self.number("limit", Some(&DEFAULT_ROWS.to_string()), 32, true)? as usize,
        }))
    }
    pub(super) fn any(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| self.0.contains_key(*key))
    }
    pub(crate) fn limit(&self, default: usize, max: usize) -> Result<usize> {
        self.one("limit")?.map_or(Ok(default), |s| {
            s.parse::<i64>()
                .map(|n| n.clamp(1, max as i64) as usize)
                .map_err(|_| Error::bad("Limit is invalid"))
        })
    }
}
