//! The opcode-claim gate: a pure post-filter that keeps a recovered JavaScript
//! handler only where the same metered classification tied its switch or
//! table to an interpreter-candidate site, and names why each other claim is
//! withheld.
use crate::vm;
use serde_json::Value;

/// Why a dispatch site yields no opcode claims. Its arms or constants are
/// not guest opcodes.
fn withheld_reason(
    roles: &vm::dispatch_shape::Roles,
    role: Option<vm::dispatch_shape::Role>,
) -> String {
    use vm::dispatch_shape::Role;
    match role {
        Some(Role::InterpreterCandidate) => String::new(),
        Some(Role::Multiplexer) => "A one-shot router dispatches on a call argument. Its case values route one call and are not claimed as guest opcodes.".into(),
        Some(Role::Other) => "A dispatch site is not a cursor-advancing loop. Its case values are not claimed as guest opcodes.".into(),
        None if roles.limited() => "A dispatch site was not classified: the classification work limit was reached. Its case values are not claimed as guest opcodes.".into(),
        None => "A dispatch site has no structural classification. Its case values are not claimed as guest opcodes.".into(),
    }
}

/// Handlers `static_handlers` recovered, after the opcode-claim gate.
pub(super) struct Gated {
    pub(super) handlers: Vec<Value>,
    pub(super) withheld: usize,
    pub(super) unknowns: Vec<String>,
}

/// The opcode-claim gate: a pure post-filter on recovered handlers. It keeps
/// a switch case only when that switch is a classified interpreter-candidate
/// site, and a table entry only when the region dispatches through that
/// table (`t[op](...)`, `t[op].call(...)`) at an interpreter-candidate site.
/// It never adds a handler and never feeds recovery, tier or score.
pub(super) fn gate_handlers(
    source: &str,
    start: usize,
    end: usize,
    handlers: Vec<Value>,
    roles: &vm::dispatch_shape::Roles,
) -> Gated {
    use vm::dispatch_shape::Role;
    let _ = (source, start, end); // Recovery's original byte ranges remain authoritative.
    let mut kept = Vec::new();
    let mut unknowns = Vec::new();
    let mut withheld = 0;
    for handler in handlers {
        let offset = handler["source"]["byte_offset"].as_u64().unwrap_or(0) as usize;
        let verdict = if roles.meter.charge(1) {
            roles.javascript.as_ref().map_or(Ok(None), |proofs| {
                proofs.verdict(
                    offset,
                    handler.get("handler_index").is_some(),
                    handler["handler_index"].as_u64(),
                )
            })
        } else {
            Ok(None)
        };
        match verdict {
            Ok(Some(Role::InterpreterCandidate)) => kept.push(handler),
            verdict => {
                withheld += 1;
                unknowns.push(match verdict {
                    Ok(role) => withheld_reason(roles, role),
                    Err(reason) => reason.to_owned(),
                });
            }
        }
    }
    if roles.meter.exhausted() {
        withheld += kept.len();
        kept.clear();
        unknowns.push(withheld_reason(roles, None));
    }
    unknowns.sort();
    unknowns.dedup();
    Gated {
        handlers: kept,
        withheld,
        unknowns,
    }
}

#[cfg(test)]
thread_local! {
    /// Differential tests run the workspace without the opcode-claim gate.
    pub(super) static GATE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn gate_enabled() -> bool {
    #[cfg(test)]
    {
        !GATE_DISABLED.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        true
    }
}
