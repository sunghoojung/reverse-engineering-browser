//! How far one analysis is, for the callers that wait for it, and the word
//! that it is no longer wanted.
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};

/// The parts of an analysis, in the order it does them.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    ArtifactManifest,
    Events,
    /// The event store read again, because records of one identity disagree.
    ConflictingEvents,
    Artifacts,
    Documents,
}

const PHASES: [(&str, &str); 5] = [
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
    stopped: AtomicBool,
}

impl Progress {
    pub(super) fn start(&self, phase: Phase, total: u64) {
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        self.phase.store(phase as u8, Relaxed);
    }

    /// The part has come to `done`. An error when the analysis is to end here.
    pub(super) fn reach(&self, done: u64) -> Result<()> {
        self.done.store(done, Relaxed);
        self.wanted()
    }

    pub(super) fn advance(&self) -> Result<()> {
        self.done.fetch_add(1, Relaxed);
        self.wanted()
    }

    fn wanted(&self) -> Result<()> {
        if self.stopped() {
            return Err(Error::new(503, "The VM analysis was stopped"));
        }
        Ok(())
    }

    /// Ends the analysis at its next step. Nothing of it is published.
    pub(super) fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    pub(super) fn stopped(&self) -> bool {
        self.stopped.load(Relaxed)
    }

    pub(super) fn value(&self) -> Value {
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
