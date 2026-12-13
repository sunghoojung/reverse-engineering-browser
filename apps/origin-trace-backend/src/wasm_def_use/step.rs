//! One instruction's effect on the simulation: control structure,
//! branches, calls, throws and every operator without a control effect.
use super::{EdgeKind, Incoming, NONE, NodeKind, Sim, Stop, TryCatch, Value, Via};
use crate::wasm_stack::{self, Callee, Clause, Effect, Kind, Test};
use wasmparser::Operator;

fn classify(op: &Operator<'_>) -> NodeKind {
    match op {
        Operator::I32Const { .. }
        | Operator::I64Const { .. }
        | Operator::F32Const { .. }
        | Operator::F64Const { .. }
        | Operator::V128Const { .. }
        | Operator::RefNull { .. }
        | Operator::RefFunc { .. } => return NodeKind::Const,
        _ => {}
    }
    let mnemonic = crate::wasm::mnemonic(op);
    if mnemonic.contains(".atomic") {
        if mnemonic.contains(".load") && !mnemonic.contains("rmw") {
            NodeKind::Load
        } else if mnemonic.contains(".store") && !mnemonic.contains("rmw") {
            NodeKind::Store
        } else {
            NodeKind::Atomic
        }
    } else if mnemonic.contains(".load") {
        NodeKind::Load
    } else if mnemonic.contains(".store") {
        NodeKind::Store
    } else if mnemonic.starts_with("memory.") || mnemonic == "data_drop" {
        NodeKind::Memory
    } else if mnemonic.starts_with("table.") || mnemonic == "elem_drop" {
        NodeKind::Table
    } else {
        NodeKind::Operation
    }
}

fn const_bits(op: &Operator<'_>) -> u64 {
    match op {
        Operator::I32Const { value } => *value as i64 as u64,
        Operator::I64Const { value } => *value as u64,
        Operator::F32Const { value } => value.bits() as u64,
        Operator::F64Const { value } => value.bits(),
        _ => 0,
    }
}

impl Sim<'_, '_> {
    /// A block boundary, call, fence or memory operation: no store or
    /// `global.set` before it stands for a load or `global.get` after it.
    fn clear_store(&mut self) {
        self.facts.clear();
        self.globals.clear();
    }

