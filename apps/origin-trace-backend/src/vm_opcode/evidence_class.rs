//! What a workspace's evidence proves. A guest opcode ISA needs an exact
//! sample at an interpreter-candidate arm or an owned exact-hash effect;
//! otherwise the class is the strongest static candidate. Machine state comes
//! only from effect cells.
use crate::vm;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A retained sample proves a guest ISA only when its PC units are real and
/// the opcode hits exactly one static handler. Owned exact-hash effects are
/// the other proof. Static arms, unknown PC units, and repeated selectors do not.
fn guest_opcode_isa_proven(
    samples: &[Value],
    handlers: &[Value],
    owned: Option<&Value>,
    module_roles: Option<&vm::dispatch_shape::Roles>,
) -> bool {
    // A Wasm arm proves a guest opcode only at an interpreter-candidate site.
    // Router and ordinary branch arms stay selectors whatever a sample says.
    let interpreter_arm = |handler: &Value| {
        module_roles.is_none_or(|roles| {
            handler["source"]["byte_offset"]
                .as_u64()
                .is_some_and(|offset| {
                    roles.get(offset as usize)
                        == Some(vm::dispatch_shape::Role::InterpreterCandidate)
                })
        })
    };
    let mut sites = BTreeMap::<u32, usize>::new();
    for handler in handlers {
        if let Some(opcode) = handler["opcode"].as_u64() {
            *sites.entry(opcode as u32).or_default() += 1;
        }
    }
    let sample_proves = samples.iter().any(|sample| {
        let units = sample["instruction_pointer_units"].as_str();
        if units != Some("instruction-index") && units != Some("byte-offset") {
            return false;
        }
        let Some(opcode) = sample["opcode"].as_u64().map(|value| value as u32) else {
            return false;
        };
        sites.get(&opcode).copied() == Some(1)
            && handlers.iter().any(|handler| {
                handler["opcode"].as_u64() == Some(u64::from(opcode))
                    && handler["state"] == "observed"
                    && handler["sample_count"].as_u64().unwrap_or(0) > 0
                    && interpreter_arm(handler)
            })
    });
    if sample_proves {
        return true;
    }
    let Some(declaration) = owned else {
        return false;
    };
    if !handlers
        .iter()
        .any(|handler| crate::vm_effects::unique_effect(handler).is_some())
    {
        return false;
    }
    // Byte-addressed owned programs publish an entry offset. Native owned
    // programs keep that offset null and name instruction-index units by
    // exact-hash declaration. Neither path reads an identifier out of an
    // arbitrary page script.
    let declared_model = matches!(declaration["model"].as_str(), Some("stack" | "register"));
    declared_model
        && (declaration["entry_offset"].as_u64().is_some()
            || (declaration["entry_offset"].is_null()
                && declaration["operand_endianness"].is_null()))
}

/// Effect cells are the only machine-state evidence. A null register index
/// does not invent a register file, and a stack-shaped identifier does not
/// count as an observed stack.
pub(super) fn machine_state(handlers: &[Value]) -> Option<Value> {
    let mut stack = false;
    let mut max_register: Option<u64> = None;
    for handler in handlers {
        let Some(effects) = handler.get("effects").and_then(|value| value.as_array()) else {
            continue;
        };
        for effect in effects {
            for key in ["reads", "writes"] {
                let Some(cells) = effect.get(key).and_then(|value| value.as_array()) else {
                    continue;
                };
                for cell in cells {
                    match cell["space"].as_str() {
                        Some("stack") => stack = true,
                        Some("register") => {
                            if let Some(index) = canonical_index(&cell["index"]) {
                                max_register =
                                    Some(max_register.map_or(index, |prior| prior.max(index)));
                            }
                        }
                        _ => (),
                    }
                }
            }
        }
    }
    if !stack && max_register.is_none() {
        return None;
    }
    Some(json!({
        "register_count": max_register.map(|index| index + 1),
        "stack_observed": if stack { Some(true) } else { None::<bool> },
    }))
}

fn canonical_index(value: &Value) -> Option<u64> {
    let text = value.as_str()?;
    if text == "0" {
        return Some(0);
    }
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = text.parse::<u64>().ok()?;
    (index < 65536).then_some(index)
}

pub(super) fn workspace_evidence_class(
    samples: &[Value],
    handlers: &[Value],
    owned: Option<&Value>,
    inventory: Option<&Value>,
    module_roles: Option<&vm::dispatch_shape::Roles>,
) -> Option<&'static str> {
    if guest_opcode_isa_proven(samples, handlers, owned, module_roles) {
        return Some("guest-opcode-isa");
    }
    if let Some(candidates) = inventory
        .and_then(|value| value.get("candidates"))
        .and_then(|value| value.as_array())
    {
        let class_of = |name| candidates.iter().any(|site| site["evidence_class"] == name);
        if class_of("handler-table-candidate") {
            return Some("handler-table-candidate");
        }
        if class_of("call-indirect-table") {
            return Some("call-indirect-table");
        }
        if class_of("cff-helper") {
            return Some("cff-helper");
        }
    }
    handlers
        .iter()
        .any(|handler| handler["opcode"].as_u64().is_some())
        .then_some("handler-table-candidate")
}
