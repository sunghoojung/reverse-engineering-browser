//! The whole stores of a session as one trace reads them, by identity
//! through their indexes.
use super::{Event, Indexes, RECORD_BYTES, duplicate_event, edge, event, indexing, number, tail};
use crate::{
    error::Result,
    index_db::{self, SqlResult},
    origin_trace::{self, Reference},
};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use std::{fs::File, path::Path, time::Instant};

impl Indexes {
    /// The whole stores as one trace reads them, once both indexes are caught
    /// up. A trace over a partial index could end at a predecessor it has not
    /// reached yet, so a store still being indexed past `deadline` is refused
    /// with how far it got rather than traced.
    pub fn trace<'a>(
        &'a mut self,
        artifacts: &'a Path,
        deadline: Instant,
    ) -> Result<StoredEvidence<'a>> {
        let mut opened = Vec::new();
        for index in [&mut self.events, &mut self.edges] {
            let Some((mut file, position)) = index.refresh(deadline)? else {
                opened.push(None);
                continue;
            };
            if !position.caught_up(RECORD_BYTES as u64) {
                return Err(indexing(&position));
            }
            if let Some(error) = index.damage()? {
                return Err(error);
            }
            let tail = tail(&mut file, &position)?;
            opened.push(Some((file, tail)));
        }
        let mut opened = opened.into_iter();
        let (events, event_tail) = opened.next().flatten().unzip();
        let (edges, edge_tail) = opened.next().flatten().unzip();
        let mut evidence = StoredEvidence {
            indexes: self,
            events,
            edges,
            artifacts,
            event_tail: None,
            marker_tail: None,
            edge_tail: None,
        };
        match event_tail.flatten().map(|line| event(&line)).transpose()? {
            Some(Event::Record(reference, record)) => {
                if evidence.indexed_event(&reference)?.is_some() {
                    return Err(duplicate_event());
                }
                evidence.event_tail = Some((reference, record));
            }
            Some(Event::Gap { drop, .. }) => evidence.marker_tail = drop?,
            None => {}
        }
        evidence.edge_tail = edge_tail.flatten().map(|line| edge(&line)).transpose()?;
        Ok(evidence)
    }
}

/// The whole stores of a session, read by identity through their indexes.
pub struct StoredEvidence<'a> {
    indexes: &'a mut Indexes,
    events: Option<File>,
    edges: Option<File>,
    artifacts: &'a Path,
    /// The stores' unterminated last records, which the indexes have not folded.
    event_tail: Option<(Reference, Value)>,
    marker_tail: Option<(String, u32)>,
    edge_tail: Option<(Reference, Value)>,
}

impl StoredEvidence<'_> {
    fn indexed_event(&mut self, reference: &Reference) -> Result<Option<Value>> {
        let Some(file) = self.events.as_mut() else {
            return Ok(None);
        };
        // Folding refuses a second record with one identity, so there is at most one.
        Ok(self
            .indexes
            .events
            .records(
                file,
                "SELECT start, end FROM events WHERE session = ?1 AND process = ?2 AND sequence = ?3",
                params![number(&reference.0), i64::from(reference.1), number(&reference.2)],
            )?
            .pop())
    }

    fn tail_event(&self, keep: impl Fn(&Reference, &Value) -> bool) -> Option<Value> {
        self.event_tail
            .as_ref()
            .filter(|(reference, event)| keep(reference, event))
            .map(|(_, event)| event.clone())
    }
}

impl origin_trace::Evidence for StoredEvidence<'_> {
    fn request_events(&mut self, request_id: &str) -> Result<Vec<Value>> {
        let mut events = match (self.events.as_mut(), request_id.parse::<u64>()) {
            // `request != 0` lets SQLite use the partial index, which a bound
            // parameter alone never implies.
            (Some(file), Ok(request @ 1..)) => self.indexes.events.records(
                file,
                "SELECT start, end FROM events WHERE request = ?1 AND request != 0 ORDER BY start",
                [index_db::key(request)],
            )?,
            _ => Vec::new(),
        };
        events.extend(self.tail_event(|_, event| event["request_id"] == request_id));
        Ok(events)
    }
    fn event(&mut self, reference: &Reference) -> Result<Option<Value>> {
        Ok(match self.indexed_event(reference)? {
            Some(event) => Some(event),
            None => self.tail_event(|tail, _| tail == reference),
        })
    }
    fn missing_edge_store(&self) -> Option<String> {
        self.edges
            .is_none()
            .then(|| self.indexes.edges.index.source_name())
    }
    fn edges_from(&mut self, reference: &Reference) -> Result<Vec<Value>> {
        let mut edges = match self.edges.as_mut() {
            Some(file) => self.indexes.edges.records(
                file,
                "SELECT start, end FROM edges WHERE session = ?1 AND process = ?2 AND sequence = ?3 ORDER BY start",
                params![number(&reference.0), i64::from(reference.1), number(&reference.2)],
            )?,
            None => Vec::new(),
        };
        edges.extend(
            self.edge_tail
                .as_ref()
                .filter(|(source, _)| source == reference)
                .map(|(_, edge)| edge.clone()),
        );
        Ok(edges)
    }
    fn settles(&mut self, session: &str, process: u32) -> Result<Vec<Value>> {
        let mut settles = match self.events.as_mut() {
            Some(file) => self.indexes.events.records(
                file,
                "SELECT start, end FROM events WHERE session = ?1 AND process = ?2 AND kind = 1 ORDER BY start",
                params![number(session), i64::from(process)],
            )?,
            None => Vec::new(),
        };
        settles.extend(self.tail_event(|(s, p, _), event| {
            s == session && *p == process && event["type"] == "js_invocation_settle"
        }));
        Ok(settles)
    }
    fn drop_markers(&mut self, session: &str, process: u32) -> Result<u64> {
        let indexed: Option<i64> = match self.events {
            Some(_) => self
                .indexes
                .events
                .index
                .sidecar()
                .connection()
                .query_row(
                    "SELECT count FROM markers WHERE session = ?1 AND process = ?2",
                    params![number(session), i64::from(process)],
                    |row| row.get(0),
                )
                .optional()
                .sql()?,
            None => None,
        };
        let tail = self
            .marker_tail
            .as_ref()
            .is_some_and(|(s, p)| s == session && *p == process);
        Ok(indexed.unwrap_or(0) as u64 + u64::from(tail))
    }
    fn artifact(&mut self, id: &str) -> Result<Option<Value>> {
        match crate::evidence::find_artifact(self.artifacts, id) {
            Ok(artifact) => Ok(Some(artifact)),
            Err(error) if error.status == 404 => Ok(None),
            Err(error) => Err(error),
        }
    }
}
