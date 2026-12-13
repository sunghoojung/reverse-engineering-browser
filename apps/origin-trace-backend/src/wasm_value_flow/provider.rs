//! What a request sees of a module: function bodies, simulations entered on
//! demand and kept in the hash-keyed caches, summaries and the call index.
use super::{
    CALL_INDEXES, Functions, MAX_BODY_BYTES, SIMULATIONS, call_index_cache_budget,
    simulation_cache_budget,
};
use crate::{
    error::{Error, Result},
    result_cache,
    wasm_call_index::CallIndex,
    wasm_def_use::{self, Module, Simulation},
    wasm_summaries::{Bodies, Mask},
    wasm_value_slice::Provider,
};
use std::sync::{Arc, atomic::AtomicBool};

impl Functions<'_> {
    pub(super) fn body(&self, function: u32) -> Result<&wasmparser::FunctionBody<'_>> {
        if function < self.module.imported_functions {
            return Err(Error::new(
                404,
                format!("WASM function {function} is imported and has no body in this module"),
            ));
        }
        let body = self
            .module
            .bodies
            .get((function - self.module.imported_functions) as usize)
            .ok_or_else(|| {
                Error::new(
                    404,
                    format!("WASM function {function} is not defined by this module"),
                )
            })?;
        if body.range().len() > MAX_BODY_BYTES {
            return Err(Error::bad(format!(
                "WASM function {function} is {} bytes, past the {MAX_BODY_BYTES}-byte body limit web engines enforce",
                body.range().len()
            )));
        }
        Ok(body)
    }

    /// The simulation of a defined function, from the cache or built now.
    pub(super) fn simulate(&self, function: u32) -> Result<Arc<Simulation>> {
        let body = self.body(function)?;
        let key = (self.sha256.clone(), function, self.control);
        result_cache::kept_within(
            &SIMULATIONS,
            key,
            simulation_cache_budget(),
            Simulation::bytes,
            || {
                wasm_def_use::simulate_with(
                    self.module,
                    function,
                    body,
                    self.cancelled,
                    wasm_def_use::Settings {
                        control: self.control,
                        ..wasm_def_use::Settings::default()
                    },
                )
            },
        )
    }

    pub(super) fn notes(&self) -> Vec<String> {
        self.notes
            .lock()
            .map(|notes| {
                notes
                    .iter()
                    .map(|(function, reason)| {
                        format!(
                            "Function {function} could not be entered: {reason} Its calls are opaque: arguments into it are sinks and results out of it are sources."
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Bodies for Functions<'_> {
    fn simulation(&self, function: u32) -> Result<Option<Arc<Simulation>>> {
        if function < self.module.imported_functions
            || (function - self.module.imported_functions) as usize >= self.module.bodies.len()
        {
            return Ok(None);
        }
        match self.simulate(function) {
            Ok(sim) => Ok(Some(sim)),
            Err(error) if error.status == 499 => Err(error),
            Err(error) => {
                if let Ok(mut notes) = self.notes.lock() {
                    notes.entry(function).or_insert(error.message);
                }
                Ok(None)
            }
        }
    }
    fn imported_functions(&self) -> u32 {
        self.module.imported_functions
    }
}

impl Provider for Functions<'_> {
    fn reach(&self, function: u32, param: u32) -> Result<Arc<Mask>> {
        self.reach.of(self, function, param, self.cancelled)
    }
}

pub(super) fn call_index(
    module: &Module<'_>,
    sha256: &str,
    cancelled: &AtomicBool,
) -> Result<Arc<CallIndex>> {
    result_cache::kept_within(
        &CALL_INDEXES,
        sha256.to_owned(),
        call_index_cache_budget(),
        CallIndex::bytes,
        || CallIndex::build(module, cancelled),
    )
}
