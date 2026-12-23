//! What one physical Wasm stream says of each artifact, folded one record at a
//! time: the first records as rows, and every record as a count at the place
//! in the module it names. Whether a module can have produced a record rests on
//! that place alone, so a count is accepted or rejected whole, and memory
//! follows the module's sites and not how often they ran.
use super::super::{MAX_SAMPLES, facts::Again};
use super::{DirectCaller, DispatchPayload, IndirectPayload, decoded, native_module::Module};
use crate::{
    error::Result,
    vm::identity::{Identity, Place, id, identity, place},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
};

/// One payload form and the part of it that a module can refuse.
pub(crate) trait Observed: Copy {
    const KIND: &'static str;
    /// What a module decides about a record, with what the counts are kept by.
    type Site: Copy + Eq + Hash;
    fn decode(event: &Value) -> Option<Self>;
    fn site(&self) -> Self::Site;
    fn admits(module: &mut Module<'_>, site: &Self::Site) -> bool;
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct DispatchSite {
    pub function: u32,
    pub offset: u32,
    pub table_count: u32,
    /// The arm the selector named, none for the default arm.
    pub arm: Option<u32>,
    caller: Option<u32>,
}

impl Observed for DispatchPayload {
    const KIND: &'static str = "wasm_dispatch_observation";
    type Site = DispatchSite;
    fn decode(event: &Value) -> Option<Self> {
        super::decode_dispatch_payload(&decoded(event, Self::KIND, &[1, 2, 3])?)
    }
    fn site(&self) -> DispatchSite {
        DispatchSite {
            function: self.function_index,
            offset: self.module_byte_offset,
            table_count: self.table_count,
            arm: (self.selector < self.table_count).then_some(self.selector),
            caller: match self.direct_caller {
                Some(DirectCaller::SameInstance(index)) => Some(index),
                _ => None,
            },
        }
    }
    fn admits(module: &mut Module<'_>, site: &DispatchSite) -> bool {
        module
            .function(site.function)
            .is_some_and(|facts| facts.br_tables.get(&site.offset) == Some(&site.table_count))
            && site
                .caller
                .is_none_or(|index| (index as usize) < module.function_count())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct IndirectSite {
    pub function: u32,
    pub offset: u32,
    table: u32,
    callee: Option<u32>,
}

impl Observed for IndirectPayload {
    const KIND: &'static str = "wasm_indirect_observation";
    type Site = IndirectSite;
    fn decode(event: &Value) -> Option<Self> {
        super::decode_indirect_payload(&decoded(event, Self::KIND, &[1, 2])?)
    }
    fn site(&self) -> IndirectSite {
        IndirectSite {
            function: self.function_index,
            offset: self.module_byte_offset,
            table: self.table_index,
            callee: (self.resolution == "resolved").then_some(self.callee_function_index),
        }
    }
    fn admits(module: &mut Module<'_>, site: &IndirectSite) -> bool {
        site.callee
            .is_none_or(|index| (index as usize) < module.function_count())
            && module
                .function(site.function)
                .and_then(|facts| facts.call_indirects.get(&site.offset))
                .is_some_and(|(table, _)| *table == site.table)
    }
}

/// One accepted record.
#[derive(Clone, Copy)]
pub(crate) struct Row<P> {
    pub event: Identity,
    pub time: u64,
    pub payload: P,
}

struct Kept<P: Observed> {
    /// The first records, up to the number a workspace lists.
    first: Vec<Row<P>>,
    sites: HashMap<P::Site, u64>,
}

struct Named<P: Observed> {
    /// Records of the artifact that no module could have produced.
    malformed: u64,
    places: HashMap<Place, Kept<P>>,
}

/// Every record of one stream, by the artifact it names.
pub(crate) struct Stream<P: Observed>(HashMap<u64, Named<P>>);

impl<P: Observed> Default for Stream<P> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

/// What a module accepts of a stream.
pub(crate) struct Accepted<P: Observed> {
    pub rows: Vec<Row<P>>,
    pub sites: Vec<(P::Site, u64)>,
    pub count: u64,
    pub invalid: u64,
    pub undecodable: u64,
}

fn row<P: Observed>(event: &Value) -> Option<(Place, Row<P>)> {
    let payload = P::decode(event)?;
    Some((
        place(event)?,
        Row {
            event: identity(event)?,
            time: id(&event["monotonic_time_ns"])?,
            payload,
        },
    ))
}

impl<P: Observed> Stream<P> {
    pub(crate) fn fold(&mut self, event: &Value) {
        let Some(artifact) = id(&event["artifact_id"]) else {
            return;
        };
        let named = self.0.entry(artifact).or_insert_with(|| Named {
            malformed: 0,
            places: HashMap::new(),
        });
        let Some((place, row)) = row::<P>(event) else {
            named.malformed += 1;
            return;
        };
        let kept = named.places.entry(place).or_insert_with(|| Kept {
            first: Vec::new(),
            sites: HashMap::new(),
        });
        *kept.sites.entry(row.payload.site()).or_default() += 1;
        if kept.first.len() < MAX_SAMPLES {
            kept.first.push(row);
        }
    }

    /// The records of `artifact` that its module can have produced. Without a
    /// module none can be checked and all are undecodable.
    pub(crate) fn accepted(
        &self,
        artifact: &Value,
        module: Option<&mut Module<'_>>,
        again: &Again,
    ) -> Result<Accepted<P>> {
        let mut output = Accepted {
            rows: Vec::new(),
            sites: Vec::new(),
            count: 0,
            invalid: 0,
            undecodable: 0,
        };
        let Some((key, named)) =
            id(&artifact["artifact_id"]).and_then(|key| Some((key, self.0.get(&key)?)))
        else {
            return Ok(output);
        };
        let everything = named.malformed
            + named
                .places
                .values()
                .flat_map(|kept| kept.sites.values())
                .sum::<u64>();
        let Some(module) = module else {
            output.undecodable = everything;
            return Ok(output);
        };
        let own = place(artifact);
        if let Some(kept) = own.and_then(|own| named.places.get(&own)) {
            let mut refused = HashSet::new();
            for (site, count) in &kept.sites {
                if P::admits(module, site) {
                    output.count += count;
                    output.sites.push((*site, *count));
                } else {
                    refused.insert(*site);
                }
            }
            output.rows = kept
                .first
                .iter()
                .filter(|row| !refused.contains(&row.payload.site()))
                .copied()
                .collect();
            // Refused records took places among the first that accepted ones
            // after them have. The store has those, so it is read for them.
            if output.rows.len() < MAX_SAMPLES && (output.rows.len() as u64) < output.count {
                output.rows = again.first(P::KIND, |event, _| {
                    let (place, row) = row::<P>(event)?;
                    (id(&event["artifact_id"]) == Some(key)
                        && Some(place) == own
                        && !refused.contains(&row.payload.site()))
                    .then_some(row)
                })?;
            }
        }
        output.invalid = everything - output.count;
        Ok(output)
    }
}
