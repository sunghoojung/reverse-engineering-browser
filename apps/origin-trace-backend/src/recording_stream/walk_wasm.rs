//! A Wasm frame at the top of the stack: its decisions, calls, returns,
//! traps and throws.
//!
//! The frame is at an instruction ordinal. Straight-line code is crossed in
//! one piece; an instruction that takes a decision, calls, leaves or throws
//! asks the stream, and the answer moves the frame to the next ordinal.
use super::{
    cursor::Item,
    error::{Reason, Result, StreamError},
    registry::Import,
    walk::{
        Bit, CALLING, FLIGHT, FRESH, Frame, HOST, Leave, Prog, RET_BIT, Sink, TAIL, Walker, desync,
        halt_on, route,
    },
    wasm_map::{RET, WKind, WOp, WasmFn},
    words::{PROLOGUE, fn_ref, kind, symbol_width},
};

/// A `wasm_trap` or `wasm_stop` waiting at the head of the stream.
struct Halting {
    stop: bool,
    /// `None` for the function prologue.
    ordinal: Option<u32>,
}

/// Where a call lands.
enum Callee {
    Host,
    Wasm { instance: u32, function: u32 },
}

impl<'a> Walker<'a> {
    /// Takes off the stack the Wasm frames that have already returned though
    /// the stream shows nothing yet: a frame is left at its last instruction
    /// until the next word needs it. At an annotation that is not a host
    /// call's own, such a frame cannot still run: Wasm code cannot emit a
    /// record, so a record after its last instruction means it returned. No
    /// word is consumed. JavaScript frames are not settled: a run of
    /// bytecode includes calls into the runtime, which do emit records.
    pub fn settle_returned_wasm(&mut self) -> Result<()> {
        while let Some(f) = self.frames.last().copied() {
            if f.kind != super::walk::FrameKind::Wasm || f.flags & (FRESH | CALLING | FLIGHT) != 0 {
                return Ok(());
            }
            let code = self.wasm_code(&f)?;
            let stopper = code.ops[code.run_end[f.pc as usize] as usize].kind;
            if !matches!(stopper, WKind::Return | WKind::FuncEnd) {
                return Ok(());
            }
            self.pop(&mut super::walk::NoSink, Leave::Return)?;
        }
        Ok(())
    }

