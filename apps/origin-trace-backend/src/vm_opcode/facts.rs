//! What the opcode workspaces need of the event store, folded one record at a
//! time. A record is counted by the site, script position or opcode it names
//! and only the first of each kind are kept, so memory follows what ran and
//! not how often it ran.
use super::{
    MAX_SAMPLES, native_guest, native_js,
    native_wasm::{self, DispatchPayload, IndirectPayload},
    samples::{BudgetLosses, Samples},
};
use crate::{
    error::Result,
    vm::identity::{IdSet, Identity},
};
use serde_json::Value;

#[derive(Default)]
pub(crate) struct Facts {
    pub(super) samples: Samples,
    pub(super) dispatch: native_wasm::Stream<DispatchPayload>,
    pub(super) indirect: native_wasm::Stream<IndirectPayload>,
    pub(super) guest: native_guest::Stream,
    pub(super) javascript: native_js::Stream,
    pub(super) budget_losses: BudgetLosses,
    pub(super) javascript_gaps: native_js::Gaps,
    /// Every retained record, for the windows that must have no hole.
    pub(super) retained: IdSet,
}

impl Facts {
    /// Folds one retained record: a VM record, an artifact capture or a
    /// positioned host event. Each identity is folded once, in store order.
    pub(crate) fn fold(&mut self, event: &Value, identity: Identity, line: u64) {
        self.retained.insert(identity);
        if event["category"] != "vm" {
            return;
        }
        match event["type"].as_str() {
            Some("vm_dispatch_sample" | "vm_dispatch_report" | "vm_finding") => {
                self.samples.fold(event, line);
            }
            Some("wasm_dispatch_observation") => self.dispatch.fold(event),
            Some("wasm_indirect_observation") => self.indirect.fold(event),
            Some("wasm_guest_dispatch" | "wasm_guest_invocation") => {
                self.guest.fold(event, identity);
            }
            Some("js_dispatch_observation") => self.javascript.fold(event, identity, line),
            _ => (),
        }
    }

    /// Folds a gap marker. One that names an interpreter artifact is also a
    /// dispatch-budget loss, whose weight keeps that artifact's trace
    /// incomplete. Other gaps stay capture-gap markers only.
    pub(crate) fn gap(&mut self, event: &Value) {
        self.budget_losses.add(event);
        if let Some(gap) = native_js::gap(event) {
            self.javascript_gaps.add(gap);
        }
    }

    pub(crate) fn has_javascript(&self) -> bool {
        !self.javascript.is_empty()
    }

    /// Valid native JavaScript records of a text none of `sources` has.
    pub(crate) fn unmatched_javascript(
        &self,
        sources: &std::collections::BTreeSet<native_js::Source>,
    ) -> u64 {
        self.javascript.unmatched(sources)
    }

    #[cfg(test)]
    pub(crate) fn of(events: &[Value]) -> Self {
        let mut facts = Self::default();
        for (line, event) in events.iter().enumerate() {
            if event["type"] == "gap" {
                facts.gap(event);
            } else if let Some(identity) = crate::vm::identity::identity(event) {
                facts.fold(event, identity, line as u64 + 1);
            }
        }
        facts
    }
}

/// Folds `events` as the store folds its records and hands them to `read`.
#[cfg(test)]
pub(super) fn over<T>(events: &[Value], read: impl FnOnce(&Facts, &Again<'_>) -> T) -> T {
    let again = |visit: &mut Visit<'_>| {
        for (line, event) in events.iter().enumerate() {
            if !visit(event, line as u64 + 1) {
                break;
            }
        }
        Ok(())
    };
    read(&Facts::of(events), &Again::new(&again))
}

/// Reads one record and its line.
type Visit<'v> = dyn FnMut(&Value, u64) -> bool + 'v;

/// The store read once more, for the few answers whose first records were
/// refused and so are not among those `Facts` kept.
pub(crate) struct Again<'a>(&'a dyn Fn(&mut Visit<'_>) -> Result<()>);

impl<'a> Again<'a> {
    /// `each` passes every record `Facts` folded, in order, until its visitor
    /// answers false.
    pub(crate) fn new(each: &'a dyn Fn(&mut Visit<'_>) -> Result<()>) -> Self {
        Self(each)
    }

    /// What `accept` makes of the first VM records of one type, as many as a
    /// workspace lists.
    pub(super) fn first<T>(
        &self,
        kind: &str,
        mut accept: impl FnMut(&Value, u64) -> Option<T>,
    ) -> Result<Vec<T>> {
        let mut rows = Vec::new();
        (self.0)(&mut |event, line| {
            if event["type"] == kind {
                rows.extend(accept(event, line));
            }
            rows.len() < MAX_SAMPLES
        })?;
        Ok(rows)
    }
}
