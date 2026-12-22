//! Observed dispatch claims and nested guests, derived only from runtime rows
//! this workspace already retained. Static recovery and its handler rows are
//! never changed: each claim sits beside them, names the exact retained events
//! that support it, and states how it compares with the static claim.
use crate::vm::dispatch_shape::{Role, Roles};
use crate::vm::wasm_tables::Tables;
use crate::vm_opcode::Facts;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[path = "vm_opcode_observed/javascript.rs"]
mod javascript;
#[path = "vm_opcode_observed/nested.rs"]
mod nested;
#[path = "vm_opcode_observed/wasm.rs"]
mod wasm;

use javascript::{javascript_rows, javascript_site};
use nested::{javascript_nested, nested};
use wasm::{indirect_rows, indirect_static_claim, wasm_rows};

/// Event identities cited on one claim or inner guest. They are examples:
/// every supporting row stays in its runtime stream and the counts cover all
/// of them. Every claim, nested guest and inner opcode is kept; producers
/// before 2.21.0 kept 256 claims, 64 nested guests and 64 inner opcodes.
const MAX_LISTED_EVENTS: usize = 8;

pub(super) struct Inputs<'a> {
    pub runtime: &'a str,
    pub roles: Option<&'a Roles>,
    pub classification: Option<&'a Value>,
    pub handlers: &'a [Value],
    /// Opcodes recovery found that the opcode-claim gate removed.
    pub withheld: &'a BTreeSet<u32>,
    pub samples: &'a [Value],
    pub physical: &'a [Value],
    pub guest: &'a [Value],
    /// Native JavaScript dispatch rows of this artifact's script text.
    pub javascript: &'a [Value],
    /// Accepted call_indirect rows and the module's static table layout,
    /// which supplies their static slot claims.
    pub indirect: &'a [Value],
    pub tables: Option<&'a Tables>,
    /// The records the windows between two dispatches are checked against.
    pub facts: &'a Facts,
}

#[derive(Default)]
pub(super) struct Derived {
    pub claims: Vec<Value>,
    pub nested: Vec<Value>,
    pub omissions: Vec<Value>,
    pub unknowns: Vec<String>,
}

/// (stream, function, site, selector, opcode, handler). Rows that agree on
/// every field support one claim; any difference is a separate claim.
type Key = (
    &'static str,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    u64,
);

struct Claim {
    site: Value,
    attribution: &'static str,
    is_default: bool,
    /// The site's table for a call_indirect claim.
    table: Option<u32>,
    events: Vec<Value>,
    count: u64,
    /// Native JavaScript only: the claim's handler and its static claim,
    /// fixed by the site and handler span every supporting row shares.
    javascript: Option<(Value, Value)>,
}

/// Handler lookups each claim's static comparison makes, built once so a
/// comparison costs the same however many handlers and claims there are.
struct Lookup<'a> {
    /// Handlers of each opcode, in document order.
    of_opcode: HashMap<u64, Vec<&'a Value>>,
    /// The first handler of each (source byte offset, opcode).
    at_site: HashMap<(u64, u64), &'a Value>,
    /// Whether the module fills a table's slots at run time.
    runtime_filled: RefCell<HashMap<u32, bool>>,
}

impl<'a> Lookup<'a> {
    fn new(handlers: &'a [Value]) -> Self {
        let mut of_opcode = HashMap::<u64, Vec<&Value>>::new();
        let mut at_site = HashMap::new();
        for handler in handlers {
            let Some(opcode) = handler["opcode"].as_u64() else {
                continue;
            };
            of_opcode.entry(opcode).or_default().push(handler);
            if let Some(offset) = handler["source"]["byte_offset"].as_u64() {
                at_site.entry((offset, opcode)).or_insert(handler);
            }
        }
        Self {
            of_opcode,
            at_site,
            runtime_filled: RefCell::default(),
        }
    }

    fn of_opcode(&self, opcode: u64) -> &[&'a Value] {
        self.of_opcode.get(&opcode).map_or(&[], Vec::as_slice)
    }
}

