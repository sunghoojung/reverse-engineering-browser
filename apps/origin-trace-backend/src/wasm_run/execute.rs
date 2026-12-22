//! Compiling, instantiating and running the target under fuel slices and the
//! wall-clock deadline, and classifying how the run ended into a status and
//! phase.
use super::{
    FUEL_SLICE, MAX_MEMORIES, MAX_OBSERVED_BYTES, MAX_TABLES, PAGE, digest,
    host::{HostState, ImportFunction, ImportTrapReason, Limiter, Plan, stub_call},
    observe::{Observed, hook, install},
    request::{Limits, MemoryRead, Request, Typed, decode_hex},
    rewrite::{Scan, rewrite, scan},
    values::{encode, same, signature, type_name, value, values_match, zero},
};
use crate::error::{Error, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    ops::Range,
    time::{Duration, Instant},
};
use wasmi::{
    CompilationMode, Config, CustomFuelCosts, Engine, Extern, ExternType, Func, FuncType, Global,
    Instance, Memory, Module, Mutability, Nullable, Ref, RefType, ResumableCall, Store, Table,
    TrapCode, Val, errors::ErrorKind,
};
use wasmparser::ExternalKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Returned,
    Trap,
    ImportTrap,
    FuelExhausted,
    DeadlineExceeded,
    CallDepthExceeded,
    MemoryLimit,
    TableLimit,
    ObservationLimit,
    InstantiationFailed,
    MemoryWriteOutOfBounds,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Instantiate,
    Start,
    Prepare,
    Call,
}
struct Outcome {
    status: Status,
    phase: Phase,
    trap_kind: Option<&'static str>,
    message: String,
}
impl Outcome {
    fn new(status: Status, phase: Phase, message: impl Into<String>) -> Self {
        Self {
            status,
            phase,
            trap_kind: None,
            message: message.into(),
        }
    }
}

fn trap_kind(code: TrapCode) -> &'static str {
    match code {
        TrapCode::UnreachableCodeReached => "unreachable",
        TrapCode::MemoryOutOfBounds => "memory_out_of_bounds",
        TrapCode::TableOutOfBounds => "table_out_of_bounds",
        TrapCode::IndirectCallToNull => "indirect_call_to_null",
        TrapCode::IntegerDivisionByZero => "integer_division_by_zero",
        TrapCode::IntegerOverflow => "integer_overflow",
        TrapCode::BadConversionToInteger => "bad_conversion_to_integer",
        TrapCode::StackOverflow => "stack_overflow",
        TrapCode::BadSignature => "indirect_call_type_mismatch",
        TrapCode::OutOfFuel => "out_of_fuel",
        TrapCode::GrowthOperationLimited => "growth_limited",
        TrapCode::OutOfSystemMemory => "out_of_system_memory",
    }
}

struct Budget {
    fuel: u64,
    granted: u64,
    deadline: Instant,
}

