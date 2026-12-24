//! How far one long piece of work is, for the callers that wait for it, and the
//! word that it is no longer wanted.
use crate::error::{Error, Result};
use serde_json::{Value, json};
use std::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed},
};

/// The parts of a piece of work.
pub(crate) trait Phases: Copy {
    /// What the work is, as the error of a stopped one names it.
    const WORK: &'static str;
    /// Each part's name and what it counts, in the order they are done.
    const ALL: &'static [(&'static str, &'static str)];
    /// Where this part stands in `ALL`.
    fn index(self) -> u8;
}

/// Written by the one thread that does the work, read by any other. The fields
/// are independent counts, so a read can pair a new phase with the last one's.
pub(crate) struct Progress<P> {
    phase: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
    stopped: AtomicBool,
    parts: PhantomData<fn(P)>,
}

impl<P> Default for Progress<P> {
    fn default() -> Self {
        Self {
            phase: AtomicU8::default(),
            done: AtomicU64::default(),
            total: AtomicU64::default(),
            stopped: AtomicBool::default(),
            parts: PhantomData,
        }
    }
}

impl<P: Phases> Progress<P> {
    pub(crate) fn start(&self, phase: P, total: u64) {
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        self.phase.store(phase.index(), Relaxed);
    }

    /// The part has come to `done`. An error when the work is to end here.
    pub(crate) fn reach(&self, done: u64) -> Result<()> {
        self.done.store(done, Relaxed);
        self.wanted()
    }

    pub(crate) fn advance(&self) -> Result<()> {
        self.done.fetch_add(1, Relaxed);
        self.wanted()
    }

    /// An error when the work is to end here.
    pub(crate) fn wanted(&self) -> Result<()> {
        if self.stopped() {
            return Err(Error::new(503, format!("The {} was stopped", P::WORK)));
        }
        Ok(())
    }

    /// Ends the work at its next step. Nothing of it is published.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Relaxed)
    }

    pub(crate) fn value(&self) -> Value {
        let (phase, unit) = P::ALL[usize::from(self.phase.load(Relaxed))];
        json!({
            "phase": phase,
            "phases": P::ALL.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            "unit": unit,
            "done": self.done.load(Relaxed),
            "total": self.total.load(Relaxed),
        })
    }
}
