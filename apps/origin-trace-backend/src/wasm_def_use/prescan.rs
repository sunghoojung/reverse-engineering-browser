//! The two passes before simulation: each local's last read, the live
//! locals each frame writes (so a loop's header joins exist before the back
//! edges that feed them are read), and the memory the simulation will hold,
//! refused past the budget before anything is allocated.
use super::{NONE, Sim, WHAT, bad};
use crate::error::{Code, Error, Result, check_cancelled};
use crate::wasm_stack::{self, Effect, Kind};
use std::collections::HashSet;
use wasmparser::{FunctionBody, Operator};

/// One open frame of the prescan.
struct Scanned {
    /// Instruction index of a loop, `NONE` for any other frame.
    loop_start: u32,
    kind: Kind,
    /// Locals written inside the frame that are read again.
    written: HashSet<u32>,
    /// Paths that reach the frame's merge besides falling through its end.
    incoming: u64,
    params: u32,
    results: u32,
}

/// Bytes one simulated instruction holds: its node, about two edges, its
/// rows in the instruction tables, about two recorded inputs, its share of
/// the adjacency and of the control flow graph.
const INSTRUCTION_BYTES: u64 = 20 + 2 * 20 + 13 + 2 * 8 + 2 * 4 + 2 * 2 * 4 + 16;
/// A join's node and adjacency row; each incoming edge adds `EDGE_BYTES`.
const JOIN_BYTES: u64 = 20 + 8;
const EDGE_BYTES: u64 = 20 + 8;
/// One local's entry value recorded by an open frame.
const SAVED_BYTES: u64 = 24;
/// One local carried on a stored incoming path.
const STORED_BYTES: u64 = 16;

impl Sim<'_, '_> {
    /// Whether `local` is read again after instruction `at`: a `local.get`
    /// past `at`, or past the start of the outermost loop around `at`, since
    /// a back edge reaches every instruction of its loop. Once a local is not
    /// read again it never is, so a write, join or entry value of it is dead.
    pub(super) fn live(&self, local: u32, at: u32) -> bool {
        let read = self.last_get[local as usize];
        read != NONE && read > self.loops.first().copied().unwrap_or(at)
    }

