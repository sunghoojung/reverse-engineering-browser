//! Script analysis routes: source facts and their rows, formatted source
//! windows, and deobfuscation.

use super::{App, Query};
use crate::{
    error::{Error, Result},
    event_query, evidence, lone_surrogates, source_facts, source_format,
};
use serde_json::{Value, json};
use std::sync::Arc;

impl App {
    pub(super) async fn source_facts_route(&self, q: Query) -> Result<Value> {
        // Never infer identity from a URL, live script, or selected UI row.
        if q.0.keys().any(|key| !FACTS_KEYS.contains(&key.as_str())) {
            return Err(Error::bad(
                "Source facts require session_id and artifact_id with an optional region",
            ));
        }
        let (report, cached, identity, lone) = self.facts_report(&q).await?;
        let mut summary = report.summary(identity, cached);
        lone_surrogates::annotate(&mut summary, lone);
        Ok(summary)
    }
    pub(super) async fn source_fact_rows_route(&self, q: Query) -> Result<Value> {
        let keys = [
            "table",
            "offset",
            "limit",
            "binding_id",
            "kind",
            "name",
            "candidates_of",
        ];
        if q.0
            .keys()
            .any(|key| !FACTS_KEYS.contains(&key.as_str()) && !keys.contains(&key.as_str()))
        {
            return Err(Error::bad(
                "Source fact rows take the source facts parameters with table, offset, limit and one optional filter",
            ));
        }
        let table = source_facts::TABLES
            .iter()
            .position(|(name, _)| Some(*name) == q.one("table").ok().flatten())
            .ok_or_else(|| {
                Error::bad(
                    "table must be scopes, bindings, callables, regions, operations or frontiers",
                )
            })?;
        let optional = |key: &str| -> Result<Option<usize>> {
            q.one(key)?
                .map(|_| q.number(key, None, 32, false).map(|n| n as usize))
                .transpose()
        };
        let page = source_facts::Page {
            table,
            offset: q.number("offset", Some("0"), 32, false)? as usize,
            limit: q.limit(100, source_facts::PAGE_ROWS)?,
            binding: optional("binding_id")?,
            kind: match q.one("kind")? {
                Some(kind) if !source_facts::OPERATION_KINDS.contains(&kind) => {
                    return Err(event_query::no_such("kind", source_facts::OPERATION_KINDS));
                }
                kind => kind.map(str::to_owned),
            },
            name: q
                .one("name")?
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            candidates_of: optional("candidates_of")?,
        };
        let operations = table
            == source_facts::TABLES
                .iter()
                .position(|t| t.0 == "operations")
                .unwrap();
        let bindings = table
            == source_facts::TABLES
                .iter()
                .position(|t| t.0 == "bindings")
                .unwrap();
        if (page.binding.is_some() || page.kind.is_some()) && !operations
            || (page.name.is_some() || page.candidates_of.is_some()) && !bindings
        {
            return Err(Error::bad(
                "binding_id and kind filter operations; name and candidates_of filter bindings",
            ));
        }
        let (report, _, identity, lone) = self.facts_report(&q).await?;
        let mut rows = report.page(identity, &page)?;
        lone_surrogates::annotate(&mut rows, lone);
        Ok(rows)
    }
    pub(super) async fn source_format_route(&self, q: Query) -> Result<Value> {
        q.only(
            &["session_id", "artifact_id"],
            &["start_line", "line_count", "language"],
        )?;
        q.number("session_id", None, 64, false)?;
        q.number("artifact_id", None, 64, false)?;
        let language = match q.one("language")? {
            None => None,
            Some(value) => Some(
                source_format::Language::parse(value)
                    .ok_or_else(|| Error::bad("language must be javascript or json"))?,
            ),
        };
        let window = match (q.one("start_line")?, q.one("line_count")?) {
            (None, None) => None,
            (Some(_), Some(_)) => {
                let start_line = q.number("start_line", None, 64, true)?;
                let line_count = q.number("line_count", None, 64, true)?;
                if line_count > source_format::MAX_WINDOW_LINES {
                    return Err(Error::bad("line_count exceeds the formatted window limit"));
                }
                Some(source_format::Window {
                    start_line,
                    line_count,
                })
            }
            _ => {
                return Err(Error::bad(
                    "A formatted window requires start_line and line_count",
                ));
            }
        };
        let session = q.required("session_id")?.to_owned();
        let id = q.required("artifact_id")?.to_owned();
        let root = self.options.artifacts.clone();
        let (source, identity, language, lone) = self
            .blocking(move || source_format::load(&root, &session, &id, language))
            .await?;
        let mut result = self
            .source_format
            .format(source, identity, language, window)
            .await?;
        lone_surrogates::annotate(&mut result, lone);
        Ok(result)
    }
    pub(super) async fn deobfuscation_route(&self, q: Query) -> Result<Value> {
        let artifact = q.required("artifact_id")?;
        let mode = q.one("mode")?.unwrap_or("analysis");
        if !["analysis", "derived"].contains(&mode) {
            return Err(Error::bad("Deobfuscation mode is invalid"));
        }
        let assumption = q.one("assume_intrinsics")?.unwrap_or("0");
        if !["0", "1"].contains(&assumption) {
            return Err(Error::bad("Intrinsic assumption must be 0 or 1"));
        }
        let record = self.find_artifact(artifact).await?;
        if record["kind"] != "javascript" {
            return Err(Error::bad("Artifact is not JavaScript"));
        }
        let root = self.options.artifacts.clone();
        let bytes = self
            .blocking(move || evidence::read(&root, &record))
            .await?;
        // The analysis reads the text with U+FFFD for each lone surrogate, which
        // keeps every offset; the result says so.
        let (source, lone) = lone_surrogates::text(&bytes)
            .map(|(text, lone)| (text.into_owned(), lone))
            .ok_or_else(|| Error::bad("Artifact is not valid UTF-8 JavaScript"))?;
        let mut result = self
            .deobfuscator
            .analyze(&source, assumption == "1", mode == "derived")
            .await?;
        lone_surrogates::annotate(&mut result, lone);
        // Version 1 keeps the field; live scripts left with CDP.
        result["script_id"] = Value::Null;
        result["artifact_id"] = json!(artifact);
        result["mode"] = json!(mode);
        result["source_truncated"] = json!(false);
        Ok(result)
    }
    /// The admitted facts report a source facts query names, from the cache
    /// when these exact bytes and region were analyzed before.
    async fn facts_report(
        &self,
        q: &Query,
    ) -> Result<(Arc<source_facts::Report>, bool, Value, u64)> {
        q.number("session_id", None, 64, false)?;
        q.number("artifact_id", None, 64, false)?;
        // A region narrows analysis of the same verified bytes. Half a range
        // is a caller mistake, not a default to invent. Offsets admit the
        // contract's full unsigned 64-bit form; one past the artifact is
        // refused by the byte-range check before analysis.
        let offset = |key| {
            q.number(key, None, 64, false)
                .map(|value| usize::try_from(value).unwrap_or(usize::MAX))
        };
        let region = match (q.one("region_start_byte")?, q.one("region_end_byte")?) {
            (None, None) => None,
            (Some(_), Some(_)) => Some((offset("region_start_byte")?, offset("region_end_byte")?)),
            _ => {
                return Err(Error::bad(
                    "A source facts region requires region_start_byte and region_end_byte",
                ));
            }
        };
        let session = q.required("session_id")?.to_owned();
        let id = q.required("artifact_id")?.to_owned();
        let root = self.options.artifacts.clone();
        // Every page re-reads and verifies the artifact; only the analysis of
        // bytes with this SHA-256 is reused.
        let (source, identity, lone) = self
            .blocking(move || source_facts::load(&root, &session, &id))
            .await?;
        let sha256 = identity["sha256"].as_str().unwrap_or_default().to_owned();
        let (report, cached) = self
            .source_facts
            .report(&self.deobfuscator, source, &sha256, region)
            .await?;
        Ok((report, cached, identity, lone))
    }
}

/// The parameters that name a source facts report.
const FACTS_KEYS: [&str; 4] = [
    "session_id",
    "artifact_id",
    "region_start_byte",
    "region_end_byte",
];