    /// Simulates one instruction. Returns true at the function's final `end`.
    pub(super) fn step(
        &mut self,
        op: &Operator<'_>,
        offset: u32,
        index: u32,
    ) -> std::result::Result<bool, Stop> {
        let effect = wasm_stack::effect(op);
        // Code no declared path reaches creates no node: its values cannot
        // feed a slice and its calls cannot be reported as sinks. Structure
        // is still tracked so the frames stay aligned with the bytes.
        if !self.reachable && !effect.is_structure() {
            return Ok(false);
        }
        match effect {
            Effect::Unreachable => self.clear_store(),
            Effect::Open {
                kind,
                block_type,
                catches,
            } => {
                self.clear_store();
                if kind == Kind::If && self.reachable {
                    let condition = self.pop(offset);
                    self.selector(index, &[], condition);
                }
                let catches = self.clauses(catches, offset)?;
                self.push_frame(kind, offset, index, block_type)?;
                let frame = self.control.len() - 1;
                match kind {
                    Kind::Loop => {
                        self.loops.push(index);
                        self.enter_loop(offset, index);
                    }
                    Kind::Try | Kind::TryTable => {
                        self.control[frame].state.catches = catches;
                        if self.reachable {
                            self.open_tries.push(frame);
                        }
                    }
                    _ => {}
                }
            }
            Effect::Else => {
                self.clear_store();
                if !self.control.accepts(&effect) {
                    return Err(Stop::Unsupported("An else without its if".to_owned()));
                }
                let position = self.control.len() - 1;
                if self.reachable {
                    let height = self.control[position].height();
                    let results = self.control[position].results;
                    let values = self.top_at(height, results);
                    let values = values.into_iter().map(|v| self.materialize(v)).collect();
                    let locals = self.snapshot(position);
                    self.control[position].state.then_end = Some(Incoming {
                        via: Via::ThenEnd,
                        via_offset: offset,
                        values,
                        locals,
                    });
                }
                let height = self.control[position].height();
                self.stack.truncate(height);
                let params = self.control[position].state.param_values.clone();
                self.stack.extend(params);
                self.restore_locals(position);
                self.reachable = self.control[position].state.reachable_at_entry;
                self.control.enter_arm(Kind::Else);
            }
            Effect::End => {
                self.clear_store();
                if self.control.len() == 1 {
                    let results = self.control[0].results;
                    let mut node = NONE;
                    if self.reachable {
                        self.note_leftover(0, results, offset);
                        let values = self.top_at(0, results);
                        self.record(index, &values);
                        node = self.returns(offset, index, &values);
                    }
                    self.instruction_nodes[index as usize] = node;
                    self.control.pop();
                    return Ok(true);
                }
                if self.control.is_empty() {
                    return Err(Stop::Unsupported("An end without a block".to_owned()));
                }
                self.close(offset, index);
            }
            Effect::Branch {
                depth,
                conditional: false,
            } => {
                self.clear_store();
                if let Some(target) = self.control.target(depth) {
                    let arity = self.control[target].branch_arity();
                    let values = self.top(arity);
                    self.record(index, &values);
                }
                self.branch(depth, Via::Br, offset, index);
            }
            Effect::Branch {
                depth,
                conditional: true,
            } => {
                self.clear_store();
                let condition = self.pop(offset);
                let carried = self.carried(depth);
                self.selector(index, &carried, condition);
                self.branch(depth, Via::BrIf, offset, index);
            }
            Effect::BrTable(targets) => {
                self.clear_store();
                let selector = self.pop(offset);
                let carried = self.carried(targets.default());
                self.selector(index, &carried, selector);
                let mut depths: Vec<u32> = Vec::new();
                for target in targets.targets() {
                    let depth = target
                        .map_err(|e| Stop::Unsupported(format!("A br_table target ({e})")))?;
                    depths.push(depth);
                }
                depths.push(targets.default());
                depths.sort_unstable();
                depths.dedup();
                self.tick(depths.len() as u64);
                for depth in depths {
                    if self.interrupted {
                        break;
                    }
                    self.branch(depth, Via::BrTable, offset, index);
                }
            }
            Effect::Return => {
                self.clear_store();
                if self.reachable {
                    let results = self.control[0].results;
                    let values = self.top(results);
                    self.record(index, &values);
                    let node = self.returns(offset, index, &values);
                    self.instruction_nodes[index as usize] = node;
                }
            }
            Effect::Call { callee, tail } => {
                self.clear_store();
                self.call(callee, tail, offset, index)?;
            }
            Effect::Catch { tag } => {
                self.clear_store();
                if !self.control.accepts(&effect) {
                    return Err(Stop::Unsupported("A catch without its try".to_owned()));
                }
                let position = self.control.len() - 1;
                if self.reachable {
                    let height = self.control[position].height();
                    let results = self.control[position].results;
                    let values = self.top_at(height, results);
                    let values = values.into_iter().map(|v| self.materialize(v)).collect();
                    let locals = self.snapshot(position);
                    let path = Incoming {
                        via: Via::Fallthrough,
                        via_offset: offset,
                        values,
                        locals,
                    };
                    self.control[position].state.incoming.push(path);
                }
                self.close_try_body(position);
                let height = self.control[position].height();
                self.stack.truncate(height);
                self.restore_locals(position);
                self.reachable = self.control[position].state.reachable_at_entry;
                if self.reachable {
                    for (local, phi) in self.catch_phis(position) {
                        self.write_local(local, Value::of(phi), offset);
                    }
                }
                let (tag, count) = match tag {
                    Some(tag) => (
                        tag,
                        self.module.types.tag_params(tag).ok_or_else(|| {
                            Stop::Unsupported(format!("A catch of undeclared tag {tag}"))
                        })?,
                    ),
                    None => (NONE, 0),
                };
                let live = self.reachable;
                let values = self.exception_values(offset, index, tag, count, live);
                self.stack.extend(values);
                self.control.enter_arm(Kind::Catch);
            }
            Effect::Delegate { .. } => {
                self.clear_store();
                if !self.control.accepts(&effect) {
                    return Err(Stop::Unsupported("A delegate without its try".to_owned()));
                }
                self.close(offset, index);
            }
            Effect::Throw { tag: Some(tag) } => {
                self.clear_store();
                let count =
                    self.module.types.tag_params(tag).ok_or_else(|| {
                        Stop::Unsupported(format!("A throw of undeclared tag {tag}"))
                    })?;
                let args = self.pop_n(count, offset);
                self.consume(NodeKind::Throw, index, tag, 0, &args, |_| {
                    EdgeKind::Argument
                });
            }
            Effect::Throw { tag: None } => {
                self.clear_store();
                let value = self.pop(offset);
                self.consume(NodeKind::Throw, index, NONE, 0, &[value], |_| {
                    EdgeKind::Argument
                });
            }
            Effect::Rethrow { .. } => self.clear_store(),
            Effect::BrOn { depth, test } => {
                self.clear_store();
                let reference = self.pop(offset);
                let node = self.consume(NodeKind::Operation, index, NONE, 0, &[reference], |_| {
                    EdgeKind::Operand
                });
                self.nodes[node as usize].results = 1;
                let derived = Value::of(node);
                let Some(target) = self.control.target(depth) else {
                    self.omissions.push(format!(
                        "A branch at byte 0x{offset:x} names a label past the open frames; its values are not followed."
                    ));
                    return Ok(false);
                };
                let arity = self.control[target].branch_arity();
                let null = test == Test::Null;
                if self.reachable {
                    let mut values = self.top(if null { arity } else { arity.saturating_sub(1) });
                    if !null {
                        values.push(derived);
                    }
                    self.branch_to(target, values, Via::BrOn, offset, index);
                }
                if test != Test::NonNull {
                    self.stack.push(derived);
                }
            }
            Effect::Switching => return Err(Self::switching(op)),
            Effect::Plain => self.plain(op, offset, index)?,
        }
        if effect.ends_path() {
            self.unreachable();
        }
        Ok(false)
    }

