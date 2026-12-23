//! URLs that name no server, such as `data:` URLs, longer than the 116 bytes
//! their record keeps (protocol/native-network-v3.md, "Whole targets"). The
//! rest of one is with no request, so this tells the ones a script asked for,
//! and finds those that are the text of a canvas image the session keeps.
use crate::{
    error::Result,
    event_window,
    evidence::Blobs,
    index_db::{self, SqlResult},
    request_stack,
    session_completeness::DataUrls,
};
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
};

/// What a record leaves off such a URL: its scheme.
const SCHEME: &[u8] = b"data:";

/// What one fold saw, added to the stored rows in `write`.
#[derive(Default)]
pub(super) struct LongUrls {
    urls: Vec<([u64; 3], u32, Vec<u8>)>,
    /// The requests a script asked for, by session and the renderer's process
    /// and request ID.
    scripts: HashSet<[u64; 3]>,
}

impl LongUrls {
    pub(super) fn record(&mut self, event: &Value) {
        if event["category"] != "network" {
            return;
        }
        let request = || {
            ["session_id", "process_id", "request_id"]
                .map(|key| event_window::unsigned(&event[key]).unwrap_or(0))
        };
        match event["type"].as_str() {
            Some("request_target") => {
                // Version 2, scheme 0 and retention 5: not kept, on purpose.
                if let Some(bytes) = request_stack::payload(event).filter(|bytes| {
                    bytes.len() == 128 && (bytes[0], bytes[8], bytes[9]) == (2, 0, 5)
                }) {
                    let length = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
                    self.urls.push((request(), length, bytes[12..].to_vec()));
                }
            }
            Some("request_initiator_stack") => {
                if request_stack::payload(event)
                    .and_then(|bytes| request_stack::decode_record(&bytes))
                    .is_some_and(|stack| stack.asked_by_script())
                {
                    self.scripts.insert(request());
                }
            }
            _ => {}
        }
    }

    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for (request, length, start) in self.urls.drain(..) {
            let [session, process, request] = request.map(index_db::key);
            transaction
                .prepare_cached(
                    "INSERT INTO summary_long_urls(session, process, request, length, start)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .sql()?
                .execute(params![session, process, request, length, start])
                .sql()?;
        }
        for request in self.scripts.drain() {
            let [session, process, request] = request.map(index_db::key);
            transaction
                .prepare_cached(
                    "INSERT OR IGNORE INTO summary_script_requests(session, process, request)
                     VALUES (?1, ?2, ?3)",
                )
                .sql()?
                .execute(params![session, process, request])
                .sql()?;
        }
        Ok(())
    }
}

/// Counts the long URLs of the session. `images` are the size and digest of
/// the canvas images the manifest under `artifacts` names. A URL is one of
/// them when its length and its first 116 bytes are, which for a PNG hold its
/// width, height and the first compressed pixels.
pub(super) fn count(
    connection: &Connection,
    artifacts: &Path,
    images: &BTreeSet<(u64, [u8; 32])>,
) -> Result<DataUrls> {
    let blobs = if images.is_empty() {
        None
    } else {
        Blobs::open(artifacts)?
    };
    let is_canvas_image = |length: u64, start: &[u8]| {
        let size = length + SCHEME.len() as u64;
        blobs.as_ref().is_some_and(|blobs| {
            images
                .range((size, [0; 32])..=(size, [255; 32]))
                .any(|(_, digest)| {
                    blobs
                        .start(digest, SCHEME.len() + start.len())
                        .is_ok_and(|bytes| bytes.strip_prefix(SCHEME) == Some(start))
                })
        })
    };
    let mut found = DataUrls::default();
    let mut statement = connection
        .prepare_cached(
            "SELECT length, start, count(*), EXISTS (SELECT 1 FROM summary_script_requests AS asked
                WHERE asked.session = url.session AND asked.process = url.process
                    AND asked.request = url.request) AS script
             FROM summary_long_urls AS url GROUP BY length, start, script",
        )
        .sql()?;
    let mut rows = statement.query([]).sql()?;
    while let Some(row) = rows.next().sql()? {
        let length = row.get::<_, i64>(0).sql()? as u64;
        let start = row.get::<_, Vec<u8>>(1).sql()?;
        let count = row.get::<_, i64>(2).sql()? as u64;
        if is_canvas_image(length, &start) {
            found.canvas_images += count;
        } else if row.get::<_, bool>(3).sql()? {
            found.asked_by_script += count;
        } else {
            found.others += count;
        }
    }
    Ok(found)
}
