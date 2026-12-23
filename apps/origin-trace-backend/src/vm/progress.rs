//! How far a VM analysis has come, for a caller that does not wait it out.
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

/// The parts of an analysis, in the order it does them.
#[derive(Clone, Copy)]
pub(crate) enum Phase {
    /// The stores read for the digests that say whether they have changed.
    StoreDigest,
    ArtifactManifest,
    Events,
    /// The event store read again, because records of one identity disagree.
    ConflictingEvents,
    Artifacts,
    Documents,
}

const PHASES: [(&str, &str); 6] = [
    ("store_digest", "bytes"),
    ("artifact_manifest", "bytes"),
    ("events", "bytes"),
    ("conflicting_events", "bytes"),
    ("artifacts", "artifacts"),
    ("documents", "documents"),
];

/// Written by the one thread that analyzes, read by any other. The fields are
/// independent counts, so a read can pair a new phase with the last one's.
#[derive(Default)]
pub(crate) struct Progress {
    phase: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    pub(crate) fn start(&self, phase: Phase, total: u64) {
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        self.phase.store(phase as u8, Relaxed);
    }

    pub(crate) fn advance(&self, by: u64) {
        self.done.fetch_add(by, Relaxed);
    }

    pub(crate) fn value(&self) -> Value {
        let (phase, unit) = PHASES[usize::from(self.phase.load(Relaxed))];
        json!({
            "phase": phase,
            "phases": PHASES.map(|(name, _)| name),
            "unit": unit,
            "done": self.done.load(Relaxed),
            "total": self.total.load(Relaxed),
        })
    }
}