    pub(super) fn wasm_step<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let f = *self.frames.last().expect("a frame is on the stack");
        if f.flags & FRESH != 0 {
            return self.wasm_prologue(s, f);
        }
        if f.flags & CALLING != 0 {
            return self.wasm_calling(f);
        }
        if f.flags & FLIGHT != 0 {
            return match self.cursor.peek()? {
                Item::End => Ok(Prog::End),
                _ => Err(desync(
                    self,
                    "a frame that threw is followed by something other than unwinding",
                )),
            };
        }
        let code = self.wasm_code(&f)?;
        let halting = self.peek_halting(&f, &code)?;
        let limit = halting.as_ref().and_then(|h| h.ordinal);
        if halting.as_ref().is_some_and(|h| h.ordinal.is_none()) {
            return Err(desync(
                self,
                "a prologue stop for a frame that is past its prologue",
            ));
        }
        if limit.is_some_and(|t| t < f.pc) {
            return Err(desync(
                self,
                "a trap names an instruction the frame is already past",
            ));
        }
        let end = code.run_end[f.pc as usize];
        let stop_at = match limit {
            Some(t) if t < end => t,
            _ => end,
        };
        if stop_at > f.pc {
            halt_on!(s.run(self, &f, f.pc, stop_at));
            self.step += (stop_at - f.pc) as u64;
            let mut g = f;
            g.pc = stop_at;
            self.set_top(g);
            return Ok(Prog::Go);
        }
        if limit == Some(f.pc) {
            return self.wasm_halt(
                s,
                f,
                &code,
                halting.expect("a limit comes from a halting record"),
            );
        }
        self.wasm_stopper(s, f, &code)
    }

    /// The prologue bit, then a stop that stands at the prologue.
    fn wasm_prologue<S: Sink>(&mut self, s: &mut S, f: Frame) -> Result<Prog> {
        match self.bit()? {
            Bit::End => return Ok(Prog::End),
            Bit::Other => {
                return Err(desync(
                    self,
                    "a Wasm frame's first decision is its prologue bit",
                ));
            }
            Bit::Got(false) => return Err(desync(self, "a prologue bit is 0")),
            Bit::Got(true) => {}
        }
        let mut g = f;
        g.flags &= !FRESH;
        self.set_top(g);
        if let Item::Record(h, _) = self.cursor.peek()?
            && (h.kind == kind::WASM_TRAP || h.kind == kind::WASM_STOP)
        {
            let code = self.wasm_code(&g)?;
            if let Some(halting) = self.peek_halting(&g, &code)?
                && halting.ordinal.is_none()
            {
                return self.wasm_halt(s, g, &code, halting);
            }
        }
        Ok(Prog::Go)
    }

    /// A frame parked at a call: the return bit, once the callee is back.
    fn wasm_calling(&mut self, f: Frame) -> Result<Prog> {
        if f.flags & RET_BIT == 0 {
            return match self.cursor.peek()? {
                Item::End => Ok(Prog::End),
                _ => Err(desync(
                    self,
                    "a Wasm frame waits for a callee and meets something else",
                )),
            };
        }
        match self.bit()? {
            Bit::End => Ok(Prog::End),
            Bit::Other => Err(desync(
                self,
                "a Wasm frame waits for its call to return and meets something else",
            )),
            Bit::Got(true) => Err(desync(self, "a return bit is 1")),
            Bit::Got(false) => {
                let mut g = f;
                g.flags &= !(CALLING | HOST | RET_BIT);
                g.pc += 1;
                self.set_top(g);
                Ok(Prog::Go)
            }
        }
    }

    fn peek_halting(&mut self, f: &Frame, code: &WasmFn) -> Result<Option<Halting>> {
        let Item::Record(h, index) = self.cursor.peek()? else {
            return Ok(None);
        };
        if h.kind != kind::WASM_TRAP && h.kind != kind::WASM_STOP {
            return Ok(None);
        }
        self.cursor.peek_record(&mut self.rec)?;
        if self.rec.count != 2 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                index,
                "a trap names two words",
            ));
        }
        // The trap belongs to this frame when it names this function and
        // counts the frames this stack holds. A frame that has not yet run to
        // its end, or an outer activation of the same function, is not it.
        let (instance, function) = fn_ref(h.payload);
        let frames = self.rec.words[1];
        if (instance, function) != (f.id, f.func) || frames != self.wasm_frames as u64 {
            return Ok(None);
        }
        let word = self.rec.words[0];
        let (offset, reason) = (word as u32, (word >> 32) as u32);
        let stop = h.kind == kind::WASM_STOP;
        if (stop && !(1..=2).contains(&reason)) || false {
            return Err(StreamError::at_word(
                Reason::BadWord,
                index,
                "a stop names an unknown reason",
            ));
        }
        let ordinal = if offset == PROLOGUE {
            None
        } else {
            let at = code.ordinal(offset).ok_or_else(|| {
                desync(
                    self,
                    format!("a trap names offset {offset}, which starts no instruction"),
                )
            })?;
            // A stop at a loop header names the `loop` opcode: the stack check
            // stands after it, in front of the first instruction of the body.
            Some(if stop && code.ops[at as usize].is_loop_header() {
                at + 1
            } else {
                at
            })
        };
        Ok(Some(Halting { stop, ordinal }))
    }

    /// A trap (the instruction ran and failed) or a stop (it did not run).
    fn wasm_halt<S: Sink>(
        &mut self,
        s: &mut S,
        f: Frame,
        code: &WasmFn,
        h: Halting,
    ) -> Result<Prog> {
        if let Some(at) = h.ordinal {
            let op = code.ops[at as usize];
            if !h.stop {
                if !can_trap(op.kind) {
                    return Err(desync(self, "a trap names an instruction that cannot trap"));
                }
                if op.kind.stops() {
                    halt_on!(s.insn(self, &f));
                } else {
                    halt_on!(s.run(self, &f, f.pc, f.pc + 1));
                }
                self.step += 1;
            }
        }
        self.cursor.take_record(&mut self.rec)?;
        halt_on!(s.record(self, &self.rec));
        let mut g = f;
        g.flags |= FLIGHT;
        self.set_top(g);
        Ok(Prog::Go)
    }

    /// The frame goes to ordinal `to`, or leaves for `RET`.
    fn goto<S: Sink>(&mut self, s: &mut S, f: Frame, to: u32) -> Result<Prog> {
        if to == RET {
            return self.pop(s, Leave::Return);
        }
        let mut g = f;
        g.pc = to;
        self.set_top(g);
        Ok(Prog::Go)
    }

    fn wasm_callee_of(&mut self, f: &Frame, op: &WOp) -> Result<Callee> {
        let inst = self.reg.instance(f.id).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("instance {} was never defined", f.id),
            )
        })?;
        let imported = inst.imports.len() as u32;
        if op.a < imported {
            return Ok(match inst.imports[op.a as usize] {
                Import::Host => Callee::Host,
                Import::Wasm { instance, function } => Callee::Wasm { instance, function },
            });
        }
        Ok(Callee::Wasm {
            instance: f.id,
            function: op.a,
        })
    }

    /// The `wasm_callee` or `wasm_callee_host` record after a call through a
    /// table or a reference. `None` when the stream does not hold it yet.
    fn peek_callee(&mut self) -> Result<Option<Callee>> {
        match self.cursor.peek()? {
            Item::End => Ok(None),
            Item::Record(h, index)
                if h.kind == kind::WASM_CALLEE || h.kind == kind::WASM_CALLEE_HOST =>
            {
                self.cursor.peek_record(&mut self.rec)?;
                if self.rec.count != 0 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "a callee record names no words",
                    ));
                }
                if h.kind == kind::WASM_CALLEE_HOST {
                    if h.payload != 0 {
                        return Err(StreamError::at_word(
                            Reason::BadWord,
                            index,
                            "wasm_callee_host has a payload",
                        ));
                    }
                    return Ok(Some(Callee::Host));
                }
                let (instance, function) = fn_ref(h.payload);
                Ok(Some(Callee::Wasm { instance, function }))
            }
            _ => Err(desync(
                self,
                "a call through a table or a reference is not followed by its callee",
            )),
        }
    }

    fn wasm_stopper<S: Sink>(&mut self, s: &mut S, f: Frame, code: &WasmFn) -> Result<Prog> {
        let op = code.ops[f.pc as usize];
        match op.kind {
            WKind::If | WKind::BrIf => {
                let taken = match self.bit()? {
                    Bit::Got(b) => b,
                    Bit::End => return Ok(Prog::End),
                    Bit::Other => return Err(desync(self, "a branch finds no decision")),
                };
                halt_on!(s.insn(self, &f));
                halt_on!(s.outcome(self, &f, taken as u32));
                self.step += 1;
                let to = match (op.kind, taken) {
                    (WKind::If, true) | (WKind::BrIf, false) => f.pc + 1,
                    _ => op.a,
                };
                self.goto(s, f, to)
            }
            WKind::Br => {
                if op.b == 1 {
                    match self.bit()? {
                        Bit::Got(true) => {}
                        Bit::Got(false) => return Err(desync(self, "a loop tick is 0")),
                        Bit::End => return Ok(Prog::End),
                        Bit::Other => return Err(desync(self, "a branch to a loop finds no tick")),
                    }
                }
                halt_on!(s.insn(self, &f));
                self.step += 1;
                self.goto(s, f, op.a)
            }
            WKind::BrTable => {
                let n = op.b;
                let width = symbol_width(n);
                let index = match self.cursor.take_symbol(width)? {
                    Some(v) => v,
                    None if self.cursor.peek()? == Item::End => return Ok(Prog::End),
                    None => return Err(desync(self, "a br_table finds no decision")),
                };
                if index > n {
                    return Err(desync(
                        self,
                        format!("a br_table takes entry {index} of {n}"),
                    ));
                }
                halt_on!(s.insn(self, &f));
                halt_on!(s.outcome(self, &f, index));
                self.step += 1;
                let to = code.table_of(&op)[index as usize];
                self.goto(s, f, to)
            }
            WKind::Jump => {
                halt_on!(s.insn(self, &f));
                self.step += 1;
                self.goto(s, f, op.a)
            }
            WKind::Return | WKind::FuncEnd => {
                halt_on!(s.insn(self, &f));
                self.step += 1;
                self.pop(s, Leave::Return)
            }
            WKind::Call => {
                let callee = self.wasm_callee_of(&f, &op)?;
                self.wasm_call(s, f, callee, false)
            }
            WKind::CallIndirect | WKind::CallRef => {
                let Some(callee) = self.peek_callee()? else {
                    return Ok(Prog::End);
                };
                self.cursor.take_record(&mut self.rec)?;
                self.wasm_call(s, f, callee, false)
            }
            WKind::ReturnCall => {
                let callee = self.wasm_callee_of(&f, &op)?;
                let mark = self.cursor.mark();
                if !self.tail_reenters(&f, &callee)? {
                    self.cursor.reset(mark);
                    return Ok(Prog::End);
                }
                self.wasm_call(s, f, callee, true)
            }
            WKind::ReturnCallIndirect | WKind::ReturnCallRef => {
                let Some(callee) = self.peek_callee()? else {
                    return Ok(Prog::End);
                };
                let mark = self.cursor.mark();
                self.cursor.take_record(&mut self.rec)?;
                if !self.tail_reenters(&f, &callee)? {
                    self.cursor.reset(mark);
                    return Ok(Prog::End);
                }
                self.wasm_call(s, f, callee, true)
            }
            WKind::Throw | WKind::Rethrow | WKind::ThrowRef => {
                halt_on!(s.insn(self, &f));
                self.step += 1;
                let mut g = f;
                g.flags |= FLIGHT;
                self.set_top(g);
                Ok(Prog::Go)
            }
            WKind::Unreachable => match self.cursor.peek()? {
                Item::End => Ok(Prog::End),
                _ => Err(desync(
                    self,
                    "an unreachable instruction ran and no trap followed",
                )),
            },
            WKind::Plain | WKind::TryTable | WKind::Try | WKind::TryToCaller => {
                unreachable!("a plain instruction is never a stopper")
            }
        }
    }

    /// A tail call out of a frame the host entered appends `wasm_enter` again
    /// for the callee, because that frame's caller is still not a Wasm frame.
    /// Takes the record; `false` when the stream does not hold it yet.
    fn tail_reenters(&mut self, f: &Frame, callee: &Callee) -> Result<bool> {
        let &Callee::Wasm { instance, function } = callee else {
            return Ok(true);
        };
        if f.route != route::WASM_ENTER {
            return Ok(true);
        }
        match self.cursor.peek()? {
            Item::End => Ok(false),
            Item::Record(h, index) if h.kind == kind::WASM_ENTER => {
                self.cursor.peek_record(&mut self.rec)?;
                if self.rec.count != 1 || self.rec.words[0] > u32::MAX as u64 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "wasm_enter names one word, a caller offset",
                    ));
                }
                if fn_ref(h.payload) != (instance, function) {
                    return Err(desync(
                        self,
                        "a tail call out of a host-entered frame appends wasm_enter for another function",
                    ));
                }
                self.cursor.take_record(&mut self.rec)?;
                Ok(true)
            }
            _ => Err(desync(
                self,
                "a tail call out of a host-entered frame is not followed by wasm_enter",
            )),
        }
    }

    fn wasm_call<S: Sink>(
        &mut self,
        s: &mut S,
        f: Frame,
        callee: Callee,
        tail: bool,
    ) -> Result<Prog> {
        halt_on!(s.insn(self, &f));
        self.step += 1;
        match (callee, tail) {
            (Callee::Host, false) => {
                let mut g = f;
                g.flags |= CALLING | HOST | RET_BIT;
                self.set_top(g);
                Ok(Prog::Go)
            }
            (Callee::Host, true) => {
                // The frame is gone from V8's stack; it stays here as the
                // stand-in the host function's calls out hang from.
                let mut g = f;
                g.flags |= CALLING | HOST | TAIL;
                self.set_top(g);
                // V8 has no frame for it: it counts in no frame count.
                self.wasm_frames -= 1;
                Ok(Prog::Go)
            }
            (Callee::Wasm { instance, function }, false) => {
                let mut g = f;
                g.flags |= CALLING;
                // Every call that is not a tail call is followed by a return
                // bit when it comes back.
                g.flags |= RET_BIT;
                self.set_top(g);
                self.push_wasm(s, instance, function, route::WASM_CALL)
            }
            (Callee::Wasm { instance, function }, true) => {
                if self.pop(s, Leave::Replaced)? == Prog::Halt {
                    return Ok(Prog::Halt);
                }
                // The callee of a host-entered frame is host-entered too.
                let route = if f.route == route::WASM_ENTER {
                    route::WASM_ENTER
                } else {
                    route::WASM_TAIL
                };
                self.push_wasm(s, instance, function, route)
            }
        }
    }
}

fn can_trap(kind: WKind) -> bool {
    matches!(
        kind,
        WKind::Plain
            | WKind::TryTable
            | WKind::Try
            | WKind::TryToCaller
            | WKind::Unreachable
            | WKind::CallIndirect
            | WKind::CallRef
            | WKind::ReturnCallIndirect
            | WKind::ReturnCallRef
            | WKind::ThrowRef
    )
}
