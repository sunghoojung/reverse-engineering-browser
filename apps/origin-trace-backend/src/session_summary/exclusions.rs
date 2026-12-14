//! Browser-internal evidence the capture counted instead of recording.
use super::write_newest;
use crate::{error::Result, event_window};
use rusqlite::Transaction;
use serde_json::Value;
use std::collections::HashMap;

/// Browser-internal evidence the capture counted instead of recording
/// (protocol/native-network-v3.md). Each record is one producer's cumulative
/// count for one class, so the newest count per producer is summed.
#[derive(Default)]
pub(super) struct Exclusions(HashMap<(u64, u64, u8), u64>);
impl Exclusions {
    pub(super) fn record(&mut self, event: &Value) {
        if event["category"] != "network" || event["type"] != "capture_exclusion" {
            return;
        }
        let Some(payload) = event["payload"].as_str().and_then(|p| hex::decode(p).ok()) else {
            return;
        };
        if payload.len() != 16 || payload[..4] != [1, 0, 16, 0] || payload[5..8] != [0, 0, 0] {
            return;
        }
        let count = u64::from_le_bytes(payload[8..16].try_into().unwrap());
        if exclusion_class(payload[4]).is_none() || count == 0 {
            return;
        }
        let key = (
            event_window::unsigned(&event["session_id"]).unwrap_or(0),
            event["initiator_process_id"].as_u64().unwrap_or(0),
            payload[4],
        );
        let newest = self.0.entry(key).or_default();
        *newest = (*newest).max(count);
    }
    pub(super) fn write(&mut self, transaction: &Transaction<'_>) -> Result<()> {
        for ((session, process, class), count) in self.0.drain() {
            write_newest(transaction, 0, session, process, class, count)?;
        }
        Ok(())
    }
}

pub(super) fn exclusion_class(code: u8) -> Option<(&'static str, &'static str)> {
    Some(match code {
        16 => ("chrome", "requests"),
        17 => ("chrome_untrusted", "requests"),
        18 => ("brave", "requests"),
        19 => ("devtools", "requests"),
        20 => ("chrome_search", "requests"),
        64 => ("webui_renderer", "renderer_processes"),
        65 => ("extension_worker", "requests"),
        66 => ("devtools_load", "requests"),
        67 => ("webui_request", "requests"),
        68 => ("service_worker_no_page", "requests"),
        69 => ("browser_prefetch", "requests"),
        70 => ("memory_cache_reuse", "reuses"),
        71 => ("non_ordinary_page_reuse", "reuses"),
        _ => return None,
    })
}
