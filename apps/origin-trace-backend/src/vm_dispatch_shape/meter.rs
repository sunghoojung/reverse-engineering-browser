//! The shared work and retained-memory meter for classifier work on one
//! artifact, and reservations that release their bytes when dropped.
use crate::count_text::plural;
use serde_json::{Value, json};
use std::cell::Cell;

/// The one work meter for all classifier work on an artifact, JavaScript or
/// Wasm: every loop over bytes, writes, stores, sites or slots charges it with
/// the work it actually does, and retained index memory is charged separately.
/// An analysis meter has no budget: each query's step bound keeps a site's
/// work constant, so classifying an artifact of any size stays linear in its
/// sites. A caller that sets a budget (`with_limits`) stops classification
/// when it is reached; sites found but not classified and regions or
/// functions not examined are counted into a visible omission, never dropped
/// silently.
///
/// The meter is distinct from each query's logical step budget, which
/// replays memoized cost so results never depend on query order. A memo hit
/// charges the meter only for the lookup it performs.
#[derive(Clone)]
pub(crate) struct Meter(std::rc::Rc<MeterState>);

impl std::ops::Deref for Meter {
    type Target = MeterState;
    fn deref(&self) -> &MeterState {
        &self.0
    }
}

pub(crate) struct MeterState {
    limit: u64,
    retained_limit: u64,
    pub(super) used: Cell<u64>,
    pub(super) retained: Cell<u64>,
    pub(super) peak: Cell<u64>,
    parser_peak: Cell<u64>,
    pub(super) exhausted: Cell<bool>,
    pub(super) unclassified: Cell<u64>,
    pub(super) unexamined: Cell<u64>,
    pub(super) limited: Cell<u64>,
}

/// A reservation lives exactly as long as the allocation it covers. The
/// shared meter follows the artifact into the claim gate and workspace.
pub(crate) struct Memory {
    meter: Meter,
    bytes: Cell<u64>,
}

impl Memory {
    pub fn new(meter: &Meter) -> Self {
        Self {
            meter: meter.clone(),
            bytes: Cell::new(0),
        }
    }

    pub fn keep(&self, bytes: u64) -> bool {
        if !self.meter.retain(bytes) {
            return false;
        }
        self.bytes.set(self.bytes.get() + bytes);
        true
    }

    pub fn push<T>(&self, vector: &mut Vec<T>, item: T) -> bool {
        if vector.len() == vector.capacity() {
            let capacity = vector.capacity().max(4).saturating_mul(2);
            let extra = capacity - vector.capacity();
            if !self.keep((extra * std::mem::size_of::<T>()) as u64) {
                return false;
            }
            vector.reserve_exact(capacity - vector.len());
        }
        vector.push(item);
        true
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.meter.release(self.bytes.get());
    }
}

impl Meter {
    /// Counts work and retained memory without refusing any. Each unit of
    /// work is a byte scanned, a write, store, slot or site visited, or one
    /// trace step.
    pub fn new() -> Self {
        Self::with_limits(u64::MAX, u64::MAX)
    }

    pub fn with_limits(limit: u64, retained_limit: u64) -> Self {
        Self(std::rc::Rc::new(MeterState {
            limit,
            retained_limit,
            used: Cell::new(0),
            retained: Cell::new(0),
            peak: Cell::new(0),
            parser_peak: Cell::new(0),
            exhausted: Cell::new(false),
            unclassified: Cell::new(0),
            unexamined: Cell::new(0),
            limited: Cell::new(0),
        }))
    }

    pub fn remaining_work(&self) -> u64 {
        self.limit.saturating_sub(self.used.get())
    }

    pub fn remaining_memory(&self) -> u64 {
        self.retained_limit.saturating_sub(self.retained.get())
    }

    #[cfg(test)]
    pub fn parser_peak(&self) -> u64 {
        self.parser_peak.get()
    }

    pub fn record_parser_peak(&self, bytes: u64) {
        self.parser_peak.set(self.parser_peak.get().max(bytes));
    }

    /// Charge work actually done. False once the bound is reached.
    pub fn charge(&self, work: u64) -> bool {
        if self.exhausted.get() {
            return false;
        }
        let used = self.used.get().saturating_add(work);
        if used > self.limit {
            self.used.set(self.limit);
            self.exhausted.set(true);
            return false;
        }
        self.used.set(used);
        crate::js_worker_alloc::record_work(used);
        true
    }

    /// Charge memory a structure keeps until it is released.
    pub fn retain(&self, bytes: u64) -> bool {
        if self.exhausted.get() {
            return false;
        }
        let retained = self.retained.get().saturating_add(bytes);
        if retained > self.retained_limit {
            self.exhausted.set(true);
            return false;
        }
        self.retained.set(retained);
        self.peak.set(self.peak.get().max(retained));
        true
    }

    pub fn release(&self, bytes: u64) {
        self.retained.set(self.retained.get().saturating_sub(bytes));
    }

    pub fn exhausted(&self) -> bool {
        self.exhausted.get()
    }

    #[cfg(test)]
    pub fn used(&self) -> u64 {
        self.used.get()
    }

    #[cfg(test)]
    pub fn peak(&self) -> u64 {
        self.peak.get()
    }

    /// A dispatch site was found but not classified.
    pub fn count_unclassified(&self, sites: u64) {
        self.unclassified.set(self.unclassified.get() + sites);
    }

    /// A function region or Wasm function was not examined.
    pub fn count_unexamined(&self, units: u64) {
        self.unexamined.set(self.unexamined.get() + units);
    }

    pub fn count_limited(&self, limited: bool) {
        self.limited.set(self.limited.get() + u64::from(limited));
    }

    /// `one` and `many` name what was not examined: function regions or
    /// functions.
    pub fn omissions(&self, one: &str, many: &str) -> Vec<Value> {
        let mut omissions = Vec::new();
        let (unclassified, unexamined) = (self.unclassified.get(), self.unexamined.get());
        if unclassified > 0 || unexamined > 0 || self.exhausted.get() {
            let mut omission = json!({
                "reason": "classification-work-limit",
                "detail": format!(
                    "A classification work, memory or site bound was reached: {} not classified and {} not examined.",
                    plural(unclassified, "dispatch site found was", "dispatch sites found were"),
                    plural(
                        unexamined,
                        &format!("{one} was"),
                        &format!("{many} were")
                    )
                ),
            });
            if unclassified > 0 {
                omission["omitted_records"] = json!(unclassified);
            }
            omissions.push(omission);
        }
        if self.limited.get() > 0 {
            omissions.push(json!({
                "reason": "classification-trace-limit",
                "detail": "A trace depth, step or alternative bound, or a symbolic node bound, cut these selector traces short; they are reported as unknown.",
                "omitted_records": self.limited.get(),
            }));
        }
        omissions
    }
}
