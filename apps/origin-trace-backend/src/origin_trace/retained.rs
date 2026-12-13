//! Evidence slices for tests and shared cases, validated whole.
use super::{
    Evidence, Reference, RequestBodies, check_selectors, drop_marker, reference, trace,
    validate_edge,
};
use crate::error::{Error, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

/// Slices of evidence for tests and shared cases, validated whole: a duplicate
/// identity, a malformed gap or a malformed edge anywhere refuses.
#[cfg(test)]
pub struct Retained<'a> {
    by_reference: BTreeMap<Reference, &'a Value>,
    by_source: BTreeMap<Reference, Vec<&'a Value>>,
    markers: BTreeMap<(String, u32), u64>,
    artifacts: &'a [Value],
}
#[cfg(test)]
impl<'a> Retained<'a> {
    pub fn new(events: &'a [Value], edges: &'a [Value], artifacts: &'a [Value]) -> Result<Self> {
        let mut by_reference = BTreeMap::new();
        let mut markers = BTreeMap::<(String, u32), u64>::new();
        for event in events {
            let key = reference(event)?;
            // Queue-loss metadata deliberately shares the last retained event's
            // reference. It must never replace that event or satisfy an edge.
            if event["type"] == "gap" {
                if let Some((session, process, _)) = drop_marker(event)? {
                    *markers.entry((session, process)).or_default() += 1;
                }
            } else if by_reference.insert(key, event).is_some() {
                return Err(Error::bad(
                    "Origin trace input contains a duplicate event reference",
                ));
            }
        }
        let mut by_source: BTreeMap<Reference, Vec<&Value>> = BTreeMap::new();
        for edge in edges {
            by_source
                .entry(validate_edge(edge)?)
                .or_default()
                .push(edge);
        }
        Ok(Self {
            by_reference,
            by_source,
            markers,
            artifacts,
        })
    }
}
#[cfg(test)]
impl Evidence for Retained<'_> {
    fn request_events(&mut self, request_id: &str) -> Result<Vec<Value>> {
        Ok(self
            .by_reference
            .values()
            .filter(|event| event["request_id"] == request_id)
            .map(|event| (*event).clone())
            .collect())
    }
    fn event(&mut self, reference: &Reference) -> Result<Option<Value>> {
        Ok(self
            .by_reference
            .get(reference)
            .map(|event| (*event).clone()))
    }
    fn edges_from(&mut self, reference: &Reference) -> Result<Vec<Value>> {
        Ok(self
            .by_source
            .get(reference)
            .map(|edges| edges.iter().map(|edge| (*edge).clone()).collect())
            .unwrap_or_default())
    }
    fn settles(&mut self, session: &str, process: u32) -> Result<Vec<Value>> {
        Ok(self
            .by_reference
            .iter()
            .filter(|((s, p, _), event)| {
                s == session && *p == process && event["type"] == "js_invocation_settle"
            })
            .map(|(_, event)| (*event).clone())
            .collect())
    }
    fn drop_markers(&mut self, session: &str, process: u32) -> Result<u64> {
        Ok(self
            .markers
            .get(&(session.to_owned(), process))
            .copied()
            .unwrap_or(0))
    }
    fn artifact(&mut self, id: &str) -> Result<Option<Value>> {
        Ok(self
            .artifacts
            .iter()
            .find(|a| a["artifact_id"] == id)
            .cloned())
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_with_bodies(
    events: &[Value],
    edges: &[Value],
    artifacts: &[Value],
    bodies: &RequestBodies,
    request_id: &str,
    session_id: Option<&str>,
    root_process: Option<u32>,
    root_sequence: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Value> {
    check_selectors(request_id, session_id, root_process, root_sequence)?;
    let mut retained = Retained::new(events, edges, artifacts)?;
    trace(
        &mut retained,
        bodies,
        request_id,
        session_id,
        root_process,
        root_sequence,
        cancelled,
    )
}
