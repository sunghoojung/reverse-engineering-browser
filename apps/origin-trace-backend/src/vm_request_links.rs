//! Exact native request -> captured response artifact evidence. Never URL/time joins.
use crate::vm::identity::{Identity, Place, id, identity, place, reference};
use serde_json::{Value, json};
use std::collections::HashMap;

/// (session, process, request) of one request.
type RequestKey = (u64, u32, u64);

/// What a link reads of one record.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Record {
    kind: Kind,
    /// None when the record's own identifiers do not name its scope.
    scope: Option<Scope>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Capture,
    Response,
    Start,
    /// A capture that is not an artifact record. It competes with one for its
    /// artifact and links nothing.
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scope {
    place: Place,
    request: u64,
    parent: u64,
    /// The browser context's two halves.
    context: Option<(u64, u64)>,
}

fn record(event: &Value) -> Option<Record> {
    let kind = match (event["category"].as_str(), event["type"].as_str()) {
        (Some("artifact"), Some("artifact_captured")) => Kind::Capture,
        (_, Some("artifact_captured")) => Kind::Other,
        (Some("network"), Some("response_started")) => Kind::Response,
        (Some("network"), Some("request_started")) => Kind::Start,
        _ => return None,
    };
    let scope = || {
        matches!(event["protocol_version"].as_u64(), Some(2 | 3)).then_some(())?;
        id(&event["artifact_id"])?;
        Some(Scope {
            place: place(event)?,
            request: id(&event["request_id"])?,
            parent: id(&event["parent_event_id"])?,
            context: id(&event["browser_context_id_high"])
                .zip(id(&event["browser_context_id_low"])),
        })
    };
    Some(Record {
        kind,
        scope: scope(),
    })
}