    /// Two passes before anything is simulated. The first finds each
    /// local's last read and counts the instructions. The second records
    /// which live locals each frame writes, so a loop's header joins exist
    /// before the back edges that feed them are read, and predicts the
    /// memory the simulation will hold from its instructions, joins, entry
    /// values and stored paths. A write lands in the innermost frame and a
    /// frame's set joins its parent's at `end`, so the pass costs one unit
    /// per write plus one per local a frame passes on: what the simulation's
    /// own entry values cost. A prediction over the budget refuses the body
    /// as soon as it is reached, so the prescan is bounded by it too.
    /// Returns the body's instruction count.
    pub(super) fn prescan(&mut self, function: u32, body: &FunctionBody<'_>) -> Result<u32> {
        let mut reader = body.get_operators_reader().map_err(bad)?;
        let mut index = 0u32;
        while !reader.eof() {
            if index & 4095 == 0 {
                check_cancelled(self.cancelled, WHAT)?;
            }
            if let Operator::LocalGet { local_index } = reader.read().map_err(bad)?
                && let Some(read) = self.last_get.get_mut(local_index as usize)
            {
                *read = index;
            }
            index += 1;
        }
        let count = index;
        self.predicted = u64::from(count) * INSTRUCTION_BYTES;
        let mut reader = body.get_operators_reader().map_err(bad)?;
        let mut open: Vec<Scanned> = Vec::new();
        let mut tries = 0u64;
        let mut joins = 0u64;
        let mut index = 0u32;
        while !reader.eof() {
            if index & 4095 == 0 {
                check_cancelled(self.cancelled, WHAT)?;
            }
            let op = reader.read().map_err(bad)?;
            let effect = wasm_stack::effect(&op);
            let target =
                |open: &Vec<Scanned>, depth: u32| open.len().checked_sub(depth as usize + 1);
            match effect {
                Effect::Open {
                    kind, block_type, ..
                } => {
                    let (params, results) =
                        self.module.types.block_arity(block_type).unwrap_or((0, 0));
                    if kind == Kind::Loop {
                        self.loops.push(index);
                    }
                    if matches!(kind, Kind::Try | Kind::TryTable) {
                        tries += 1;
                    }
                    open.push(Scanned {
                        loop_start: if kind == Kind::Loop { index } else { NONE },
                        kind,
                        written: HashSet::new(),
                        // An `if` also merges its other arm.
                        incoming: u64::from(kind == Kind::If),
                        params,
                        results,
                    });
                }
                Effect::Catch { .. } => {
                    if let Some(frame) = open.last_mut() {
                        frame.incoming += 1;
                    }
                }
                Effect::Branch { depth, .. } | Effect::BrOn { depth, .. } => {
                    if let Some(at) = target(&open, depth) {
                        open[at].incoming += 1;
                    }
                }
                Effect::BrTable(targets) => {
                    let mut depths: Vec<u32> = targets.targets().filter_map(|t| t.ok()).collect();
                    depths.push(targets.default());
                    depths.sort_unstable();
                    depths.dedup();
                    for depth in depths {
                        if let Some(at) = target(&open, depth) {
                            open[at].incoming += 1;
                        }
                    }
                }
                Effect::End | Effect::Delegate { .. } => {
                    if let Some(frame) = open.pop() {
                        if frame.kind == Kind::Loop {
                            self.loops.pop();
                        }
                        if matches!(frame.kind, Kind::Try | Kind::TryTable | Kind::Catch) {
                            tries = tries.saturating_sub(1);
                        }
                        let written = frame.written.len() as u64;
                        let frame_joins = if frame.loop_start != NONE {
                            written + u64::from(frame.params)
                        } else if frame.incoming >= 1 {
                            let live = frame
                                .written
                                .iter()
                                .filter(|local| self.live(**local, index))
                                .count() as u64;
                            live + u64::from(frame.results)
                        } else {
                            0
                        };
                        joins += frame_joins;
                        let paths = frame.incoming + 1;
                        self.predicted = self.predicted.saturating_add(
                            frame_joins * (JOIN_BYTES + paths * EDGE_BYTES)
                                + written * SAVED_BYTES
                                + if frame.loop_start == NONE {
                                    frame.incoming * written * STORED_BYTES
                                } else {
                                    0
                                },
                        );
                        if let Some(parent) = open.last_mut() {
                            parent.written.extend(frame.written.iter().copied());
                        }
                        if frame.loop_start != NONE {
                            let mut locals: Vec<u32> = frame.written.into_iter().collect();
                            locals.sort_unstable();
                            self.loop_writes.insert(frame.loop_start, locals);
                        }
                        self.refuse_past_budget(function, count, joins)?;
                    }
                }
                _ => {
                    if let Operator::LocalSet { local_index } | Operator::LocalTee { local_index } =
                        &op
                        && (*local_index as usize) < self.last_get.len()
                        && self.live(*local_index, index)
                        && let Some(frame) = open.last_mut()
                        && frame.written.insert(*local_index)
                    {
                        self.predicted = self
                            .predicted
                            .saturating_add(tries * STORED_BYTES + SAVED_BYTES);
                        if frame.written.len() & 4095 == 0 {
                            self.refuse_past_budget(function, count, joins)?;
                        }
                    }
                }
            }
            index += 1;
        }
        // A body that never closes its frames is malformed; the main pass
        // says so. Loops still open get their sets so their joins exist.
        while let Some(frame) = open.pop() {
            if let Some(parent) = open.last_mut() {
                parent.written.extend(frame.written.iter().copied());
            }
            if frame.loop_start != NONE {
                let mut locals: Vec<u32> = frame.written.into_iter().collect();
                locals.sort_unstable();
                self.loop_writes.insert(frame.loop_start, locals);
            }
        }
        self.loops.clear();
        self.refuse_past_budget(function, count, joins)?;
        Ok(count)
    }

    /// The one memory guard: a body whose predicted simulation exceeds what
    /// this machine can spare is refused before it allocates.
    fn refuse_past_budget(&self, function: u32, instructions: u32, joins: u64) -> Result<()> {
        if self.predicted <= self.settings.memory {
            return Ok(());
        }
        let gib = |bytes: u64| bytes as f64 / f64::from(1u32 << 30);
        Err(Error::new(
            400,
            format!(
                "Value flow of WASM function {function} would hold more than {:.1} GiB ({instructions} instructions, at least {joins} joins), past the {:.1} GiB this machine can spare for one simulation; nothing was simulated.",
                gib(self.predicted),
                gib(self.settings.memory)
            ),
        )
        .with_code(Code::ResourceLimit))
    }
}
