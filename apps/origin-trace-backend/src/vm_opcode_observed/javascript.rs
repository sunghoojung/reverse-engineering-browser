//! Observed claims from native JavaScript dispatch rows and dispatch
//! samples. A row is keyed to the classified switch or indexed-call site it
//! names and to its handler, and compared with the static claim at that site;
//! a sample is attributed to a site only when one interpreter candidate exists.
use super::{Claim, Inputs, Key, Lookup, add};
use crate::vm::dispatch_shape::{JsSite, Role, Roles};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A native JavaScript handler: the value a `switch` or an if ladder selected
/// on, or the artifact byte span of the function an indexed call invoked or an
/// indexed read picked, when that function belongs to this script.
pub(super) fn javascript_handler(row: &Value) -> (Value, u64) {
    let compared = match row["shape"].as_str() {
        Some("switch") => Some("switch-case"),
        Some("compare-chain") => Some("compare-case"),
        _ => None,
    };
    if let Some(kind) = compared {
        let value = row["selector"].as_u64().expect("integer selector");
        return (json!({"kind":kind,"case_value":value}), value);
    }
    match (
        row["handler"]["byte_offset"].as_u64(),
        row["handler"]["byte_size"].as_u64(),
    ) {
        (Some(offset), Some(size)) => (
            json!({"kind":"handler-span","byte_offset":offset,"byte_size":size}),
            (offset << 32) | (offset + size),
        ),
        _ => (
            json!({"kind":"handler-span","byte_offset":null,"byte_size":null}),
            u64::MAX,
        ),
    }
}

/// The site's own static claim for an observed opcode. A switch case counts
/// only inside that switch and outside every switch nested in it; a table
/// entry agrees only when it spans the function the call invoked or the read
/// picked. Recovery names no handler for an if ladder, so it has no claim.
fn javascript_static_claim(
    inputs: &Inputs<'_>,
    lookup: &Lookup<'_>,
    site: &JsSite,
    opcode: u64,
    handler: &Value,
) -> Value {
    let row = |state: &str, opcode: Option<u64>, index: &Value, offset: &Value| json!({"state":state,"opcode":opcode,"handler_index":index,"byte_offset":offset});
    let inside = |offset: u64, start: usize, size: usize| {
        usize::try_from(offset).is_ok_and(|offset| start <= offset && offset < start + size)
    };
    let found = if handler["kind"] == "switch-case" {
        let nested = inputs.roles.map_or(&[][..], Roles::js_sites);
        lookup.of_opcode(opcode).iter().copied().find(|row| {
            row.get("handler_index").is_none()
                && row["source"]["byte_offset"].as_u64().is_some_and(|offset| {
                    inside(offset, site.byte_offset, site.byte_size)
                        && !nested.iter().any(|inner| {
                            inner.instruction == "switch"
                                && inner.byte_offset > site.byte_offset
                                && inner.byte_offset < site.byte_offset + site.byte_size
                                && inside(offset, inner.byte_offset, inner.byte_size)
                        })
                })
        })
    } else if handler["kind"] == "compare-case" {
        None
    } else {
        lookup
            .of_opcode(opcode)
            .iter()
            .copied()
            .find(|row| row["handler_index"].as_u64().is_some())
    };
    match found {
        Some(found) => {
            let agrees = handler["kind"] == "switch-case"
                || match (
                    handler["byte_offset"].as_u64(),
                    handler["byte_size"].as_u64(),
                    found["source"]["byte_offset"].as_u64(),
                    found["source"]["byte_size"].as_u64(),
                ) {
                    (Some(start), Some(size), Some(row_start), Some(row_size)) => {
                        row_start <= start && start + size <= row_start + row_size
                    }
                    _ => false,
                };
            row(
                if agrees { "agrees" } else { "disagrees" },
                Some(opcode),
                found.get("handler_index").unwrap_or(&Value::Null),
                &found["source"]["byte_offset"],
            )
        }
        None if u32::try_from(opcode).is_ok_and(|op| inputs.withheld.contains(&op)) => {
            row("withheld", Some(opcode), &Value::Null, &Value::Null)
        }
        None => row("absent", None, &Value::Null, &Value::Null),
    }
}

/// The classified site a native JavaScript row names: the same anchor and
/// the same probe shape.
pub(super) fn native_js_site<'r>(roles: Option<&'r Roles>, row: &Value) -> Option<&'r JsSite> {
    let site = roles?.js_anchor(usize::try_from(row["anchor_offset"].as_u64()?).ok()?)?;
    (site.shape() == row["shape"].as_str()).then_some(site)
}

/// The site of `row`, by the anchor the row was recorded at: a self call has
/// one for every read that feeds it.
pub(super) fn javascript_site_json(site: &JsSite, row: &Value) -> Value {
    json!({"function_index":null,"byte_offset":site.byte_offset,"line":site.line,"column":site.column,"anchor_offset":row["anchor_offset"]})
}

/// Native JavaScript claims at exact interpreter-candidate sites. Returns
/// rows at other sites, rows at no classified site, and rows whose selector
/// is not an integer, each counted rather than dropped.
pub(super) fn javascript_rows(
    claims: &mut BTreeMap<Key, Claim>,
    inputs: &Inputs<'_>,
    lookup: &Lookup<'_>,
) -> (u64, u64, u64) {
    let (mut unattached, mut unsited, mut unkeyed) = (0, 0, 0);
    for row in inputs.javascript {
        let Some(site) = native_js_site(inputs.roles, row) else {
            unsited += 1;
            continue;
        };
        if site.role != Role::InterpreterCandidate {
            unattached += 1;
            continue;
        }
        let Some(selector) = row["selector"].as_u64() else {
            unkeyed += 1;
            continue;
        };
        let (handler, handler_key) = javascript_handler(row);
        let anchor = row["anchor_offset"].as_u64();
        add(
            claims,
            (
                "native-js",
                None,
                anchor,
                Some(selector),
                Some(selector),
                handler_key,
            ),
            || {
                let comparison = javascript_static_claim(inputs, lookup, site, selector, &handler);
                Claim {
                    site: javascript_site_json(site, row),
                    attribution: "exact",
                    is_default: false,
                    table: None,
                    events: Vec::new(),
                    count: 0,
                    javascript: Some((handler, comparison)),
                }
            },
            &row["event"],
        );
    }
    (unattached, unsited, unkeyed)
}

/// A JavaScript dispatch sample names its interpreter artifact, not a site.
/// It is attributed to a site only when the complete classification has
/// exactly one interpreter candidate; otherwise it stays artifact-scoped.
pub(super) fn javascript_site(inputs: &Inputs<'_>) -> Option<(Value, &'static str)> {
    let classification = inputs.classification?;
    let roles = inputs.roles?;
    let candidates = classification["role_counts"]["interpreter-candidate"].as_u64()?;
    if candidates == 0 {
        return None;
    }
    let complete = !roles.limited()
        && classification["omissions"].as_array().is_some_and(|rows| {
            rows.iter()
                .all(|row| row["reason"] == "handler-binding-unproven")
        });
    let sole = (candidates == 1 && complete)
        .then(|| {
            classification["sites"]
                .as_array()?
                .iter()
                .find(|site| site["role"] == "interpreter-candidate")
        })
        .flatten();
    Some(match sole {
        Some(site) => (
            json!({
                "function_index": null,
                "byte_offset": site["location"]["byte_offset"],
                "line": site["location"]["line"],
                "column": site["location"]["column"],
            }),
            "sole-interpreter-candidate",
        ),
        None => (Value::Null, "artifact"),
    })
}
