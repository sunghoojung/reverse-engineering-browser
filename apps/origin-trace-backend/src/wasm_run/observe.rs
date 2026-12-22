//! Observed instructions: what a run held each time it reached a place the
//! request names.
//!
//! The interpreter has no instruction hook, so the execution copy gets one: the
//! instruction is preceded by a call through a private one-element table that
//! the runner fills with a host function. A table added after the module's own,
//! a function type after its types and a local after a function's locals shift
//! no index, so nothing else in the module changes. The call takes two numbers
//! and returns nothing, so the operand stack is as it was.
use super::{
    MAX_OBSERVED_BYTES,
    host::HostState,
    request::{MemoryRead, Observe},
    rewrite::{Scan, bad, leb},
};
use crate::{
    error::{Error, Result},
    wasm::mnemonic,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
use wasmi::{Caller, Extern, Func, FuncType, Nullable, Ref, Store, Table, Val, ValType};
use wasmparser::{BinaryReader, FunctionBody, Operator};

/// Each row begins with the site's index in the request and the number that a
/// choice at the site was about to take, both little-endian and 32 bits.
const HEAD: usize = 8;

/// `(i32, i32) -> ()`, and a table that holds one function.
pub(super) const HOOK_TYPE: [u8; 5] = [0x60, 2, 0x7f, 0x7f, 0];
pub(super) const HOOK_TABLE: [u8; 4] = [0x70, 1, 1, 1];

struct Place {
    function: u32,
    operator: String,
    chooses: bool,
}

/// The new code section, and what each site is.
pub(super) struct Hooked {
    pub(super) code: Vec<u8>,
    places: Vec<Place>,
}

/// Rows of the run, in the order they were made.
pub(super) struct Observed {
    regions: Vec<(usize, usize)>,
    memory: String,
    rows: Vec<u8>,
    pub(super) full: bool,
}

fn signed_leb(mut value: i64, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 && byte & 0x40 == 0 || value == -1 && byte & 0x40 != 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Whether the instruction takes the number of a choice from the stack.
fn chooses(operator: &Operator<'_>, facts: &Scan) -> Result<bool> {
    Ok(match operator {
        Operator::BrTable { .. } | Operator::BrIf { .. } | Operator::If { .. } => true,
        Operator::CallIndirect { table_index, .. }
        | Operator::ReturnCallIndirect { table_index, .. } => {
            if facts.wide_tables.contains(table_index) {
                return Err(Error::bad(
                    "An observed call_indirect uses a table with 64-bit indexes, which a run cannot observe",
                ));
            }
            true
        }
        _ => false,
    })
}

/// The code section with a call to the hook before each named instruction.
pub(super) fn hook(bytes: &[u8], facts: &Scan, observe: &Observe) -> Result<Hooked> {
    let mut wanted = BTreeMap::new();
    for (index, site) in observe.sites.iter().enumerate() {
        if wanted.insert(*site, index).is_some() {
            return Err(Error::bad(format!("Byte {site} is observed twice")));
        }
    }
    let mut places: Vec<Option<Place>> = observe.sites.iter().map(|_| None).collect();
    let mut code = Vec::new();
    leb(facts.bodies.len() as u64, &mut code);
    for (position, range) in facts.bodies.iter().enumerate() {
        let original = &bytes[range.clone()];
        if wanted
            .range(range.start as u64..range.end as u64)
            .next()
            .is_none()
        {
            leb(original.len() as u64, &mut code);
            code.extend_from_slice(original);
            continue;
        }
        let function = facts.imported_functions + position as u32;
        let body = FunctionBody::new(BinaryReader::new(original, range.start));
        // One more local holds the number of a choice while the hook is given it.
        let mut locals = body.get_locals_reader().map_err(bad)?;
        let groups = locals.get_count();
        let first = locals.original_position();
        let mut held = *facts
            .parameters
            .get(position)
            .ok_or_else(|| Error::protocol("WASM run module function type is missing"))?;
        for _ in 0..groups {
            held = held.saturating_add(locals.read().map_err(bad)?.0);
        }
        let mut operators = body.get_operators_reader().map_err(bad)?;
        let mut copied = operators.original_position();
        let mut out = Vec::new();
        leb(u64::from(groups) + 1, &mut out);
        out.extend_from_slice(&bytes[first..copied]);
        out.extend_from_slice(&[1, 0x7f]);
        while !operators.eof() {
            let (operator, offset) = operators.read_with_offset().map_err(bad)?;
            let Some(&index) = wanted.get(&(offset as u64)) else {
                continue;
            };
            out.extend_from_slice(&bytes[copied..offset]);
            copied = offset;
            let chooses = chooses(&operator, facts)?;
            if chooses {
                out.push(0x22); // local.tee: the number stays on the stack
                leb(u64::from(held), &mut out);
            }
            out.push(0x41); // i32.const
            signed_leb(index as i64, &mut out);
            if chooses {
                out.push(0x20); // local.get
                leb(u64::from(held), &mut out);
            } else {
                out.extend_from_slice(&[0x41, 0]);
            }
            out.extend_from_slice(&[0x41, 0, 0x11]); // call_indirect of element 0
            leb(u64::from(facts.types), &mut out);
            leb(u64::from(facts.tables), &mut out);
            places[index] = Some(Place {
                function,
                operator: mnemonic(&operator),
                chooses,
            });
        }
        out.extend_from_slice(&bytes[copied..range.end]);
        leb(out.len() as u64, &mut code);
        code.extend_from_slice(&out);
    }
    let places = places
        .into_iter()
        .zip(&observe.sites)
        .map(|(place, site)| {
            place.ok_or_else(|| {
                Error::bad(format!(
                    "No instruction of this module begins at byte {site}"
                ))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Hooked { code, places })
}

/// How many parameters a function type has.
pub(super) fn parameters(ty: &wasmparser::SubType) -> u32 {
    match &ty.composite_type.inner {
        wasmparser::CompositeInnerType::Func(ty) => ty.params().len() as u32,
        _ => 0,
    }
}

impl Observed {
    /// Checks that memory 0 holds every region before any module code runs.
    /// A memory never shrinks, so they then stay readable.
    pub(super) fn new(observe: &Observe, memory: Option<(String, usize)>) -> Result<Self> {
        let size = memory.as_ref().map_or(0, |(_, size)| *size as u64);
        let mut row = HEAD as u64;
        for MemoryRead { offset, length } in &observe.memory {
            if offset.checked_add(*length).is_none_or(|end| end > size) {
                return Err(Error::bad(format!(
                    "Observed memory at {offset}, {length} bytes, does not fit memory 0; nothing ran"
                )));
            }
            row += length;
        }
        if row > MAX_OBSERVED_BYTES as u64 {
            return Err(Error::bad(
                "One row of the observed memory is over what a run keeps; nothing ran",
            ));
        }
        Ok(Self {
            regions: observe
                .memory
                .iter()
                .map(|region| (region.offset as usize, region.length as usize))
                .collect(),
            memory: memory.map(|(name, _)| name).unwrap_or_default(),
            rows: Vec::new(),
            full: false,
        })
    }

    pub(super) fn row_bytes(&self) -> usize {
        HEAD + self.regions.iter().map(|(_, length)| length).sum::<usize>()
    }

    pub(super) fn rows(&self) -> &[u8] {
        &self.rows
    }

    /// What the record says of the rows. `read` is the index that reads them.
    pub(super) fn record(
        &self,
        hooked: &Hooked,
        observe: &Observe,
        read: usize,
        at: usize,
    ) -> Value {
        json!({
            "read": read,
            "at": at,
            "rows": self.rows.len() / self.row_bytes(),
            "row_bytes": self.row_bytes(),
            "length": self.rows.len(),
            "sha256": super::digest(&self.rows),
            "complete": !self.full,
            "sites": hooked.places.iter().zip(&observe.sites).map(|(place, site)| json!({
                "byte_offset": site,
                "function_index": place.function,
                "operator": place.operator,
                "chooses": place.chooses,
            })).collect::<Vec<_>>(),
        })
    }
}

/// Puts the hook where the execution copy calls it.
pub(super) fn install(store: &mut Store<HostState>, table: &Table) -> Result<()> {
    let hook = Func::new(
        &mut *store,
        FuncType::new([ValType::I32, ValType::I32], []),
        |caller, parameters, _| observed(caller, parameters),
    );
    table
        .set(&mut *store, 0, Ref::from(Nullable::Val(hook)))
        .map_err(|_| Error::new(500, "The observation hook could not be placed"))
}

fn observed(
    mut caller: Caller<'_, HostState>,
    parameters: &[Val],
) -> std::result::Result<(), wasmi::Error> {
    if Instant::now() >= caller.data().deadline {
        caller.data_mut().deadline_hit = true;
        return Err(wasmi::Error::new("Origin Trace run deadline reached"));
    }
    let Some(mut observed) = caller.data_mut().observed.take() else {
        return Ok(());
    };
    let row = observed.row_bytes();
    if observed.rows.len() + row > MAX_OBSERVED_BYTES {
        observed.full = true;
    } else {
        for value in parameters {
            let number = value.i32().unwrap_or_default();
            observed.rows.extend_from_slice(&number.to_le_bytes());
        }
        if !observed.regions.is_empty()
            && let Some(Extern::Memory(memory)) = caller.get_export(&observed.memory)
        {
            let data = memory.data(&caller);
            for &(offset, length) in &observed.regions {
                observed
                    .rows
                    .extend_from_slice(&data[offset..offset + length]);
            }
        }
    }
    let full = observed.full;
    caller.data_mut().observed = Some(observed);
    if full {
        return Err(wasmi::Error::new("Origin Trace run observed all it keeps"));
    }
    Ok(())
}