/// The captures, responses and request starts of the store, as many bytes
/// each as their identifiers take.
#[derive(Default)]
pub(crate) struct Index {
    events: HashMap<Identity, Option<Record>>,
    captures: HashMap<(u64, u64), Only>,
    starts: HashMap<RequestKey, Only>,
}
/// The one record that can be meant, none when several can.
type Only = Option<Identity>;
fn candidate<K: Eq + std::hash::Hash>(known: &mut HashMap<K, Only>, key: K, identity: Identity) {
    let only = known.entry(key).or_insert(Some(identity));
    if *only != Some(identity) {
        *only = None;
    }
}
impl Index {
    #[cfg(test)]
    pub fn new<'a>(events: impl Iterator<Item = &'a Value>) -> Self {
        let mut index = Self::default();
        for event in events {
            index.add(event);
        }
        index
    }
    pub fn add(&mut self, event: &Value) {
        let Some((identity, record)) = identity(event).zip(record(event)) else {
            return;
        };
        // Retain contradiction tombstones: dropping a conflicting record
        // must not make a surviving candidate look like a unique match.
        self.events
            .entry(identity)
            .and_modify(|known| {
                if *known != Some(record) {
                    *known = None;
                }
            })
            .or_insert(Some(record));
        match record.kind {
            Kind::Capture | Kind::Other => {
                if let Some(artifact) = id(&event["artifact_id"]) {
                    candidate(&mut self.captures, (identity.0, artifact), identity);
                }
            }
            Kind::Start => {
                if let Some(request) = id(&event["request_id"]).filter(|id| *id != 0) {
                    let key = (identity.0, identity.1, request);
                    candidate(&mut self.starts, key, identity);
                }
            }
            Kind::Response => (),
        }
    }
    pub fn links(&self, artifact: &Value) -> Vec<Value> {
        self.link(artifact).into_iter().collect()
    }
    /// The scope of the record `identity` names, when it is one of `kind`.
    fn scope(&self, identity: Identity, kind: Kind) -> Option<Scope> {
        (*self.events.get(&identity)?)
            .filter(|record| record.kind == kind)?
            .scope
    }
    fn link(&self, artifact: &Value) -> Option<Value> {
        if artifact["capture_origin"] != "network_response"
            || artifact["execution_context_id"] != "0"
        {
            return None;
        }
        let creator = id(&artifact["creator_event_id"]).filter(|id| *id != 0)?;
        let own = place(artifact)?;
        let capture_event = (*self.captures.get(&(own.0, id(&artifact["artifact_id"])?))?)?;
        let capture = self.scope(capture_event, Kind::Capture)?;
        let response_event = (capture_event.0, capture_event.1, creator);
        let response = self.scope(response_event, Kind::Response)?;
        // Zero context fields are not document proof. The explicit producer
        // parent sequence, scoped to its process/session, identifies this body.
        if capture.parent != creator
            || capture.request == 0
            || capture.request != response.request
            || capture.place != own
            || response.place != own
        {
            return None;
        }
        response.context.filter(|context| *context != (0, 0))?;
        let request = response.request;
        let key = (response_event.0, response_event.1, request);
        let root_event = (*self.starts.get(&key)?)?;
        let root = self.scope(root_event, Kind::Start)?;
        if root.place != response.place
            || root.context != response.context
            || !(root_event.2 < response_event.2 && response_event.2 < capture_event.2)
        {
            return None;
        }
        Some(
            json!({"request_id":request.to_string(),"root_event":reference(root_event),
            "response_event":reference(response_event),"capture_event":reference(capture_event),
            "relation":"captured-response-body"}),
        )
    }
}
/// The document restricted to results with an exact link to the request
/// root. Unselected results are never copied.
/// `head` is the document; any results it has are replaced by the matching
/// ones of `results`.
pub(crate) fn select(
    head: &Value,
    results: Vec<Value>,
    request: &str,
    session: &str,
    process: u64,
    sequence: &str,
) -> Value {
    let root = json!({"session_id":session,"process_id":process,"sequence_number":sequence});
    let mut selected = serde_json::Map::new();
    for (key, value) in head.as_object().unwrap() {
        if key != "results" {
            selected.insert(key.clone(), value.clone());
        }
    }
    let results = results
        .into_iter()
        .filter(|result| {
            result["exact_request_links"]
                .as_array()
                .is_some_and(|links| {
                    links
                        .iter()
                        .any(|link| link["request_id"] == request && link["root_event"] == root)
                })
        })
        .collect::<Vec<_>>();
    let mut document = Value::Object(selected);
    document["selection"] = json!({"kind":"request","request_id":request,"root_event":root,
        "edge_semantics":"exact-captured-response-body"});
    // One linked constituent cannot establish an exact mixed-artifact relation.
    document["mixed_findings"] = json!([]);
    document["summary"] = json!({"analyzed_artifacts":results.len(),
        "candidate_count":results.iter().filter(|result| result["tier"] == "candidate").count(),
        "likely_vm_count":results.iter().filter(|result| result["tier"] == "likely-vm").count(),
        "failed_count":0,"mixed_count":0});
    document["results"] = json!(results);
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(kind: &str, seq: &str) -> Value {
        json!({"protocol_version":3,"session_id":"9007199254740993","process_id":12,"sequence_number":seq,
            "category":"network","type":kind,"navigation_id":"0","frame_id":"3","execution_context_id":"0",
            "request_id":"9007199254740995","artifact_id":"0","parent_event_id":"0",
            "browser_context_id_high":"7","browser_context_id_low":"8"})
    }
    fn fixture() -> (Value, Vec<Value>) {
        let root = event("request_started", "10");
        let response = event("response_started", "12");
        let mut capture = event("artifact_captured", "14");
        capture["category"] = json!("artifact");
        capture["artifact_id"] = json!("21");
        capture["parent_event_id"] = json!("12");
        (
            json!({"capture_origin":"network_response","session_id":"9007199254740993","artifact_id":"21",
            "creator_event_id":"12","navigation_id":"0","frame_id":"3","execution_context_id":"0"}),
            vec![root, response, capture],
        )
    }
    #[test]
    fn exact_chain_is_order_independent_and_duplicate_delivery_is_idempotent() {
        let (artifact, mut events) = fixture();
        events.push(events[1].clone());
        events.reverse();
        let links = Index::new(events.iter()).links(&artifact);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["root_event"]["sequence_number"], "10");
        events.push(event("request_redirected", "11"));
        assert_eq!(Index::new(events.iter()).links(&artifact), links);
    }
    #[test]
    fn missing_wrong_or_ambiguous_links_are_never_inferred() {
        let (artifact, events) = fixture();
        for field in [
            "session_id",
            "request_id",
            "process_id",
            "navigation_id",
            "frame_id",
            "parent_event_id",
        ] {
            let mut wrong = events.clone();
            wrong[2][field] = if field == "process_id" {
                json!(13)
            } else {
                json!("99")
            };
            assert!(
                Index::new(wrong.iter()).links(&artifact).is_empty(),
                "{field}"
            );
        }
        for missing in 0..3 {
            let mut wrong = events.clone();
            wrong.remove(missing);
            assert!(Index::new(wrong.iter()).links(&artifact).is_empty());
        }
        let mut ambiguous = events.clone();
        ambiguous.push(event("request_started", "9"));
        assert!(Index::new(ambiguous.iter()).links(&artifact).is_empty());
        let mut conflict = events.clone();
        let mut duplicate = events[1].clone();
        duplicate["frame_id"] = json!("4");
        conflict.push(duplicate);
        assert!(Index::new(conflict.iter()).links(&artifact).is_empty());
        for record in 0..3 {
            for field in ["artifact_id", "request_id", "parent_event_id"] {
                let mut malformed = events.clone();
                malformed[record][field] = json!("bogus");
                assert!(
                    Index::new(malformed.iter()).links(&artifact).is_empty(),
                    "record {record} {field}"
                );
            }
        }
        let mut missing_context = events.clone();
        for event in &mut missing_context {
            event["browser_context_id_high"] = json!("0");
            event["browser_context_id_low"] = json!("0");
        }
        assert!(
            Index::new(missing_context.iter())
                .links(&artifact)
                .is_empty()
        );
        let mut dynamic = artifact.clone();
        dynamic["capture_origin"] = json!("runtime_allocating_script");
        assert!(Index::new(events.iter()).links(&dynamic).is_empty());
    }
    #[test]
    fn projection_requires_complete_root_not_correlated_ids() {
        let (artifact, events) = fixture();
        let links = Index::new(events.iter()).links(&artifact);
        let document = json!({"results":[{"artifact_id":"21","exact_request_links":links},{"artifact_id":"22","related_request_ids":["9007199254740995"]}],"mixed_findings":[{}]});
        let results = document["results"].as_array().unwrap().clone();
        let exact = select(
            &document,
            results.clone(),
            "9007199254740995",
            "9007199254740993",
            12,
            "10",
        );
        assert_eq!(exact["results"].as_array().unwrap().len(), 1);
        assert_eq!(exact["mixed_findings"], json!([]));
        for (session, process, sequence) in [
            ("2", 12, "10"),
            ("9007199254740993", 13, "10"),
            ("9007199254740993", 12, "11"),
        ] {
            let wrong = select(
                &document,
                results.clone(),
                "9007199254740995",
                session,
                process,
                sequence,
            );
            assert_eq!(wrong["results"], json!([]));
        }
    }
}
