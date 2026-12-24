//! Which pages were requested and wait for their server, from the stored
//! network records. A tab shows its old page, loaded, until the next one
//! answers.
use crate::{error::Result, event_query};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How much of the store one call reads.
const STEP: u64 = 4 << 20;
const NETWORK: &[u8] = b"\"network\"";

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
    /// Reads on in the store, one bounded page per call, and says whether that
    /// reached its end.
    pub fn read(&mut self, path: &Path) -> Result<bool> {
        let page = event_query::read_page(
            path,
            event_query::Cursor::After(self.cursor),
            5000,
            STEP,
            event_query::EVENT_RECORD_BYTES,
            |line| {
                // Most records of a busy session are of other kinds.
                if line.windows(NETWORK.len()).any(|part| part == NETWORK)
                    && let Ok(event) = serde_json::from_slice::<Value>(line)
                    && event["category"] == "network"
                {
                    self.note(&event);
                }
                Ok(None)
            },
        )?;
        self.cursor = page.scan_end;
        Ok(!page.exhausted)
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

/// The pages the whole session waits for, followed while it records, so that
/// asking for them reads only what is new.
pub(super) struct Record {
    store: PathBuf,
    /// Whether the capture runs. Nothing is stored any more once it stops, so
    /// nothing missing says anything then. Asked only when a tool asks: the
    /// answer to a look before the capture began would be that it has ended.
    records: Box<dyn Fn() -> bool + Send + Sync>,
    pages: Mutex<Pages>,
}

/// How long a question reads on in a record that `follow` left behind.
const CATCH_UP: Duration = Duration::from_millis(200);

impl Record {
    pub fn new(store: PathBuf, records: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            store,
            records: Box::new(records),
            pages: Mutex::default(),
        }
    }
    /// Reads on until `deadline`, once in a while.
    pub fn follow(&self, deadline: Instant) {
        self.read_until(deadline);
    }
    /// How many pages were requested, by any tab, and have no answer yet, or
    /// `None` when the record does not say.
    pub fn awaited(&self) -> Option<usize> {
        let pages = self.read_until(Instant::now() + CATCH_UP)?;
        (self.records)().then_some(pages)
    }
    fn read_until(&self, deadline: Instant) -> Option<usize> {
        let mut pages = self.pages.lock().unwrap_or_else(PoisonError::into_inner);
        while !pages.read(&self.store).ok()? {
            if Instant::now() >= deadline {
                return None;
            }
        }
        Some(pages.open.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    fn record(kind: &str, request: u64, resource: u64) -> String {
        let event = json!({
            "category": "network", "type": kind, "process_id": 2,
            "request_id": request.to_string(), "resource_type": resource,
        });
        format!("{event}\n")
    }

    #[test]
    fn a_page_is_pending_from_its_request_until_the_first_answer() {
        let file = tempfile::NamedTempFile::new().unwrap();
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
            assert!(pages.read(file.path()).unwrap());
            assert_eq!(pages.pending(), pending, "{kind} {request}");
        }
    }

    #[test]
    fn a_record_says_how_many_pages_are_awaited_only_while_it_is_whole() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let asked = Arc::new(AtomicUsize::new(0));
        let recording = Arc::new(AtomicBool::new(true));
        let (asks, records) = (asked.clone(), recording.clone());
        let session = Record::new(file.path().to_owned(), move || {
            asks.fetch_add(1, Ordering::Relaxed);
            records.load(Ordering::Relaxed)
        });
        let now = Instant::now;
        // Reading on by itself looks at no capture, which may be yet to begin.
        session.follow(now());
        assert_eq!(asked.load(Ordering::Relaxed), 0);
        assert_eq!(session.awaited(), Some(0));
        // Two tabs wait, and one gets its page.
        let mut stored = record("request_started", 1, 0) + &record("request_started", 2, 0);
        std::fs::write(file.path(), &stored).unwrap();
        assert_eq!(session.awaited(), Some(2));
        stored += &record("response_started", 1, 0);
        std::fs::write(file.path(), &stored).unwrap();
        assert_eq!(session.awaited(), Some(1));
        // The rest of a long record is not read yet.
        let filler = record("script_started", 9, 0);
        let more = 2 * STEP as usize / filler.len();
        stored += &filler.repeat(more);
        stored += &record("response_started", 2, 0);
        std::fs::write(file.path(), &stored).unwrap();
        assert_eq!(session.read_until(now()), None);
        while session.read_until(now()).is_none() {}
        assert_eq!(session.awaited(), Some(0));
        // Nothing is stored after the capture ended.
        recording.store(false, Ordering::Relaxed);
        assert_eq!(session.awaited(), None);
        // A store that cannot be read says nothing either.
        recording.store(true, Ordering::Relaxed);
        std::fs::write(file.path(), "").unwrap();
        assert_eq!(session.awaited(), None);
    }
}