fn plural(count: u64, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

fn interpreter(roles: Option<&Roles>, offset: u64) -> bool {
    roles.is_some_and(|roles| {
        usize::try_from(offset)
            .is_ok_and(|offset| roles.get(offset) == Some(Role::InterpreterCandidate))
    })
}

/// How an observed claim stands against the static claim for the same
/// opcode (JavaScript) or the same site and arm (WebAssembly). Static arms are
/// labeled by their selector, so a guest opcode observed on another arm
/// contradicts that label rather than replacing it.
fn static_claim(inputs: &Inputs<'_>, lookup: &Lookup<'_>, key: &Key, claim: &Claim) -> Value {
    let (stream, _, site, selector, opcode, handler) = *key;
    let is_default = claim.is_default;
    if stream == "native-wasm-indirect" {
        return indirect_static_claim(
            inputs.tables,
            lookup,
            claim.table.expect("call_indirect claims name a table"),
            selector.expect("call_indirect claims name a slot"),
            handler,
            site.expect("call_indirect claims name a site"),
        );
    }
    let row = |state: &str, opcode: Option<u64>, index: &Value, offset: &Value| json!({"state":state,"opcode":opcode,"handler_index":index,"byte_offset":offset});
    if stream == "dispatch-sample" {
        let opcode = opcode.expect("dispatch samples carry an opcode");
        return match lookup.of_opcode(opcode).first() {
            Some(found) => {
                // A switch case names its own case value as its handler.
                let named = found["handler_index"].as_u64().unwrap_or(opcode);
                row(
                    if named == handler {
                        "agrees"
                    } else {
                        "disagrees"
                    },
                    Some(opcode),
                    found.get("handler_index").unwrap_or(&Value::Null),
                    &found["source"]["byte_offset"],
                )
            }
            None if u32::try_from(opcode).is_ok_and(|op| inputs.withheld.contains(&op)) => {
                row("withheld", Some(opcode), &Value::Null, &Value::Null)
            }
            None => row("absent", None, &Value::Null, &Value::Null),
        };
    }
    let found = (!is_default)
        .then(|| lookup.at_site.get(&(site?, selector?)).copied())
        .flatten();
    match found {
        Some(found) => row(
            if stream == "native-guest" && opcode != selector {
                "disagrees"
            } else {
                "agrees"
            },
            selector,
            &Value::Null,
            &found["source"]["byte_offset"],
        ),
        None => row("absent", None, &Value::Null, &Value::Null),
    }
}

fn add(claims: &mut BTreeMap<Key, Claim>, key: Key, make: impl FnOnce() -> Claim, event: &Value) {
    let claim = claims.entry(key).or_insert_with(make);
    claim.count += 1;
    if claim.events.len() < MAX_LISTED_EVENTS {
        claim.events.push(event.clone());
    }
}

pub(super) fn derive(inputs: Inputs<'_>) -> Derived {
    let mut derived = Derived::default();
    let mut claims = BTreeMap::<Key, Claim>::new();
    let lookup = Lookup::new(inputs.handlers);
    // Caller reports are never observations; their rows stay as retained.
    let native = inputs
        .samples
        .iter()
        .filter(|row| row.get("provenance").is_none())
        .collect::<Vec<_>>();
    let mut unsited = 0u64;
    let mut unattached = 0u64;
    let (mut javascript_unsited, mut javascript_unkeyed) = (0u64, 0u64);
    let mut unresolved = 0u64;
    if inputs.runtime == "javascript" {
        let (other, unsited_rows, unkeyed) = javascript_rows(&mut claims, &inputs, &lookup);
        unattached += other;
        javascript_unsited = unsited_rows;
        javascript_unkeyed = unkeyed;
        match javascript_site(&inputs) {
            Some((site, attribution)) => {
                for row in native {
                    let (Some(opcode), Some(handler)) =
                        (row["opcode"].as_u64(), row["handler_index"].as_u64())
                    else {
                        continue;
                    };
                    add(
                        &mut claims,
                        ("dispatch-sample", None, None, None, Some(opcode), handler),
                        || Claim {
                            site: site.clone(),
                            attribution,
                            is_default: false,
                            table: None,
                            events: Vec::new(),
                            count: 0,
                            javascript: None,
                        },
                        &row["event"],
                    );
                }
            }
            None => unsited = native.len() as u64,
        }
    } else {
        // Wasm claims need the exact site that only native streams record.
        unsited = native.len() as u64;
        unattached += wasm_rows(&mut claims, inputs.roles, "native-guest", inputs.guest);
        unattached += wasm_rows(&mut claims, inputs.roles, "native-wasm", inputs.physical);
        let (outside, unnamed) = indirect_rows(&mut claims, inputs.roles, inputs.indirect);
        unattached += outside;
        unresolved = unnamed;
    }
    let mut disagreements = 0u64;
    for (key, mut claim) in claims {
        let (stream, _, _, selector, opcode, handler) = key;
        let (handler, comparison) = match claim.javascript.take() {
            Some(javascript) => javascript,
            None => (
                match (stream, claim.table) {
                    ("dispatch-sample", _) => {
                        json!({"kind":"handler-index","handler_index":handler})
                    }
                    (_, Some(table)) => {
                        json!({"kind":"table-entry","table_index":table,"callee_function_index":handler})
                    }
                    _ => json!({"kind":"br-table-arm","arm":handler,"is_default":claim.is_default}),
                },
                static_claim(&inputs, &lookup, &key, &claim),
            ),
        };
        disagreements += u64::from(comparison["state"] == "disagrees");
        derived.claims.push(json!({
            "stream": stream,
            "confidence": "observed",
            "site": claim.site,
            "site_attribution": claim.attribution,
            "selector": selector,
            "opcode": opcode,
            "handler": handler,
            "sample_count": claim.count,
            "events": claim.events,
            "static_claim": comparison,
        }));
    }
    if disagreements > 0 {
        derived.unknowns.push(format!(
            "{} with the static handler claim for the same opcode, arm or table slot. Both are kept; neither replaces the other.",
            plural(disagreements, "observed dispatch claim disagrees", "observed dispatch claims disagree")
        ));
    }
    if unattached > 0 {
        derived.omissions.push(json!({"reason":"observed-claims-not-interpreter","detail":format!(
            "{} at a dispatch site that is not a classified interpreter candidate. The rows stay retained and supply no observed claims.",
            plural(unattached, "retained native dispatch record is", "retained native dispatch records are")
        )}));
    }
    if unresolved > 0 {
        derived.omissions.push(json!({"reason":"observed-claims-unresolved-callee","detail":format!(
            "{} no callee in this module: the table entry was null, out of bounds, from another instance or unresolved. The rows stay retained and supply no observed claims.",
            plural(unresolved, "retained call_indirect observation names", "retained call_indirect observations name")
        )}));
    }
    if unsited > 0 {
        derived.omissions.push(json!({"reason":"observed-claims-unsited","detail":format!(
            "{} no dispatch site{}, so {} no observed claims.",
            plural(unsited, "retained dispatch sample names", "retained dispatch samples name"),
            if inputs.runtime == "javascript" { " and this artifact has no classified interpreter-candidate site" } else { "; WebAssembly claims need an exact native site" },
            if unsited == 1 { "it supplies" } else { "they supply" }
        )}));
    }
    if javascript_unsited > 0 {
        derived.omissions.push(json!({"reason":"native-js-observation-unsited","detail":format!(
            "{} no classified dispatch site of this script with its shape at its anchor. The rows stay retained and supply no observed claims.",
            plural(javascript_unsited, "retained native JavaScript dispatch record names", "retained native JavaScript dispatch records name")
        )}));
    }
    if javascript_unkeyed > 0 {
        derived.omissions.push(json!({"reason":"native-js-selector-not-integer","detail":format!(
            "{} a selector that is not an integer, so {} no opcode claim. Only the selector kind was recorded.",
            plural(javascript_unkeyed, "retained native JavaScript dispatch record has", "retained native JavaScript dispatch records have"),
            if javascript_unkeyed == 1 { "it supplies" } else { "they supply" }
        )}));
    }
    nested(&inputs, &mut derived);
    javascript_nested(&inputs, &mut derived);
    derived
}

#[cfg(test)]
#[path = "vm_opcode_observed/tests.rs"]
mod tests;