/// Runs one function under the fuel and deadline budget. Fuel is granted a
/// slice at a time; between slices the deadline is checked, so a loop that
/// never returns ends as `deadline_exceeded` or `fuel_exhausted`.
fn drive(
    store: &mut Store<HostState>,
    func: &Func,
    args: &[Val],
    outputs: &mut [Val],
    budget: &mut Budget,
    phase: Phase,
) -> Option<Outcome> {
    let grant = |store: &mut Store<HostState>, budget: &mut Budget, required: u64| -> bool {
        let remaining = store.get_fuel().unwrap_or(0);
        let left = budget.fuel - budget.granted;
        let add = FUEL_SLICE.max(required.saturating_sub(remaining)).min(left);
        if remaining + add < required.max(1) || add == 0 && remaining == 0 {
            return false;
        }
        budget.granted += add;
        store.set_fuel(remaining + add).is_ok()
    };
    let deadline = || {
        Outcome::new(
            Status::DeadlineExceeded,
            phase,
            "The wall-clock deadline was reached; execution stopped between fuel slices or at an import call",
        )
    };
    if Instant::now() >= budget.deadline {
        return Some(deadline());
    }
    if !grant(store, budget, 1) {
        return Some(Outcome::new(
            Status::FuelExhausted,
            phase,
            "The fuel limit was reached before the call started",
        ));
    }
    let mut step = func.call_resumable(&mut *store, args, outputs);
    loop {
        match step {
            Ok(ResumableCall::Finished) => return None,
            Ok(ResumableCall::OutOfFuel(call)) => {
                if Instant::now() >= budget.deadline {
                    return Some(deadline());
                }
                if !grant(store, budget, call.required_fuel()) {
                    return Some(Outcome::new(
                        Status::FuelExhausted,
                        phase,
                        "The fuel limit was reached; execution stopped",
                    ));
                }
                step = call.resume(&mut *store, outputs);
            }
            Ok(ResumableCall::HostTrap(_)) if store.data().deadline_hit => return Some(deadline()),
            Ok(ResumableCall::HostTrap(_))
                if store.data().observed.as_ref().is_some_and(|rows| rows.full) =>
            {
                return Some(Outcome::new(
                    Status::ObservationLimit,
                    phase,
                    format!(
                        "The observed rows reached the {MAX_OBSERVED_BYTES} bytes a run keeps, so it stopped; every row before that is whole. Observe fewer sites or less memory"
                    ),
                ));
            }
            Ok(ResumableCall::HostTrap(_)) => {
                let message = match store.data().trapped {
                    Some((index, reason)) => {
                        let function = &store.data().functions[index];
                        format!(
                            "Import {}.{} (function {}) was called and {}",
                            function.module,
                            function.field,
                            function.function_index,
                            if reason == ImportTrapReason::NoStub {
                                "has no stub, so it trapped"
                            } else {
                                "exhausted its stub sequence, so it trapped"
                            }
                        )
                    }
                    None => "An import stub trapped".into(),
                };
                return Some(Outcome::new(Status::ImportTrap, phase, message));
            }
            Err(error) => return Some(classify(&error, phase, store.data())),
        }
    }
}

fn classify(error: &wasmi::Error, phase: Phase, state: &HostState) -> Outcome {
    let message = error.to_string();
    match error.as_trap_code() {
        Some(TrapCode::StackOverflow) => Outcome {
            status: Status::CallDepthExceeded,
            phase,
            trap_kind: Some("stack_overflow"),
            message,
        },
        Some(TrapCode::OutOfFuel) => Outcome::new(Status::FuelExhausted, phase, message),
        Some(TrapCode::GrowthOperationLimited) if state.limiter.table_denied > 0 => {
            Outcome::new(Status::TableLimit, phase, message)
        }
        Some(TrapCode::GrowthOperationLimited) => Outcome::new(Status::MemoryLimit, phase, message),
        Some(code) => Outcome {
            status: Status::Trap,
            phase,
            trap_kind: Some(trap_kind(code)),
            message,
        },
        None => Outcome {
            status: Status::Trap,
            phase,
            trap_kind: Some("host"),
            message,
        },
    }
}

struct Selected {
    index: u32,
    export: Option<String>,
    body: Range<usize>,
}

fn select(request: &Request, facts: &Scan) -> Result<Selected> {
    let index = match (&request.export, request.function_index) {
        (Some(name), _) => facts
            .exports
            .iter()
            .find(|(n, kind, _)| n == name && *kind == ExternalKind::Func)
            .map(|(_, _, index)| *index)
            .ok_or_else(|| Error::new(404, "The module exports no function with that name"))?,
        (None, Some(index)) => index,
        (None, None) => unreachable!("parse requires one selector"),
    };
    if index < facts.imported_functions {
        return Err(Error::bad(
            "That function index is an import, which runs only as a stub; choose a defined function",
        ));
    }
    let body = facts
        .bodies
        .get((index - facts.imported_functions) as usize)
        .cloned()
        .ok_or_else(|| Error::new(404, "The module defines no function with that index"))?;
    let export = request.export.clone().or_else(|| {
        facts
            .exports
            .iter()
            .find(|(_, kind, i)| *kind == ExternalKind::Func && *i == index)
            .map(|(name, _, _)| name.clone())
    });
    Ok(Selected {
        index,
        export,
        body,
    })
}

