//! How far one analysis is, for the callers that wait for it, and the word
//! that it is no longer wanted.
use crate::error::{Error, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub(crate) struct Progress {
    bytes: AtomicU64,
    of_bytes: AtomicU64,
    artifacts: AtomicU64,
    of_artifacts: AtomicU64,
    stopped: AtomicBool,
}

impl Progress {
    pub(super) fn reading(&self, bytes: u64) {
        self.of_bytes.store(bytes, Relaxed);
    }

    pub(super) fn read_to(&self, offset: u64) -> Result<()> {
        self.bytes.store(offset, Relaxed);
        self.wanted()
    }

    pub(super) fn analyzing(&self, artifacts: u64) {
        self.of_artifacts.store(artifacts, Relaxed);
    }

    pub(super) fn analyzed(&self) -> Result<()> {
        self.artifacts.fetch_add(1, Relaxed);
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

    /// Bytes of the event store read, of the length it had when the run began.
    pub(super) fn bytes(&self) -> u64 {
        self.bytes.load(Relaxed)
    }

    pub(super) fn of_bytes(&self) -> u64 {
        self.of_bytes.load(Relaxed)
    }

    /// Artifacts looked at. Their number is 0 until the store is read.
    pub(super) fn artifacts(&self) -> u64 {
        self.artifacts.load(Relaxed)
    }

    pub(super) fn of_artifacts(&self) -> u64 {
        self.of_artifacts.load(Relaxed)
    }
}
