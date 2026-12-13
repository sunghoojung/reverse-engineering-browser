//! The peer's model of one attached instance: the validated module's
//! functions and memories, the attachment identity, the dispatch sample budget
//! and window that page script and live calls share, the observation rows, and
//! the bounded interpreter a call runs in.
use super::{
    DISPATCH_BUDGET, LAST_SAMPLE_INDEX, MAX_ARGS, MAX_FUNCTIONS, MAX_MEMORY_PAGES,
    MAX_MODULE_BYTES, MAX_NAME_BYTES, NumType, OBSERVATION_WINDOW, SAMPLE_WINDOW,
    SAMPLES_PER_FUNCTION, STEP_LIMIT, Source, Status, Val,
    body::{Ctrl, CtrlKind, Run, branch, parse_body, pop, signature},
    dec, num_name, numeric,
};
use serde_json::{Value, json};
use std::time::Instant;
use wasmparser::{CompositeInnerType, Encoding, ExternalKind, Parser, Payload, TypeRef};

#[derive(Clone, Debug)]
pub(super) enum Inst {
    LocalGet(u32),
    I32Const(u32),
    I64Const(u64),
    I32Add,
    I64Add,
    Unreachable,
    Block(Option<NumType>),
    Loop(Option<NumType>),
    End,
    Br(u32),
    BrTable {
        labels: Vec<u32>,
        default: u32,
        offset: u32,
    },
}

pub(super) struct Func {
    params: Vec<NumType>,
    results: Vec<NumType>,
    pub(super) locals: Vec<NumType>,
    pub(super) export_name: Option<String>,
    pub(super) ops: Vec<Inst>,
    pub(super) block_end: Vec<Option<usize>>,
    /// False when the body is not in the closed operator set. A call is refused
    /// before entry rather than half-executed.
    pub(super) executable: bool,
    imported: bool,
}

pub(super) struct Memory {
    pub(super) name: Option<String>,
    pub(super) bytes: Vec<u8>,
    pub(super) shared: bool,
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub instance_id: u64,
    pub document_token_high: u64,
    pub document_token_low: u64,
    pub document_epoch: u64,
}

pub(super) struct Outcome<'a> {
    pub(super) action: &'a str,
    pub(super) identity: (u64, u64, u64, u64),
    pub(super) status: Status,
    pub(super) entered: bool,
    pub(super) recorded: &'a Recorded,
    pub(super) memory: Value,
    pub(super) results: Value,
    pub(super) export: Value,
    pub(super) function_index: Value,
}

pub(super) struct Recorded {
    pub(super) samples: Vec<u32>,
    pub(super) gap: bool,
}

pub struct Engine {
    module: Vec<u8>,
    pub(super) functions: Vec<Func>,
    pub(super) memories: Vec<Memory>,
    pub(super) attachment: Attachment,
    detached: bool,
    /// Every sample this attachment kept; the next sample's ordinal.
    samples_used: u32,
    pub(super) gaps: u32,
    /// The open window's start, or none before the first record.
    pub(super) window_started: Option<Instant>,
    pub(super) window_samples: u32,
    /// Samples of each function in the open window, by function index.
    window_function_samples: Vec<u32>,
    pub(super) observations: Vec<Value>,
    commands: u64,
    entries: u64,
    pub(super) writes: u64,
    br_table_function: Option<u32>,
}

