//! Observed claims from native WebAssembly streams: the br_table arm each
//! guest or physical dispatch row selected at an interpreter-candidate site,
//! and the callee each call_indirect row resolved, compared with the element
//! segments' claim for that table slot.
use super::{Claim, Key, Lookup, add, interpreter};
use crate::vm::{
    dispatch_shape::Roles,
    wasm_tables::{Entry, Placement, Tables},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The element segments' claim for one table slot. A slot the layout places
/// agrees or disagrees with the observed callee; a placed null slot that ran a
/// function disagrees. A slot the module fills only at run time, through a
/// relative, unresolved or passive segment or an unexpanded table, has its
/// static claim withheld, as does an entry whose function is unknown. Any
/// other slot has no static claim.
pub(super) fn indirect_static_claim(
    tables: Option<&Tables>,
    lookup: &Lookup<'_>,
    table: u32,
    slot: u64,
    callee: u64,
    site: u64,
) -> Value {
    let row = |state: &str, handler: Option<u32>, offset: Option<u64>| json!({"state":state,"opcode":slot,"handler_index":handler,"byte_offset":offset});
    let Some(tables) = tables else {
        return row("withheld", None, None);
    };
    let placed = u32::try_from(slot).ok().and_then(|slot| {
        let entries = tables.slots.get(&table)?;
        let index = entries.binary_search_by_key(&slot, |(at, _)| *at).ok()?;
        Some(entries[index].1)
    });
    let runtime = || {
        *lookup
            .runtime_filled
            .borrow_mut()
            .entry(table)
            .or_insert_with(|| {
                tables.segments_for(table).iter().any(|index| {
                    matches!(
                        tables.segments[*index].placement,
                        Placement::Relative(_) | Placement::Unresolved
                    )
                }) || tables
                    .segments
                    .iter()
                    .any(|segment| segment.placement == Placement::Passive)
            })
    };
    match placed {
        Some(Entry::Function(function)) => row(
            if u64::from(function) == callee {
                "agrees"
            } else {
                "disagrees"
            },
            Some(function),
            Some(site),
        ),
        Some(Entry::Null) => row("disagrees", None, Some(site)),
        Some(Entry::Unknown) => row("withheld", None, None),
        None if runtime() => row("withheld", None, None),
        None => json!({"state":"absent","opcode":null,"handler_index":null,"byte_offset":null}),
    }
}

/// A call_indirect row claims the callee it resolved at an exact site. A row
/// whose entry was null, out of bounds, from another instance or unresolved
/// names no callee and supplies no claim. Returns (not interpreter, no callee).
pub(super) fn indirect_rows(
    claims: &mut BTreeMap<Key, Claim>,
    roles: Option<&Roles>,
    rows: &[Value],
) -> (u64, u64) {
    let (mut unattached, mut unresolved) = (0, 0);
    for row in rows {
        let (Some(function), Some(site), Some(slot), Some(table)) = (
            row["function_index"].as_u64(),
            row["module_byte_offset"].as_u64(),
            row["slot"].as_u64(),
            row["table_index"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok()),
        ) else {
            continue;
        };
        if !interpreter(roles, site) {
            unattached += 1;
            continue;
        }
        let Some(callee) = row["callee_function_index"].as_u64() else {
            unresolved += 1;
            continue;
        };
        add(
            claims,
            (
                "native-wasm-indirect",
                Some(function),
                Some(site),
                Some(slot),
                None,
                callee,
            ),
            || Claim {
                site: json!({"function_index":function,"byte_offset":site,"line":null,"column":null}),
                attribution: "exact",
                is_default: false,
                table: Some(table),
                events: Vec::new(),
                count: 0,
                javascript: None,
            },
            &row["event"],
        );
    }
    (unattached, unresolved)
}

pub(super) fn wasm_rows(
    claims: &mut BTreeMap<Key, Claim>,
    roles: Option<&Roles>,
    stream: &'static str,
    rows: &[Value],
) -> u64 {
    let mut unattached = 0;
    for row in rows {
        let (Some(function), Some(site), Some(selector), Some(arm)) = (
            row["function_index"].as_u64(),
            row["module_byte_offset"].as_u64(),
            row["selector"].as_u64(),
            row["selected_arm"].as_u64(),
        ) else {
            continue;
        };
        if !interpreter(roles, site) {
            unattached += 1;
            continue;
        }
        let opcode = (stream == "native-guest")
            .then(|| row["opcode"].as_u64())
            .flatten();
        let is_default = row["is_default"] == true;
        add(
            claims,
            (
                stream,
                Some(function),
                Some(site),
                Some(selector),
                opcode,
                arm,
            ),
            || Claim {
                site: json!({"function_index":function,"byte_offset":site,"line":null,"column":null}),
                attribution: "exact",
                is_default,
                table: None,
                events: Vec::new(),
                count: 0,
                javascript: None,
            },
            &row["event"],
        );
    }
    unattached
}
