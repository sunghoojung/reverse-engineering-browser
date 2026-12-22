//! What the module can reach: the resource limiter that keeps memory and table
//! totals and counts denials, and the import stubs that return only supplied
//! values, record every call and check the deadline.
use super::{MAX_MEMORIES, MAX_RECORDED_CALLS, MAX_TABLES, observe::Observed, values::encode};
use serde_json::{Value, json};
use std::time::Instant;
use wasmi::{ResourceLimiter, Val};
use wasmi_core::LimiterError;

/// The limits are totals across every memory and every table of the run.
/// Denials are counted, never hidden: a refused `memory.grow` returns -1 to
/// the module as the specification requires, and the result reports it.
#[derive(Default)]
pub(super) struct Limiter {
    pub(super) memory_bytes: usize,
    pub(super) table_elements: usize,
    pub(super) memory_total: usize,
    pub(super) table_total: usize,
    /// The growth last admitted, undone if the growth then fails.
    pub(super) memory_pending: usize,
    pub(super) table_pending: usize,
    pub(super) memory_denied: u64,
    pub(super) table_denied: u64,
}
/// Admits `current` growing to `desired` when the running total stays within
/// `limit`, and updates the total.
fn admit(
    total: &mut usize,
    pending: &mut usize,
    denied: &mut u64,
    limit: usize,
    (current, desired, maximum): (usize, usize, Option<usize>),
) -> bool {
    let growth = desired.saturating_sub(current);
    let after = total.saturating_add(growth);
    if after > limit {
        *denied += 1;
        return false;
    }
    if maximum.is_some_and(|maximum| desired > maximum) {
        return false;
    }
    *total = after;
    *pending = growth;
    true
}
impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> std::result::Result<bool, LimiterError> {
        Ok(admit(
            &mut self.memory_total,
            &mut self.memory_pending,
            &mut self.memory_denied,
            self.memory_bytes,
            (current, desired, maximum),
        ))
    }
    fn memory_grow_failed(
        &mut self,
        _error: &wasmi_core::MemoryError,
    ) -> std::result::Result<(), LimiterError> {
        self.memory_total -= std::mem::take(&mut self.memory_pending);
        Ok(())
    }
    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> std::result::Result<bool, LimiterError> {
        Ok(admit(
            &mut self.table_total,
            &mut self.table_pending,
            &mut self.table_denied,
            self.table_elements,
            (current, desired, maximum),
        ))
    }
    fn table_grow_failed(
        &mut self,
        _error: &wasmi_core::TableError,
    ) -> std::result::Result<(), LimiterError> {
        self.table_total -= std::mem::take(&mut self.table_pending);
        Ok(())
    }
    fn instances(&self) -> usize {
        1
    }
    /// The table of an observed run's hook is not one of the module's.
    fn tables(&self) -> usize {
        MAX_TABLES as usize + 1
    }
    fn memories(&self) -> usize {
        MAX_MEMORIES as usize
    }
}

pub(super) enum Plan {
    Trap,
    Results(Vec<Val>),
    Sequence(Vec<Vec<Val>>),
}
pub(super) struct ImportFunction {
    pub(super) function_index: u32,
    pub(super) module: String,
    pub(super) field: String,
    pub(super) plan: Plan,
    pub(super) calls: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ImportTrapReason {
    NoStub,
    SequenceExhausted,
}
pub(super) struct HostState {
    pub(super) limiter: Limiter,
    pub(super) functions: Vec<ImportFunction>,
    pub(super) calls: Vec<Value>,
    pub(super) total_calls: u64,
    pub(super) trapped: Option<(usize, ImportTrapReason)>,
    /// Import calls are cheap in fuel but not in time, so each one checks the
    /// deadline and ends the run once it has passed.
    pub(super) deadline: Instant,
    pub(super) deadline_hit: bool,
    pub(super) observed: Option<Observed>,
}

pub(super) fn stub_call(
    state: &mut HostState,
    import: usize,
    params: &[Val],
    results: &mut [Val],
) -> std::result::Result<(), wasmi::Error> {
    if Instant::now() >= state.deadline {
        state.deadline_hit = true;
        return Err(wasmi::Error::new("Origin Trace run deadline reached"));
    }
    let sequence = state.total_calls;
    state.total_calls += 1;
    let function = &mut state.functions[import];
    let call = function.calls;
    function.calls += 1;
    let reply = match &function.plan {
        Plan::Trap => Err(ImportTrapReason::NoStub),
        Plan::Results(values) => Ok(values.clone()),
        Plan::Sequence(list) => list
            .get(call as usize)
            .cloned()
            .ok_or(ImportTrapReason::SequenceExhausted),
    };
    if state.calls.len() < MAX_RECORDED_CALLS {
        let args = params.iter().map(encode).collect::<Vec<_>>();
        state.calls.push(json!({
            "sequence": sequence,
            "function_index": function.function_index,
            "module": function.module,
            "field": function.field,
            "args": args,
            "args_truncated": false,
            "outcome": if reply.is_ok() { "returned" } else { "trapped" },
            "results": reply.as_ref().ok().map(|values| values.iter().map(encode).collect::<Vec<_>>()),
            "results_truncated": false,
        }));
    }
    match reply {
        Ok(values) => {
            for (slot, value) in results.iter_mut().zip(values) {
                *slot = value;
            }
            Ok(())
        }
        Err(reason) => {
            state.trapped = Some((import, reason));
            Err(wasmi::Error::new("Origin Trace import stub trapped"))
        }
    }
}