/// Compiles, instantiates and runs. Request errors return `Err` before any
/// module code runs; every outcome after that is part of the record. The
/// record comes with the bytes of its memory snapshot, which `persist` stores
/// beside it.
pub(super) fn execute(
    request: &Request,
    limits: Limits,
    bytes: &[u8],
    started: Instant,
) -> Result<(Value, Option<Vec<u8>>)> {
    let facts = scan(bytes)?;
    let selected = select(request, &facts)?;
    let hooked = request
        .observe
        .as_ref()
        .map(|observe| hook(bytes, &facts, observe))
        .transpose()?;
    let (executable, aliases) = rewrite(
        bytes,
        &facts,
        selected.index,
        request.run_start,
        hooked.as_ref(),
    )?;
    let mut config = Config::default();
    // Module::new validates every body, which is linear and small in memory.
    // A body is translated on its first call instead of up front: eager
    // translation takes about 25 to 30 times the module size at its peak and
    // cannot be interrupted, so a module of tens of MiB would hold gigabytes
    // past its deadline. Translation costs no fuel here, because wasmi would
    // charge a body's translation against the one fuel slice of its first
    // call, so a large body could never run. Byte copies keep wasmi's default
    // cost of one fuel per 64 bytes.
    config
        .consume_fuel(true)
        .compilation_mode(CompilationMode::LazyTranslation)
        .fuel_cost(CustomFuelCosts {
            bytes_copied_per_fuel: 64,
            fuel_per_bytes_translated: 0,
            fuel_per_bytes_validated: 0,
        })
        .set_max_recursion_depth(limits.call_depth as usize);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, &executable[..]).map_err(|error| {
        Error::protocol(format!(
            "WASM run module was rejected by the interpreter: {error}"
        ))
    })?;
    // Stubs must name a function import with exactly the declared results.
    let mut functions = Vec::new();
    let mut others = Vec::new();
    let mut matched = vec![false; request.imports.len()];
    let mut function_index = 0u32;
    for import in module.imports() {
        if let ExternType::Func(ty) = import.ty() {
            let stubs = request
                .imports
                .iter()
                .enumerate()
                .filter(|(_, s)| s.module == import.module() && s.field == import.name())
                .collect::<Vec<_>>();
            if stubs.len() > 1 {
                return Err(Error::bad(format!(
                    "Import {}.{} has more than one stub",
                    import.module(),
                    import.name()
                )));
            }
            let plan = match stubs.first() {
                None => Plan::Trap,
                Some((position, stub)) => {
                    matched[*position] = true;
                    let convert = |list: &Vec<Typed>| -> Result<Vec<Val>> {
                        let values = list.iter().map(value).collect::<Result<Vec<_>>>()?;
                        values_match(
                            &values,
                            ty.results(),
                            &format!("The stub results of {}.{}", import.module(), import.name()),
                        )?;
                        Ok(values)
                    };
                    match (&stub.results, &stub.sequence) {
                        (Some(results), _) => Plan::Results(convert(results)?),
                        (_, Some(sequence)) => Plan::Sequence(
                            sequence.iter().map(convert).collect::<Result<Vec<_>>>()?,
                        ),
                        _ => Plan::Trap,
                    }
                }
            };
            functions.push(ImportFunction {
                function_index,
                module: import.module().to_owned(),
                field: import.name().to_owned(),
                plan,
                calls: 0,
            });
            function_index += 1;
        }
    }
    if let Some(position) = matched.iter().position(|m| !m) {
        return Err(Error::bad(format!(
            "Import stub {} names no function import of this module",
            position
        )));
    }
    let deadline = started + Duration::from_millis(limits.deadline_ms);
    let mut store = Store::new(
        &engine,
        HostState {
            limiter: Limiter {
                memory_bytes: (limits.memory_pages * PAGE) as usize,
                // One more for the table of the hook, which is not the module's.
                table_elements: limits.table_elements as usize + usize::from(hooked.is_some()),
                ..Limiter::default()
            },
            functions,
            calls: Vec::new(),
            total_calls: 0,
            trapped: None,
            deadline,
            deadline_hit: false,
            observed: None,
        },
    );
    store.limiter(|state| &mut state.limiter);
    let mut budget = Budget {
        fuel: limits.fuel,
        granted: 0,
        deadline,
    };
    let mut externs = Vec::new();
    // The counts are checked before anything is created, so the outcome names
    // the limit rather than an interpreter message.
    let mut failure = if facts.memories > MAX_MEMORIES {
        Some(Outcome::new(
            Status::MemoryLimit,
            Phase::Instantiate,
            format!(
                "The module has {} memories; a run instantiates at most {MAX_MEMORIES}",
                facts.memories
            ),
        ))
    } else if facts.tables > MAX_TABLES {
        Some(Outcome::new(
            Status::TableLimit,
            Phase::Instantiate,
            format!(
                "The module has {} tables; a run instantiates at most {MAX_TABLES}",
                facts.tables
            ),
        ))
    } else {
        None
    };
    let mut function_slot = 0usize;
    let imports = if failure.is_none() {
        module.imports().collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    for import in imports {
        let label = format!("{}.{}", import.module(), import.name());
        match import.ty().clone() {
            ExternType::Func(ty) => {
                let slot = function_slot;
                function_slot += 1;
                externs.push(Extern::Func(Func::new(
                    &mut store,
                    ty,
                    move |mut caller, params, results| {
                        stub_call(caller.data_mut(), slot, params, results)
                    },
                )));
            }
            ExternType::Memory(ty) => match Memory::new(&mut store, ty) {
                Ok(memory) => {
                    others.push(json!({"kind":"memory","module":import.module(),"field":import.name(),"provided":"fresh_zeroed","minimum_pages":ty.minimum()}));
                    externs.push(Extern::Memory(memory));
                }
                Err(error) => {
                    failure = Some(memory_failure(&error, &store, &label));
                    break;
                }
            },
            ExternType::Table(ty) => {
                let init = match ty.element() {
                    RefType::Func => Ref::Func(Nullable::Null),
                    RefType::Extern => Ref::Extern(Nullable::Null),
                };
                match Table::new(&mut store, ty, init) {
                    Ok(table) => {
                        others.push(json!({"kind":"table","module":import.module(),"field":import.name(),"provided":"fresh_null","minimum_elements":ty.minimum()}));
                        externs.push(Extern::Table(table));
                    }
                    Err(error) => {
                        failure = Some(memory_failure(&error, &store, &label));
                        break;
                    }
                }
            }
            ExternType::Global(ty) => {
                others.push(json!({"kind":"global","module":import.module(),"field":import.name(),"provided":"zero","type":type_name(&ty.content()),"mutable":ty.mutability() == Mutability::Var}));
                externs.push(Extern::Global(Global::new(
                    &mut store,
                    zero(&ty.content()),
                    ty.mutability(),
                )));
            }
        }
    }
    let instance = match failure {
        Some(outcome) => Err(outcome),
        None => Instance::new(&mut store, &module, &externs)
            .map_err(|error| instantiation_failure(&error, &store)),
    };
    // Validation and instantiation cannot be interrupted; validation is linear
    // in the module, and instantiation is bounded by the element and
    // constant-expression caps. A deadline that passed during them is
    // reported as such, before any function is called.
    let instance = match instance {
        Ok(_) if Instant::now() >= deadline => Err(Outcome::new(
            Status::DeadlineExceeded,
            Phase::Instantiate,
            "The deadline passed while the module was compiled and instantiated; no function was called",
        )),
        other => other,
    };
    let mut outcome = None;
    let mut results = None;
    let mut function_type = None;
    let mut memory = None;
    let mut start_ran = false;
    match instance {
        Err(failed) => outcome = Some(failed),
        Ok(instance) => {
            let target = instance
                .get_func(&store, &aliases.target)
                .ok_or_else(|| Error::new(500, "WASM run target alias is missing"))?;
            let ty: FuncType = target.ty(&store);
            // Arguments are checked before the start function, so a refused
            // request never runs module code.
            let args = request.args.iter().map(value).collect::<Result<Vec<_>>>()?;
            values_match(&args, ty.params(), "The arguments")?;
            function_type =
                Some(json!({"params":signature(ty.params()),"results":signature(ty.results())}));
            memory = aliases
                .memory
                .as_ref()
                .and_then(|name| instance.get_memory(&store, name));
            if let (Some(name), Some(observe)) = (&aliases.hook, &request.observe) {
                let table = instance
                    .get_table(&store, name)
                    .ok_or_else(|| Error::new(500, "WASM run hook alias is missing"))?;
                install(&mut store, &table)?;
                let held = memory.as_ref().map(|memory| memory.data_size(&store));
                store.data_mut().observed =
                    Some(Observed::new(observe, aliases.memory.clone().zip(held))?);
            }
            if let Some(name) = &aliases.start {
                let start = instance
                    .get_func(&store, name)
                    .ok_or_else(|| Error::new(500, "WASM run start alias is missing"))?;
                start_ran = true;
                outcome = drive(&mut store, &start, &[], &mut [], &mut budget, Phase::Start);
            }
            if outcome.is_none() {
                for (index, write) in request.memory_writes.iter().enumerate() {
                    let data = decode_hex(&write.hex, "A memory write")?;
                    let fits = memory.as_ref().is_some_and(|m| {
                        usize::try_from(write.offset)
                            .is_ok_and(|offset| m.write(&mut store, offset, &data).is_ok())
                    });
                    if !fits {
                        outcome = Some(Outcome::new(
                            Status::MemoryWriteOutOfBounds,
                            Phase::Prepare,
                            format!(
                                "Memory write {index} does not fit memory 0; the function was not called"
                            ),
                        ));
                        break;
                    }
                }
            }
            if outcome.is_none() {
                let mut outputs = ty.results().iter().map(zero).collect::<Vec<_>>();
                outcome = drive(
                    &mut store,
                    &target,
                    &args,
                    &mut outputs,
                    &mut budget,
                    Phase::Call,
                );
                if outcome.is_none() {
                    results = Some(outputs.iter().map(encode).collect::<Vec<_>>());
                }
            }
        }
    }
    let outcome = outcome
        .unwrap_or_else(|| Outcome::new(Status::Returned, Phase::Call, "The function returned"));
    // The bytes a run's reads cover are kept once, as the merged ranges of
    // memory 0 they span, so reading one region many times, or a large one,
    // costs that memory once and never a copy per read. Each read carries the
    // SHA-256 of its own bytes.
    let data = memory.as_ref().map(|memory| memory.data(&store));
    let covered = |read: &MemoryRead| {
        let data = data?;
        let end = read.offset.checked_add(read.length)?;
        (end <= data.len() as u64).then(|| &data[read.offset as usize..end as usize])
    };
    let reads = request
        .memory_reads
        .iter()
        .map(|read| {
            let (status, sha256) = match (data, covered(read)) {
                (None, _) => ("no_memory", None),
                (Some(_), None) => ("out_of_bounds", None),
                (Some(_), Some(bytes)) => ("read", Some(digest(bytes))),
            };
            json!({"offset":read.offset,"length":read.length,"status":status,"sha256":sha256})
        })
        .collect::<Vec<_>>();
    let mut spans = request
        .memory_reads
        .iter()
        .filter(|read| covered(read).is_some())
        .map(|read| (read.offset, read.offset + read.length))
        .collect::<Vec<_>>();
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let observed = store.data().observed.as_ref();
    let kept = observed.is_some_and(|rows| !rows.rows().is_empty());
    let snapshot = (!merged.is_empty() || kept).then(|| {
        let data = data.unwrap_or_default();
        let mut bytes = Vec::new();
        let ranges = merged
            .iter()
            .map(|&(start, end)| {
                let at = bytes.len();
                bytes.extend_from_slice(&data[start as usize..end as usize]);
                json!({"offset":start,"length":end - start,"at":at})
            })
            .collect::<Vec<_>>();
        // The observed rows follow the memory, as one more read.
        let at = bytes.len();
        bytes.extend_from_slice(observed.map_or(&[], Observed::rows));
        (ranges, bytes, at)
    });
    let observed = observed
        .zip(hooked.as_ref())
        .zip(request.observe.as_ref())
        .map(|((rows, hooked), observe)| {
            let at = snapshot.as_ref().map_or(0, |(_, _, at)| *at);
            rows.record(hooked, observe, request.memory_reads.len(), at)
        });
    let expectation = request.expect.as_ref().map(|expect| {
        let results_match = expect.results.as_ref().map(|expected| {
            results.as_ref().is_some_and(|actual: &Vec<Typed>| {
                actual.len() == expected.len()
                    && actual.iter().zip(expected).all(|(a, e)| same(a, e))
            })
        });
        let memory = expect
            .memory
            .iter()
            .map(|entry| {
                let expected = hex::decode(&entry.hex).ok();
                let actual = covered(&request.memory_reads[entry.read]);
                json!({"read":entry.read,"match":actual.is_some() && actual == expected.as_deref()})
            })
            .collect::<Vec<_>>();
        let all = results_match.unwrap_or(true)
            && memory.iter().all(|m| m["match"] == true)
            && outcome.status == Status::Returned;
        json!({"results_match":results_match,"memory":memory,"all_match":all})
    });
    let memory_snapshot = snapshot.as_ref().map(|(ranges, bytes, _)| {
        json!({"sha256":digest(bytes),"byte_size":bytes.len(),"ranges":ranges})
    });
    let state = store.data();
    let consumed = budget.granted - store.get_fuel().unwrap_or(0);
    let imports = state
        .functions
        .iter()
        .map(|f| {
            json!({"function_index":f.function_index,"module":f.module,"field":f.field,
                "stub":match f.plan { Plan::Trap => "trap", Plan::Results(_) => "results", Plan::Sequence(_) => "sequence" },
                "calls":f.calls})
        })
        .collect::<Vec<_>>();
    let import_trap = state.trapped.map(|(index, reason)| {
        let f = &state.functions[index];
        json!({"function_index":f.function_index,"module":f.module,"field":f.field,
            "reason":if reason == ImportTrapReason::NoStub { "no_stub" } else { "sequence_exhausted" }})
    });
    let record = json!({
        "outcome": {
            "status": outcome.status,
            "phase": outcome.phase,
            "trap_kind": outcome.trap_kind,
            "import": if outcome.status == Status::ImportTrap { import_trap } else { None },
            "byte_offset": null,
            "byte_offset_note": "wasmi 2.0.0 does not report the instruction offset of a trap",
            "message": outcome.message,
        },
        "function": {
            "index": selected.index,
            "export": selected.export,
            "byte_offset": selected.body.start,
            "byte_end": selected.body.end,
            "type": function_type,
        },
        "start_function": {
            "index": facts.start,
            "ran": start_ran,
        },
        "results": results,
        "fuel_consumed": consumed,
        "imports": imports,
        "other_imports": others,
        "import_calls": state.calls,
        "import_calls_total": state.total_calls,
        "import_calls_truncated": state.total_calls > state.calls.len() as u64,
        "memory_grow_denied": state.limiter.memory_denied,
        "table_grow_denied": state.limiter.table_denied,
        "memory_pages_after": memory.as_ref().map(|m| m.size(&store)),
        "memory_reads": reads,
        "memory_snapshot": memory_snapshot,
        "observed": observed,
        "expectation": expectation,
        "executed_module_sha256": digest(&executable),
    });
    Ok((record, snapshot.map(|(_, bytes, _)| bytes)))
}

fn memory_failure(error: &wasmi::Error, store: &Store<HostState>, label: &str) -> Outcome {
    let state = store.data();
    let status = if state.limiter.memory_denied > 0 {
        Status::MemoryLimit
    } else if state.limiter.table_denied > 0 {
        Status::TableLimit
    } else {
        Status::InstantiationFailed
    };
    Outcome::new(
        status,
        Phase::Instantiate,
        format!("Import {label} could not be provided: {error}"),
    )
}

fn instantiation_failure(error: &wasmi::Error, store: &Store<HostState>) -> Outcome {
    let state = store.data();
    let mut outcome = if state.limiter.memory_denied > 0 {
        Outcome::new(Status::MemoryLimit, Phase::Instantiate, error.to_string())
    } else if state.limiter.table_denied > 0 {
        Outcome::new(Status::TableLimit, Phase::Instantiate, error.to_string())
    } else {
        Outcome::new(
            Status::InstantiationFailed,
            Phase::Instantiate,
            error.to_string(),
        )
    };
    if let ErrorKind::TrapCode(code) = error.kind() {
        outcome.trap_kind = Some(trap_kind(*code));
    }
    outcome
}