    fn switching(op: &Operator<'_>) -> Stop {
        Stop::Unsupported(format!(
            "The stack-switching operator {}",
            crate::wasm::mnemonic(op)
        ))
    }

    /// A `try_table`'s catch clauses, resolved against the frames around it.
    /// A clause past the open frames is noted and not followed.
    fn clauses(
        &mut self,
        catches: &[wasmparser::Catch],
        offset: u32,
    ) -> std::result::Result<Vec<TryCatch>, Stop> {
        let mut clauses = Vec::new();
        for catch in catches {
            let clause = Clause::of(catch, &self.module.types, &self.control);
            let Some(target) = clause.target else {
                self.omissions.push(format!(
                    "A try_table catch at byte 0x{offset:x} names a label past the open frames; it is not followed."
                ));
                continue;
            };
            // The clause's own tag decides, not the index: `NONE` is this
            // simulation's catch-all tag, and a clause naming tag index
            // u32::MAX names a tag no module can declare.
            let Some(values) = clause.values else {
                let tag = clause.tag.unwrap_or(NONE);
                return Err(Stop::Unsupported(format!(
                    "A catch of undeclared tag {tag}"
                )));
            };
            let tag = clause.tag.unwrap_or(NONE);
            clauses.push(TryCatch {
                target,
                tag,
                values,
            });
        }
        Ok(clauses)
    }

    /// A call's arguments (and its callee operand) flow into one call node.
    /// A tail call returns the callee's results, so its node feeds a `return`
    /// node at the same instruction instead of pushing them.
    fn call(
        &mut self,
        callee: Callee,
        tail: bool,
        offset: u32,
        index: u32,
    ) -> std::result::Result<(), Stop> {
        let Some((params, results)) = self.module.types.call_arity(callee) else {
            return Err(Stop::Unsupported(match callee {
                Callee::Function(function) => format!("A call to undeclared function {function}"),
                Callee::Indirect { type_index, .. } => {
                    format!("call_indirect of non-function type {type_index}")
                }
                Callee::Ref { type_index } => format!("call_ref of non-function type {type_index}"),
            }));
        };
        let node = match callee {
            Callee::Function(function) => {
                let args = self.pop_n(params, offset);
                let kind = if function < self.module.imported_functions {
                    NodeKind::ImportCall
                } else {
                    NodeKind::Call
                };
                self.consume(kind, index, function, results, &args, |_| {
                    EdgeKind::Argument
                })
            }
            Callee::Indirect { type_index, table } => {
                // The table index is the last operand, after the arguments.
                let args = self.pop_n(params + 1, offset);
                let count = params as usize;
                let node = self.consume(
                    NodeKind::CallIndirect,
                    index,
                    type_index,
                    results,
                    &args,
                    |operand| {
                        if operand == count {
                            EdgeKind::CalleeIndex
                        } else {
                            EdgeKind::Argument
                        }
                    },
                );
                self.nodes[node as usize].aux = table;
                node
            }
            Callee::Ref { type_index } => {
                let args = self.pop_n(params + 1, offset);
                let count = params as usize;
                self.consume(
                    NodeKind::CallRef,
                    index,
                    type_index,
                    results,
                    &args,
                    |operand| {
                        if operand == count {
                            EdgeKind::CalleeRef
                        } else {
                            EdgeKind::Argument
                        }
                    },
                )
            }
        };
        self.nodes[node as usize].results = results as u16;
        if tail {
            let values: Vec<Value> = (0..results).map(|result| Value { node, result }).collect();
            let height = self.stack.len().saturating_sub(results as usize);
            self.stack.truncate(height);
            self.returns(offset, index, &values);
        }
        Ok(())
    }

