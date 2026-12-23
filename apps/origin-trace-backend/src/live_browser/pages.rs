//! Which pages were requested and wait for their server, from the stored
//! network records. A tab shows its old page, loaded, until the next one
//! answers.
use crate::{error::Result, event_query};
use serde_json::Value;
use std::{collections::HashSet, path::Path};

/// The main documents of tabs that were requested and have no answer yet.
#[derive(Default)]
pub(super) struct Pages {
    cursor: u64,
    /// By the process and number of the request.
    open: HashSet<(String, String)>,
}

impl Pages {
    pub fn after(cursor: u64) -> Self {
        Self {
            cursor,
            ..Self::default()
        }
    }
    pub fn pending(&self) -> bool {
        !self.open.is_empty()
    }
    /// Reads on in the store, one bounded page per call.
    pub fn read(mut self, path: &Path) -> Result<Self> {
        let page = event_query::read_page(
            path,
            event_query::Cursor::After(self.cursor),
            5000,
            event_query::SCAN_BYTES,
            event_query::EVENT_RECORD_BYTES,
            |line| {
                if let Ok(event) = serde_json::from_slice::<Value>(line)
                    && event["category"] == "network"
                {
                    self.note(&event);
                }
                Ok(None)
            },
        )?;
        self.cursor = page.scan_end;
        Ok(self)
    }
    fn note(&mut self, event: &Value) {
        let request = (
            event["process_id"].to_string(),
            event["request_id"].to_string(),
        );
        match event["type"].as_str() {
            Some("request_started") if event["resource_type"] == 0 => {
                self.open.insert(request);
            }
            Some(
                "response_started" | "response_completed" | "request_completed" | "request_failed",
            ) => {
                self.open.remove(&request);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_page_is_pending_from_its_request_until_the_first_answer() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let record = |kind: &str, request: u64, resource: u64| {
            let event = json!({
                "category": "network", "type": kind, "process_id": 2,
                "request_id": request.to_string(), "resource_type": resource,
            });
            format!("{event}\n")
        };
        let mut stored = String::new();
        let mut pages = Pages::after(0);
        for (kind, request, resource, pending) in [
            // A picture, then a page, whose answer comes after a redirect.
            ("request_started", 1, 4, false),
            ("request_started", 2, 0, true),
            ("response_started", 1, 4, true),
            ("request_redirected", 2, 0, true),
            ("response_started", 2, 0, false),
            // Stopped before the server answered.
            ("request_started", 3, 0, true),
            ("request_failed", 3, 0, false),
        ] {
            stored += &record(kind, request, resource);
            std::fs::write(file.path(), &stored).unwrap();
            pages = pages.read(file.path()).unwrap();
            assert_eq!(pages.pending(), pending, "{kind} {request}");
        }
    }
}