impl Engine {
    pub fn load(bytes: &[u8], attachment: Attachment) -> std::result::Result<Self, String> {
        if bytes.len() > MAX_MODULE_BYTES {
            return Err("module exceeds this peer's 64 KiB bound".into());
        }
        if attachment.instance_id == 0 || attachment.document_epoch == 0 {
            return Err("attachment identity must be nonzero".into());
        }
        // An invalid module is not attached. Executing it could return a value
        // the binary does not define.
        wasmparser::Validator::new()
            .validate_all(bytes)
            .map_err(|error| error.to_string())?;
        let mut signatures = Vec::new();
        let mut functions = Vec::new();
        let mut memories = Vec::new();
        let mut imported_functions = 0usize;
        let mut defined = 0usize;
        let mut saw_code = 0usize;
        for payload in Parser::new(0).parse_all(bytes) {
            let payload = payload.map_err(|error| error.to_string())?;
            match payload {
                Payload::Version {
                    num: 1,
                    encoding: Encoding::Module,
                    ..
                } => {}
                Payload::Version { .. } => {
                    return Err("only a core wasm v1 module can be attached".into());
                }
                Payload::TypeSection(reader) => {
                    for group in reader {
                        let group = group.map_err(|error| error.to_string())?;
                        for ty in group.types() {
                            let CompositeInnerType::Func(function) = &ty.composite_type.inner
                            else {
                                return Err("non-function types are not executed".into());
                            };
                            let mut params = Vec::new();
                            let mut numeric_only = true;
                            for ty in function.params() {
                                match numeric(*ty) {
                                    Some(ty) => params.push(ty),
                                    None => numeric_only = false,
                                }
                            }
                            let mut results = Vec::new();
                            for ty in function.results() {
                                match numeric(*ty) {
                                    Some(ty) => results.push(ty),
                                    None => numeric_only = false,
                                }
                            }
                            if !numeric_only || params.len() > MAX_ARGS || results.len() > MAX_ARGS
                            {
                                params.clear();
                                results.clear();
                            }
                            signatures.push((params, results, numeric_only));
                        }
                    }
                }
                Payload::ImportSection(reader) => {
                    for import in reader {
                        let import = import.map_err(|error| error.to_string())?;
                        match import.ty {
                            TypeRef::Func(index) => {
                                let (params, results, _numeric) = signature(&signatures, index)?;
                                functions.push(Func {
                                    params,
                                    results,
                                    locals: Vec::new(),
                                    export_name: None,
                                    ops: Vec::new(),
                                    block_end: Vec::new(),
                                    executable: false,
                                    imported: true,
                                });
                                imported_functions += 1;
                            }
                            TypeRef::Memory(_) => {
                                return Err(
                                    "imported memory is not this peer's linear memory".into()
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Payload::FunctionSection(reader) => {
                    for index in reader {
                        let index = index.map_err(|error| error.to_string())?;
                        let (params, results, numeric) = signature(&signatures, index)?;
                        functions.push(Func {
                            params: params.clone(),
                            results: results.clone(),
                            locals: params.clone(),
                            export_name: None,
                            ops: Vec::new(),
                            block_end: Vec::new(),
                            executable: numeric
                                && params.len() <= MAX_ARGS
                                && results.len() <= MAX_ARGS,
                            imported: false,
                        });
                        defined += 1;
                    }
                }
                Payload::MemorySection(reader) => {
                    for memory in reader {
                        let memory = memory.map_err(|error| error.to_string())?;
                        if memory.shared || memory.memory64 {
                            return Err(
                                "shared and memory64 memories are refused, not sliced".into()
                            );
                        }
                        if memory.page_size_log2.is_some_and(|log| log != 16) {
                            return Err("custom memory page sizes are not sliced".into());
                        }
                        if memory.initial > MAX_MEMORY_PAGES {
                            return Err("memory exceeds this peer's 1 MiB bound".into());
                        }
                        let len = usize::try_from(memory.initial * 65_536)
                            .map_err(|_| "memory length overflow".to_owned())?;
                        memories.push(Memory {
                            name: None,
                            bytes: vec![0; len],
                            shared: false,
                        });
                    }
                }
                Payload::ExportSection(reader) => {
                    for export in reader {
                        let export = export.map_err(|error| error.to_string())?;
                        if export.name.len() > MAX_NAME_BYTES || export.name.is_empty() {
                            return Err("export name is empty or longer than 64 bytes".into());
                        }
                        match export.kind {
                            ExternalKind::Func => {
                                let func =
                                    functions.get_mut(export.index as usize).ok_or_else(|| {
                                        "export function index is out of range".to_owned()
                                    })?;
                                if func.export_name.is_some() {
                                    return Err("duplicate function export".into());
                                }
                                func.export_name = Some(export.name.to_owned());
                            }
                            ExternalKind::Memory => {
                                let memory =
                                    memories.get_mut(export.index as usize).ok_or_else(|| {
                                        "export memory index is out of range".to_owned()
                                    })?;
                                if memory.name.is_some() {
                                    return Err("duplicate memory export".into());
                                }
                                memory.name = Some(export.name.to_owned());
                            }
                            _ => {}
                        }
                    }
                }
                Payload::CodeSectionEntry(body) => {
                    let index = imported_functions + saw_code;
                    saw_code += 1;
                    let func = functions
                        .get_mut(index)
                        .ok_or_else(|| "code entry has no function".to_owned())?;
                    parse_body(func, &body, bytes).map_err(|error| error.to_string())?;
                }
                Payload::StartSection { .. } => {
                    return Err("this peer does not run a start function".into());
                }
                Payload::DataSection(reader) => {
                    if reader.count() > 0 {
                        return Err("this peer does not apply data segments".into());
                    }
                }
                Payload::End(_) => {}
                _ => {}
            }
        }
        if functions.len() > MAX_FUNCTIONS {
            return Err("too many functions for this peer".into());
        }
        if memories.len() > 16 {
            return Err("too many memories for this peer".into());
        }
        if saw_code != defined {
            return Err("function and code counts disagree".into());
        }
        let br_table_function = functions.iter().enumerate().find_map(|(index, func)| {
            func.ops
                .iter()
                .any(|op| matches!(op, Inst::BrTable { .. }))
                .then_some(u32::try_from(index).ok())
                .flatten()
        });
        let function_count = functions.len();
        Ok(Self {
            module: bytes.to_vec(),
            functions,
            memories,
            attachment,
            detached: false,
            samples_used: 0,
            gaps: 0,
            window_started: None,
            window_samples: 0,
            window_function_samples: vec![0; function_count],
            observations: Vec::new(),
            commands: 0,
            entries: 0,
            writes: 0,
            br_table_function,
        })
    }

    pub fn br_table_function(&self) -> Option<u32> {
        self.br_table_function
    }
    pub fn byte_at(&self, offset: u32) -> Option<u8> {
        self.module.get(offset as usize).copied()
    }
    pub fn commands(&self) -> u64 {
        self.commands
    }
    pub fn entries(&self) -> u64 {
        self.entries
    }
    pub fn writes(&self) -> u64 {
        self.writes
    }
    pub fn samples_used(&self) -> u32 {
        self.samples_used
    }
    pub fn memory(&self, name: &str) -> Option<Vec<u8>> {
        self.memories
            .iter()
            .find(|memory| memory.name.as_deref() == Some(name))
            .map(|memory| memory.bytes.clone())
    }
    pub fn navigate(&mut self) {
        match self.attachment.document_epoch.checked_add(1) {
            Some(epoch) => self.attachment.document_epoch = epoch,
            None => self.detached = true,
        }
    }
    /// Runs the function the way page script would: same body, same budget,
    /// observations tagged `page_script`. Not an HTTP operation.
    pub fn run_page_script(&mut self, function_index: u32, args: &[Val]) {
        let _ = self.call(function_index, args, Source::PageScript);
    }

    pub(super) fn note_command(&mut self) {
        self.commands = self.commands.saturating_add(1);
    }

    pub(super) fn admit(&self, instance: u64, high: u64, low: u64, epoch: u64) -> Option<Status> {
        if self.detached {
            return Some(Status::Unavailable);
        }
        if high != self.attachment.document_token_high
            || low != self.attachment.document_token_low
            || epoch != self.attachment.document_epoch
        {
            return Some(Status::StaleDocument);
        }
        if instance != self.attachment.instance_id {
            return Some(Status::InstanceMismatch);
        }
        None
    }

    fn record(
        &mut self,
        source: Source,
        function_index: u32,
        offset: u32,
        selector: u32,
        table_count: u32,
    ) -> Recorded {
        let identity = self.attachment.clone();
        let now = Instant::now();
        if self
            .window_started
            .is_none_or(|started| now.duration_since(started) >= SAMPLE_WINDOW)
        {
            self.window_started = Some(now);
            self.window_samples = 0;
            self.window_function_samples.fill(0);
        }
        let function_samples = self
            .window_function_samples
            .get(function_index as usize)
            .copied()
            .unwrap_or(0);
        // A full window wins, as in the renderer, which checks it before the
        // per-function allowance.
        let refusal =
            if self.window_samples >= DISPATCH_BUDGET || self.samples_used > LAST_SAMPLE_INDEX {
                Some("native_wasm_dispatch_budget_incomplete")
            } else if function_samples >= SAMPLES_PER_FUNCTION {
                Some("native_wasm_dispatch_function_budget_incomplete")
            } else {
                None
            };
        if let Some(reason) = refusal {
            self.gaps = self.gaps.saturating_add(1);
            self.push_observation(json!({
                "source": source.as_str(),
                "kind": "gap",
                "reason": reason,
                "instance_id": dec(identity.instance_id),
                "document_token_high": dec(identity.document_token_high),
                "document_token_low": dec(identity.document_token_low),
                "document_epoch": dec(identity.document_epoch),
                "function_index": function_index,
                "module_byte_offset": offset,
                "selector": selector,
                "table_count": table_count,
                "sample_index": Value::Null,
            }));
            return Recorded {
                samples: Vec::new(),
                gap: true,
            };
        }
        let sample = self.samples_used;
        self.samples_used += 1;
        self.window_samples += 1;
        if let Some(count) = self
            .window_function_samples
            .get_mut(function_index as usize)
        {
            *count += 1;
        }
        self.push_observation(json!({
            "source": source.as_str(),
            "kind": "sample",
            "reason": Value::Null,
            "instance_id": dec(identity.instance_id),
            "document_token_high": dec(identity.document_token_high),
            "document_token_low": dec(identity.document_token_low),
            "document_epoch": dec(identity.document_epoch),
            "function_index": function_index,
            "module_byte_offset": offset,
            "selector": selector,
            "table_count": table_count,
            "sample_index": sample,
        }));
        Recorded {
            samples: vec![sample],
            gap: false,
        }
    }

    fn push_observation(&mut self, value: Value) {
        // The counters above stay exact. The retained log is the newest rows.
        if self.observations.len() == OBSERVATION_WINDOW {
            self.observations.remove(0);
        }
        self.observations.push(value);
    }

    pub(super) fn state_json(&self) -> Value {
        let mut exports = Vec::new();
        let mut functions = Vec::new();
        for (index, func) in self.functions.iter().enumerate() {
            let params = func
                .params
                .iter()
                .copied()
                .map(num_name)
                .collect::<Vec<_>>();
            let results = func
                .results
                .iter()
                .copied()
                .map(num_name)
                .collect::<Vec<_>>();
            if let Some(name) = &func.export_name {
                exports.push(json!({
                    "name": name,
                    "kind": "function",
                    "params": params,
                    "results": results,
                }));
            }
            functions.push(json!({
                "index": index,
                "params": func.params.iter().copied().map(num_name).collect::<Vec<_>>(),
                "results": func.results.iter().copied().map(num_name).collect::<Vec<_>>(),
                "export": func.export_name,
            }));
        }
        let mut memories = Vec::new();
        for memory in &self.memories {
            let Some(name) = &memory.name else {
                continue;
            };
            exports.push(json!({
                "name": name,
                "kind": "memory",
                "params": [],
                "results": [],
            }));
            memories.push(json!({
                "name": name,
                "byte_length": memory.bytes.len(),
                "shared": memory.shared,
            }));
        }
        json!({
            "protocol_version": 1,
            "availability": "ready",
            "reason": Value::Null,
            "budget": DISPATCH_BUDGET,
            "dispatch_samples_used": self.samples_used,
            "dispatch_gaps": self.gaps,
            "observations_truncated": (self.samples_used as usize)
                .saturating_add(self.gaps as usize)
                > self.observations.len(),
            "observations": self.observations,
            "attachments": [{
                "instance_id": dec(self.attachment.instance_id),
                "document_token_high": dec(self.attachment.document_token_high),
                "document_token_low": dec(self.attachment.document_token_low),
                "document_epoch": dec(self.attachment.document_epoch),
                "memories": memories,
                "exports": exports,
                "functions": functions,
            }],
        })
    }

    pub(super) fn outcome(&self, fields: Outcome<'_>) -> Value {
        json!({
            "protocol_version": 1,
            "action": fields.action,
            "status": fields.status.as_str(),
            "entered": fields.entered,
            "instance_id": dec(fields.identity.0),
            "document_token_high": dec(fields.identity.1),
            "document_token_low": dec(fields.identity.2),
            "document_epoch": dec(fields.identity.3),
            "samples_consumed": fields.recorded.samples.len(),
            "sample_indexes": fields.recorded.samples,
            "budget_gap": fields.recorded.gap,
            "memory": fields.memory,
            "results": fields.results,
            "export": fields.export,
            "function_index": fields.function_index,
        })
    }

    pub(super) fn refusal(
        &self,
        action: &str,
        identity: (u64, u64, u64, u64),
        status: Status,
    ) -> Value {
        let recorded = empty_record();
        self.outcome(Outcome {
            action,
            identity,
            status,
            entered: false,
            recorded: &recorded,
            memory: Value::Null,
            results: Value::Null,
            export: Value::Null,
            function_index: Value::Null,
        })
    }

    pub(super) fn call(
        &mut self,
        function_index: u32,
        args: &[Val],
        source: Source,
    ) -> (Status, bool, Option<Vec<Val>>, Recorded) {
        let Some(func) = self.functions.get(function_index as usize) else {
            return (Status::UnknownFunction, false, None, empty_record());
        };
        if func.imported || !func.executable {
            return (Status::Unsupported, false, None, empty_record());
        }
        // The type is the function's declared signature. A mismatch returns
        // before the body, so a br_table in that body cannot spend a sample.
        let mismatch = func.params.len() != args.len()
            || func
                .params
                .iter()
                .zip(args.iter())
                .any(|(expected, value)| *expected != value.ty());
        if mismatch {
            return (Status::SignatureMismatch, false, None, empty_record());
        }
        let mut locals = func
            .locals
            .iter()
            .copied()
            .map(Val::zero)
            .collect::<Vec<_>>();
        let ops = func.ops.clone();
        let ends = func.block_end.clone();
        let results = func.results.clone();
        self.entries = self.entries.saturating_add(1);
        for (slot, value) in locals.iter_mut().zip(args.iter()) {
            *slot = *value;
        }
        match self.run(function_index, source, &ops, &ends, &results, &mut locals) {
            Run::Values(values, recorded) => (Status::Ok, true, Some(values), recorded),
            Run::Status(status, recorded) => (status, true, None, recorded),
        }
    }

    fn run(
        &mut self,
        function_index: u32,
        source: Source,
        ops: &[Inst],
        ends: &[Option<usize>],
        results: &[NumType],
        locals: &mut [Val],
    ) -> Run {
        let mut stack = Vec::new();
        let mut ctrl = vec![Ctrl {
            kind: CtrlKind::Func,
            start: 0,
            end: ops.len().saturating_sub(1),
            height: 0,
            // A branch to the function produces every result, not only the
            // first. A zero-result function has an empty label.
            label: results.to_vec(),
        }];
        let mut recorded = empty_record();
        let mut ip = 0;
        let mut steps = 0u32;
        while ip < ops.len() {
            steps += 1;
            if steps > STEP_LIMIT {
                return Run::Status(Status::DidNotReturn, recorded);
            }
            match &ops[ip] {
                Inst::LocalGet(index) => {
                    let Some(value) = locals.get(*index as usize).copied() else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    stack.push(value);
                    ip += 1;
                }
                Inst::I32Const(value) => {
                    stack.push(Val::I32(*value));
                    ip += 1;
                }
                Inst::I64Const(value) => {
                    stack.push(Val::I64(*value));
                    ip += 1;
                }
                Inst::I32Add => {
                    let Some(right) = pop(&mut stack, NumType::I32) else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    let Some(left) = pop(&mut stack, NumType::I32) else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    stack.push(Val::I32(
                        (left.bits() as u32).wrapping_add(right.bits() as u32),
                    ));
                    ip += 1;
                }
                Inst::I64Add => {
                    let Some(right) = pop(&mut stack, NumType::I64) else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    let Some(left) = pop(&mut stack, NumType::I64) else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    stack.push(Val::I64(left.bits().wrapping_add(right.bits())));
                    ip += 1;
                }
                Inst::Unreachable => return Run::Status(Status::Trap, recorded),
                Inst::Block(result) | Inst::Loop(result) => {
                    let kind = if matches!(ops[ip], Inst::Loop(_)) {
                        CtrlKind::Loop
                    } else {
                        CtrlKind::Block
                    };
                    let Some(end) = ends.get(ip).copied().flatten() else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    // A value block type names the result and has no parameters.
                    // Branching to a loop uses those parameters, so the label
                    // is empty. Branching to a block uses the result.
                    let label = if kind == CtrlKind::Loop {
                        Vec::new()
                    } else {
                        (*result).into_iter().collect()
                    };
                    ctrl.push(Ctrl {
                        kind,
                        start: ip,
                        end,
                        height: stack.len(),
                        label,
                    });
                    ip += 1;
                }
                Inst::End => {
                    ctrl.pop();
                    if ctrl.is_empty() {
                        if stack.len() != results.len()
                            || stack
                                .iter()
                                .zip(results)
                                .any(|(value, ty)| value.ty() != *ty)
                        {
                            return Run::Status(Status::Unsupported, recorded);
                        }
                        return Run::Values(stack, recorded);
                    }
                    ip += 1;
                }
                Inst::Br(depth) => {
                    if !branch(*depth, &mut ctrl, &mut stack, &mut ip) {
                        return Run::Status(Status::Unsupported, recorded);
                    }
                }
                Inst::BrTable {
                    labels,
                    default,
                    offset,
                } => {
                    let Some(selector) = pop(&mut stack, NumType::I32) else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    let selector = selector.bits() as u32;
                    // The arm count was checked against the opcode immediate
                    // before entry. A count that no longer fits is not recorded
                    // as u32::MAX.
                    let Some(table_count) = u32::try_from(labels.len()).ok() else {
                        return Run::Status(Status::Unsupported, recorded);
                    };
                    let effect =
                        self.record(source, function_index, *offset, selector, table_count);
                    recorded.samples.extend(effect.samples);
                    recorded.gap |= effect.gap;
                    let depth = labels.get(selector as usize).copied().unwrap_or(*default);
                    if !branch(depth, &mut ctrl, &mut stack, &mut ip) {
                        return Run::Status(Status::Unsupported, recorded);
                    }
                }
            }
        }
        Run::Status(Status::Unsupported, recorded)
    }
}

pub(super) fn empty_record() -> Recorded {
    Recorded {
        samples: Vec::new(),
        gap: false,
    }
}