    /// An operator with no control effect.
    fn plain(
        &mut self,
        op: &Operator<'_>,
        offset: u32,
        index: u32,
    ) -> std::result::Result<(), Stop> {
        match op {
            Operator::Nop => {}
            Operator::LocalGet { local_index } => {
                let local = *local_index;
                if local as usize >= self.locals.len() {
                    return Err(Stop::Unsupported(format!(
                        "local.get of undeclared local {local}"
                    )));
                }
                let value = self.materialize(self.locals[local as usize]);
                self.consume(NodeKind::LocalGet, index, local, 1, &[value], |_| {
                    EdgeKind::Local
                });
            }
            Operator::LocalSet { local_index } | Operator::LocalTee { local_index } => {
                let local = *local_index;
                if local as usize >= self.locals.len() {
                    return Err(Stop::Unsupported(format!(
                        "A write to undeclared local {local}"
                    )));
                }
                let tee = matches!(op, Operator::LocalTee { .. });
                let value = self.pop(offset);
                let kind = if tee {
                    NodeKind::LocalTee
                } else {
                    NodeKind::LocalSet
                };
                let node = self.consume(kind, index, local, u32::from(tee), &[value], |_| {
                    EdgeKind::LocalSet
                });
                self.nodes[node as usize].results = 1;
                self.write_local(local, Value::of(node), offset);
            }
            Operator::GlobalGet { global_index } => {
                let node = self.consume(NodeKind::GlobalGet, index, *global_index, 1, &[], |_| {
                    EdgeKind::Operand
                });
                if let Some((value, at)) = self.globals.get(global_index).copied() {
                    self.edge(
                        value,
                        node,
                        0,
                        EdgeKind::ForwardedGlobal,
                        Via::GlobalSet,
                        at,
                    );
                }
            }
            Operator::GlobalSet { global_index } => {
                let value = self.pop(offset);
                self.consume(
                    NodeKind::GlobalSet,
                    index,
                    *global_index,
                    0,
                    &[value],
                    |_| EdgeKind::GlobalSet,
                );
                let value = self.materialize(value);
                self.globals.insert(*global_index, (value, offset));
            }
            Operator::Select | Operator::TypedSelect { .. } => {
                let args = self.pop_n(3, offset);
                self.consume(NodeKind::Select, index, NONE, 1, &args, |operand| {
                    if operand == 2 {
                        EdgeKind::Selector
                    } else {
                        EdgeKind::Operand
                    }
                });
            }
            Operator::Drop => {
                let value = self.pop(offset);
                self.consume(NodeKind::Drop, index, NONE, 0, &[value], |_| EdgeKind::Drop);
            }
            // The fence's mnemonic is `atomic_fence`, with no `.atomic`, so it
            // is matched here: it orders memory with other agents, and a store
            // before it no longer stands for a load after it.
            Operator::AtomicFence => self.facts.clear(),
            // Continuations are values, but this simulation does not follow
            // what they later resume, so stack switching stops it here.
            Operator::ContBind { .. } | Operator::ContNew { .. } => {
                return Err(Self::switching(op));
            }
            other => {
                let (params, results) = wasm_stack::plain_arity(other, &self.module.types)
                    .ok_or_else(|| {
                        Stop::Unsupported(format!("The operator {}", crate::wasm::mnemonic(other)))
                    })?;
                let kind = classify(other);
                let args = self.pop_n(params, offset);
                let address_first =
                    matches!(kind, NodeKind::Load | NodeKind::Store | NodeKind::Atomic);
                let node = self.consume(kind, index, NONE, results, &args, |operand| {
                    if address_first && operand == 0 {
                        EdgeKind::Address
                    } else if matches!(kind, NodeKind::Store | NodeKind::Atomic) {
                        EdgeKind::StoredValue
                    } else {
                        EdgeKind::Operand
                    }
                });
                match kind {
                    NodeKind::Const => {
                        let bits = const_bits(other);
                        let constant = &mut self.nodes[node as usize];
                        constant.index = bits as u32;
                        constant.aux = (bits >> 32) as u32;
                    }
                    NodeKind::Operation => {
                        if let (Operator::I32Add | Operator::I64Add, [a, b]) =
                            (other, args.as_slice())
                        {
                            let constant = |value: &Value| {
                                (value.node != NONE
                                    && self.nodes[value.node as usize].kind == NodeKind::Const)
                                    .then(|| self.nodes[value.node as usize].constant())
                            };
                            // An i32 add wraps at 32 bits, so its constant
                            // moves the displacement modulo 2^32.
                            let mask = if matches!(other, Operator::I32Add) {
                                u64::from(u32::MAX)
                            } else {
                                u64::MAX
                            };
                            if let Some(bits) = constant(b) {
                                self.adds.insert(node, (*a, bits & mask, mask));
                            } else if let Some(bits) = constant(a) {
                                self.adds.insert(node, (*b, bits & mask, mask));
                            }
                        }
                    }
                    NodeKind::Load | NodeKind::Store => {
                        self.memory_access(other, kind, node, index, offset, &args);
                    }
                    NodeKind::Atomic => self.facts.clear(),
                    NodeKind::Memory if !matches!(other, Operator::MemorySize { .. }) => {
                        self.facts.clear();
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
