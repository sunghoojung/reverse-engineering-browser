//! Running the fixture program: statement boundaries, breakpoints,
//! logpoints and steps.

use super::{
    BreakpointKind, Engine, FIXTURE_SCRIPT_ID,
    program::{Inst, PROGRAM, StackFrame, Val},
};
use crate::{native_debugger_pause::VALUE_TEXT_BYTES, validation};
use std::collections::BTreeMap;

impl Engine {
    /// Runs instructions until a breakpoint, a step target or the end. A
    /// boundary is checked before the instruction at the current program
    /// counter runs, so a pause reports the statement that has not run yet.
    pub(super) fn advance(&mut self) {
        // The fixture is finite; the bound only keeps a programming mistake
        // in this peer from hanging a test.
        for _ in 0..100_000 {
            let Some(frame) = self.stack.last() else {
                self.finished = true;
                return;
            };
            let depth = self.stack.len();
            let code = PROGRAM[frame.function].code;
            let Some(inst) = code.get(frame.pc) else {
                self.pop_frame(Val::Undefined);
                continue;
            };
            let line = inst.line();
            if line != 0 && self.should_pause(line, depth) {
                return;
            }
            self.execute();
        }
        self.finished = true;
        self.stack.clear();
    }

    /// Decides the boundary before an instruction. A logpoint records its
    /// message and lets the page run, as DevTools does.
    fn should_pause(&mut self, line: u32, depth: usize) -> bool {
        if self.pause_on_next {
            self.pause_on_next = false;
            self.enter_pause("pause", 0, None);
            return true;
        }
        if let Some(index) = self.matching_breakpoint(line) {
            let id = self.breakpoints[index].id;
            if let Some(message) = self.breakpoints[index].log_message.clone() {
                // A logpoint never pauses, so it never counts a hit: a hit
                // is a stop, the only thing either side can observe. The
                // message is one literal console.log argument, as the browser
                // sends it; nothing in it is interpolated.
                self.logpoints
                    .push(validation::truncate(&message, VALUE_TEXT_BYTES));
            } else {
                self.breakpoints[index].hits += 1;
                self.enter_pause("breakpoint", id, None);
                return true;
            }
        }
        match self.step {
            Some(("into", _)) => {
                self.step = None;
                self.enter_pause("step", 0, None);
                true
            }
            Some(("over", target)) if depth <= target => {
                self.step = None;
                self.enter_pause("step", 0, None);
                true
            }
            Some(("out", target)) if depth < target => {
                self.step = None;
                self.enter_pause("step", 0, None);
                true
            }
            _ => false,
        }
    }

    fn matching_breakpoint(&mut self, line: u32) -> Option<usize> {
        let candidates: Vec<usize> = self
            .breakpoints
            .iter()
            .enumerate()
            .filter(|(_, breakpoint)| {
                matches!(
                    breakpoint.kind,
                    BreakpointKind::Line | BreakpointKind::Conditional | BreakpointKind::Logpoint
                ) && breakpoint.script_id == FIXTURE_SCRIPT_ID
                    && breakpoint.line == line
            })
            .map(|(index, _)| index)
            .collect();
        for index in candidates {
            let condition = self.breakpoints[index].condition.clone();
            // A condition that throws does not pause, as in DevTools. The row
            // says that it threw.
            let hit = match condition.map(|source| self.evaluate_in_frame(0, &source, false)) {
                None => true,
                Some(Ok(value)) => value.truthy(),
                Some(Err(error)) => {
                    self.breakpoints[index]
                        .condition_error
                        .get_or_insert_with(|| format!("ReferenceError: {error}"));
                    false
                }
            };
            if hit {
                return Some(index);
            }
        }
        None
    }

    pub(super) fn execute(&mut self) {
        let Some(frame) = self.stack.last() else {
            return;
        };
        let function = frame.function;
        let pc = frame.pc;
        match &PROGRAM[function].code[pc] {
            Inst::Set { name, expr, .. } => {
                let value = self
                    .eval(expr, self.stack.len() - 1)
                    .unwrap_or(Val::Undefined);
                let frame = self.stack.last_mut().expect("frame checked above");
                frame.env.insert((*name).into(), value);
                frame.pc += 1;
            }
            Inst::IterInit { cursor, .. } => {
                let frame = self.stack.last_mut().expect("frame checked above");
                frame.env.insert((*cursor).into(), Val::Int(0));
                frame.pc += 1;
            }
            Inst::IterNext {
                cursor,
                list,
                var,
                exit,
                ..
            } => {
                let index = match self.lookup(cursor, self.stack.len() - 1) {
                    Some(Val::Int(index)) => index,
                    _ => 0,
                };
                let items = match self.lookup(list, self.stack.len() - 1) {
                    Some(Val::Arr(items)) => items,
                    _ => Vec::new(),
                };
                let frame = self.stack.last_mut().expect("frame checked above");
                match items.get(usize::try_from(index).unwrap_or(usize::MAX)) {
                    Some(item) => {
                        frame.env.insert((*var).into(), Val::Int(*item));
                        frame.env.insert((*cursor).into(), Val::Int(index + 1));
                        frame.pc += 1;
                    }
                    None => {
                        frame.env.remove(*var);
                        frame.pc = *exit;
                    }
                }
            }
            Inst::Jump { target } => {
                self.stack.last_mut().expect("frame checked above").pc = *target;
            }
            Inst::Call {
                function: callee,
                args,
                ..
            } => {
                let depth = self.stack.len() - 1;
                let values: Vec<Val> = args
                    .iter()
                    .map(|name| self.lookup(name, depth).unwrap_or(Val::Undefined))
                    .collect();
                let mut env = BTreeMap::new();
                for (name, value) in PROGRAM[*callee].params.iter().zip(values) {
                    env.insert((*name).into(), value);
                }
                self.stack.push(StackFrame {
                    function: *callee,
                    pc: 0,
                    env,
                });
            }
            Inst::Return { expr, .. } => {
                let value = self
                    .eval(expr, self.stack.len() - 1)
                    .unwrap_or(Val::Undefined);
                self.pop_frame(value);
            }
        }
    }

    fn pop_frame(&mut self, value: Val) {
        self.stack.pop();
        let Some(caller) = self.stack.last() else {
            return;
        };
        let function = caller.function;
        let pc = caller.pc;
        if let Some(Inst::Call { result, .. }) = PROGRAM[function].code.get(pc) {
            let name = (*result).into();
            let caller = self.stack.last_mut().expect("caller checked above");
            caller.env.insert(name, value);
            caller.pc += 1;
        }
    }

    pub(super) fn lookup(&self, name: &str, depth: usize) -> Option<Val> {
        self.stack
            .get(depth)
            .and_then(|frame| frame.env.get(name))
            .or_else(|| self.globals.get(name))
            .cloned()
    }
}
