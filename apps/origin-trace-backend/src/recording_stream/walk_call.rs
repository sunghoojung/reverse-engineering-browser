//! Frames coming and going: calls out of a frame, pushes, pops, and the
//! records of an exception that walks the stack.
use super::{
    cursor::Item,
    error::{Reason, Result, StreamError},
    js_code::JClass,
    walk::{
        CALLING, EMITTED, FLIGHT, FRESH, Frame, FrameKind, HOST, Leave, Micro, Prog, RET_BIT, Sink,
        TAIL, Walker, desync, halt_on, route,
    },
    walk_js::Goal,
    wasm_map::{RET, WKind},
    words::{NO_CALLER, fn_ref, kind, symbol_width},
};

/// A call that starts a frame, read from the stream and not yet taken.
#[derive(Clone, Copy, Debug)]
pub(super) enum Callout {
    Js {
        route: u8,
        function: u32,
        caller: u32,
        wide: bool,
    },
    Wasm {
        instance: u32,
        function: u32,
        caller: u32,
    },
}

impl<'a> Walker<'a> {
    pub(super) fn peek_callout(&mut self, item: Item) -> Result<Option<Callout>> {
        Ok(match item {
            Item::Entry(e) => Some(Callout::Js {
                route: e.route,
                function: e.function,
                caller: e.caller,
                wide: false,
            }),
            Item::Record(h, index) if h.kind == kind::JS_ENTRY_WIDE => {
                self.cursor.peek_record(&mut self.rec)?;
                if self.rec.count != 2 || h.payload > 3 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "js_entry_wide names two words and a route of 0 to 3",
                    ));
                }
                let (function, caller) = (self.rec.words[0], self.rec.words[1]);
                if function < (1 << 28) || function > u32::MAX as u64 || caller > u32::MAX as u64 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "js_entry_wide holds a function number below 2^28 or a wide caller",
                    ));
                }
                Some(Callout::Js {
                    route: h.payload as u8,
                    function: function as u32,
                    caller: caller as u32,
                    wide: true,
                })
            }
            Item::Record(h, index) if h.kind == kind::WASM_ENTER => {
                self.cursor.peek_record(&mut self.rec)?;
                if self.rec.count != 1 || self.rec.words[0] > u32::MAX as u64 {
                    return Err(StreamError::at_word(
                        Reason::BadWord,
                        index,
                        "wasm_enter names one word, a caller offset",
                    ));
                }
                let (instance, function) = fn_ref(h.payload);
                Some(Callout::Wasm {
                    instance,
                    function,
                    caller: self.rec.words[0] as u32,
                })
            }
            _ => None,
        })
    }

    /// Whether a call-out belongs to a frame that stands for a tail-called
    /// host function. Anything else that comes is the frame below's.
    pub(super) fn stand_in_owns(&mut self, item: Item) -> Result<bool> {
        Ok(match self.peek_callout(item)? {
            Some(Callout::Js { route, .. }) => route == route::HOST || route == route::WASM,
            Some(Callout::Wasm { caller, .. }) => caller == NO_CALLER,
            None => match item {
                Item::Record(h, _) => {
                    !matches!(
                        h.kind,
                        kind::JS_SWITCH
                            | kind::WASM_CALLEE
                            | kind::WASM_CALLEE_HOST
                            | kind::WASM_TRAP
                    ) && !super::walk::is_annotation(h.kind)
                }
                _ => false,
            },
        } || matches!(item, Item::End))
    }

    pub(super) fn push_js<S: Sink>(&mut self, s: &mut S, route: u8, function: u32) -> Result<Prog> {
        let frame = Frame {
            kind: FrameKind::Js,
            flags: 0,
            route,
            id: function,
            func: 0,
            pc: 0,
            realm: self.last_realm,
        };
        if !self.realm_named {
            return Err(StreamError::at(
                Reason::Inconsistent,
                self.cursor.pos(),
                "a JavaScript entry stands before any js_realm",
            ));
        }
        // A function that was never defined is found before it is entered.
        self.js_code(&frame)?;
        let caller = self.frames.last().copied();
        self.frames.push(frame);
        halt_on!(s.enter(self, caller.as_ref(), &frame));
        Ok(Prog::Go)
    }

    pub(super) fn push_wasm<S: Sink>(
        &mut self,
        s: &mut S,
        instance: u32,
        function: u32,
        route: u8,
    ) -> Result<Prog> {
        let frame = Frame {
            kind: FrameKind::Wasm,
            flags: FRESH,
            route,
            id: instance,
            func: function,
            pc: 0,
            realm: 0,
        };
        self.wasm_code(&frame)?;
        let caller = self.frames.last().copied();
        self.frames.push(frame);
        self.wasm_frames += 1;
        halt_on!(s.enter(self, caller.as_ref(), &frame));
        Ok(Prog::Go)
    }

    /// Removes the top frame. A Wasm caller reads its return bit next.
    pub(super) fn pop<S: Sink>(&mut self, s: &mut S, how: Leave) -> Result<Prog> {
        let frame = self.frames.pop().expect("a frame is on the stack");
        if frame.kind == FrameKind::Wasm {
            self.wasm_frames -= 1;
        }
        halt_on!(s.leave(self, &frame, how));
        Ok(Prog::Go)
    }

    /// A call that starts a frame: the top frame is brought to the bytecode it
    /// calls from, then the callee is pushed.
    /// Which way a call from `at` reaches `top`, the frame on the stack.
    ///
    /// A return is not recorded, so `top` may be a callee that has returned
    /// and whose own caller is the frame the call names. A call needs no
    /// decision to be made by `top` only when `at` is a bytecode it reaches;
    /// a bytecode that jumps or returns makes no call, and one `top` is
    /// already past was not its. In the remaining case both readings agree
    /// with the stream, and the nearer frame is taken: the stream holds no
    /// more, so the count of such calls is kept and the verdict reports it.
    fn caller_goal(&mut self, top: &Frame, at: u32) -> Result<Goal> {
        if at == NO_CALLER {
            return Ok(Goal::Free);
        }
        let code = self.js_code(top)?;
        let Some(target) = code.ordinal(at) else {
            return Ok(Goal::Free);
        };
        let calls = matches!(
            code.insns[target as usize].class,
            JClass::Plain | JClass::TraceEnter | JClass::Throw
        );
        if !calls || target < top.pc {
            return Ok(Goal::Free);
        }
        let returns_unaided =
            code.insns[code.run_end[top.pc as usize] as usize].class == JClass::Return;
        if returns_unaided && top.flags & FLIGHT == 0 && self.frames.len() >= 2 {
            let below = self.frames[self.frames.len() - 2];
            if below.kind == FrameKind::Js {
                let upper = self.js_code(&below)?;
                if upper.ordinal(at).is_some_and(|o| {
                    o >= below.pc
                        && matches!(
                            upper.insns[o as usize].class,
                            JClass::Plain | JClass::TraceEnter | JClass::Throw
                        )
                }) {
                    self.ambiguous_callers += 1;
                }
            }
        }
        Ok(Goal::Call(target))
    }

    pub(super) fn call_out<S: Sink>(&mut self, s: &mut S, c: Callout) -> Result<Prog> {
        match self.frames.last().copied() {
            None => {
                let ok = match c {
                    Callout::Js { route, caller, .. } => {
                        route == route::HOST && caller == NO_CALLER
                    }
                    Callout::Wasm { caller, .. } => caller == NO_CALLER,
                };
                if !ok {
                    return Err(desync(self, "a call that names a caller starts the stack"));
                }
            }
            Some(top) if top.kind == FrameKind::Js => {
                // A call that cannot come from this frame means it has only
                // its straight-line end left: returns are not recorded, so it
                // returns first and the frame below makes the call.
                let at = match c {
                    Callout::Js {
                        route: route::WASM, ..
                    } => NO_CALLER,
                    Callout::Js { caller, .. } | Callout::Wasm { caller, .. } => caller,
                };
                let goal = self.caller_goal(&top, at)?;
                if let Some(prog) = self.js_drive(s, goal)? {
                    return Ok(prog);
                }
            }
            Some(top) => {
                if top.flags & (CALLING | FLIGHT) == 0 {
                    // The frame has not reached its call yet: let it run.
                    return self.wasm_step(s);
                }
                if matches!(c, Callout::Wasm { caller, .. } if caller != NO_CALLER) {
                    return Err(desync(
                        self,
                        "a Wasm entry from the host names a JavaScript caller while a Wasm frame is nearer",
                    ));
                }
                if top.flags & CALLING == 0 || top.flags & (HOST | TAIL) == 0 {
                    return Err(desync(
                        self,
                        "a call from the host while its Wasm caller is not at a call to the host",
                    ));
                }
            }
        }
        match c {
            Callout::Js {
                route,
                function,
                wide,
                ..
            } => {
                if wide {
                    self.cursor.take_record(&mut self.rec)?;
                } else {
                    self.cursor.take_entry();
                }
                self.push_js(s, route, function)
            }
            Callout::Wasm {
                instance, function, ..
            } => {
                self.cursor.take_record(&mut self.rec)?;
                self.push_wasm(s, instance, function, route::WASM_ENTER)
            }
        }
    }

    /// One record of an exception on its way through the stack.
    pub(super) fn exception<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        self.cursor.peek_record(&mut self.rec)?;
        let (k, payload, count, index) = (
            self.rec.header.kind,
            self.rec.header.payload,
            self.rec.count,
            self.rec.index,
        );
        let want = |n: usize| -> Result<()> {
            if count == n {
                Ok(())
            } else {
                Err(StreamError::at_word(
                    Reason::BadWord,
                    index,
                    format!(
                        "{} names {count} words, not {n}",
                        super::words::kind_name(k)
                    ),
                ))
            }
        };
        if matches!(k, kind::WASM_UNWIND | kind::WASM_LAND)
            && let Some(top) = self.frames.last().copied()
            && top.kind == FrameKind::Wasm
            && top.flags & (CALLING | FLIGHT) == 0
        {
            // The exception starts in this frame, which has not yet run up to
            // the instruction that threw: let it.
            return self.wasm_step(s);
        }
        match k {
            kind::WASM_UNWIND => {
                want(0)?;
                self.wasm_unwind(s, payload)
            }
            kind::WASM_LAND => {
                want(2)?;
                self.wasm_land(s)
            }
            kind::JS_UNWIND => {
                want(1)?;
                self.js_unwind(s)
            }
            _ => {
                want(1)?;
                self.js_catch(s)
            }
        }
    }

    fn wasm_unwind<S: Sink>(&mut self, s: &mut S, n: u64) -> Result<Prog> {
        if n == 0 || n > self.run_of_wasm() as u64 {
            return Err(desync(
                self,
                format!(
                    "wasm_unwind removes {n} frames and the stack ends in a run of {}",
                    self.run_of_wasm()
                ),
            ));
        }
        self.cursor.take_record(&mut self.rec)?;
        halt_on!(s.record(self, &self.rec));
        self.pop_n(s, n as u32)
    }

    fn pop_n<S: Sink>(&mut self, s: &mut S, n: u32) -> Result<Prog> {
        for _ in 0..n {
            if self.pop(s, Leave::Unwind)? == Prog::Halt {
                return Ok(Prog::Halt);
            }
        }
        Ok(Prog::Go)
    }

    /// Wasm frames at the top of the stack, with no other frame between them.
    pub(super) fn run_of_wasm(&self) -> u32 {
        self.frames
            .iter()
            .rev()
            .take_while(|f| f.kind == FrameKind::Wasm)
            .count() as u32
    }

    fn wasm_land<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let payload = self.rec.header.payload;
        let (offset, removed) = (self.rec.words[0], self.rec.words[1]);
        let (instance, function) = fn_ref(payload);
        if removed >= self.run_of_wasm() as u64 || offset > u32::MAX as u64 {
            return Err(desync(
                self,
                "wasm_land removes more frames than the stack has",
            ));
        }
        let at = self.frames.len() - 1 - removed as usize;
        let handler = self.frames[at];
        if handler.kind != FrameKind::Wasm || handler.id != instance || handler.func != function {
            return Err(desync(
                self,
                format!(
                    "wasm_land names function {function} of instance {instance}, which is not the frame under the removed ones"
                ),
            ));
        }
        let code = self.wasm_code(&handler)?;
        let ord = code
            .ordinal(offset as u32)
            .filter(|o| matches!(code.ops[*o as usize].kind, WKind::TryTable | WKind::Try))
            .ok_or_else(|| {
                desync(
                    self,
                    format!("wasm_land names offset {offset}, which is not a try block"),
                )
            })?;
        let clauses = code.clauses_of(&code.ops[ord as usize]);
        let width = symbol_width(clauses.len() as u32);
        // The symbol follows the record; if it is not stored yet nothing
        // changes.
        let mark = self.cursor.mark();
        self.cursor.take_record(&mut self.rec)?;
        let taken = match self.cursor.take_symbol(width)? {
            Some(v) => v as usize,
            None => {
                self.cursor.reset(mark);
                return Ok(Prog::End);
            }
        };
        if taken > clauses.len() {
            return Err(desync(
                self,
                format!("a landing takes clause {taken} of {}", clauses.len()),
            ));
        }
        halt_on!(s.record(self, &self.rec));
        if self.pop_n(s, removed as u32)? == Prog::Halt {
            return Ok(Prog::Halt);
        }
        let mut f = *self
            .frames
            .last()
            .expect("the handler frame is on the stack");
        f.flags &= !(CALLING | HOST | TAIL | RET_BIT | EMITTED | FRESH);
        if taken == clauses.len() {
            // No clause takes it: the exception goes on from this frame.
            f.flags |= FLIGHT;
            self.set_top(f);
            return Ok(Prog::Go);
        }
        f.flags &= !FLIGHT;
        let target = clauses[taken].target;
        self.set_top(f);
        halt_on!(s.outcome(self, &f, taken as u32));
        if target == RET {
            return self.pop(s, Leave::Return);
        }
        f.pc = target;
        self.set_top(f);
        Ok(Prog::Go)
    }

    fn js_unwind<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let payload = self.rec.header.payload;
        let (function, flags) = (self.rec.words[0] as u32, (self.rec.words[0] >> 32) as u32);
        if flags & !7 != 0 || payload > u32::MAX as u64 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                self.rec.index,
                "js_unwind holds an unknown flag",
            ));
        }
        if flags & 1 == 0 {
            // A frame that never entered has no entry word: nothing to pop.
            self.cursor.take_record(&mut self.rec)?;
            halt_on!(s.record(self, &self.rec));
            return Ok(Prog::Go);
        }
        let Some(top) = self
            .frames
            .last()
            .copied()
            .filter(|f| f.kind == FrameKind::Js)
        else {
            return Err(desync(
                self,
                format!("js_unwind removes function {function}, which is not the top frame"),
            ));
        };
        if top.id != function {
            // The frame on top has returned: finish it, the next one is it.
            return Ok(self.js_drive(s, Goal::Free)?.unwrap_or(Prog::Go));
        }
        let code = self.js_code(&top)?;
        let target = code.ordinal(payload as u32).ok_or_else(|| {
            desync(
                self,
                format!(
                    "js_unwind names offset {payload}, which is no bytecode of function {function}"
                ),
            )
        })?;
        match self.js_micro(s, Goal::Throw(target))? {
            Micro::Done => {}
            Micro::Progress => return Ok(Prog::Go),
            Micro::End => return Ok(Prog::End),
            Micro::Halt => return Ok(Prog::Halt),
        }
        self.cursor.take_record(&mut self.rec)?;
        halt_on!(s.record(self, &self.rec));
        self.pop(s, Leave::Unwind)
    }

    /// `js_catch` names the handler and, in its one word, the catching frame's
    /// function (low half) and the bytecode offset the exception reached in it
    /// (high half).
    fn js_catch<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let handler = self.rec.header.payload;
        let (function, at) = (self.rec.words[0] & 0xffff_ffff, self.rec.words[0] >> 32);
        if handler > u32::MAX as u64 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                self.rec.index,
                "js_catch holds a handler offset that does not fit",
            ));
        }
        if function == u32::MAX as u64 {
            // A frame whose bytecode has no `TraceEnter` is named by 2^32 - 1:
            // the stream never entered it, so this reader has no frame to
            // continue in. It says so rather than guess.
            self.cursor.take_record(&mut self.rec)?;
            halt_on!(s.record(self, &self.rec));
            self.skipped.records += 1;
            self.skipped
                .first
                .get_or_insert((self.rec.index, kind::JS_CATCH, None));
            return Ok(Prog::Go);
        }
        let Some(top) = self
            .frames
            .last()
            .copied()
            .filter(|f| f.kind == FrameKind::Js)
        else {
            return Err(desync(
                self,
                format!("js_catch names function {function}, which is not the top frame"),
            ));
        };
        if top.id != function as u32 {
            return Ok(self.js_drive(s, Goal::Free)?.unwrap_or(Prog::Go));
        }
        let code = self.js_code(&top)?;
        let target = code.ordinal(at as u32).ok_or_else(|| {
            desync(
                self,
                format!("js_catch names offset {at}, which is no bytecode of function {function}"),
            )
        })?;
        match self.js_micro(s, Goal::Throw(target))? {
            Micro::Done => {}
            Micro::Progress => return Ok(Prog::Go),
            Micro::End => return Ok(Prog::End),
            Micro::Halt => return Ok(Prog::Halt),
        }
        let covers = code.handler_at(code.insns[target as usize].offset);
        let to = code.ordinal(handler as u32);
        match (covers, to) {
            (Some(h), Some(to)) if h.handler as u64 == handler => {
                self.cursor.take_record(&mut self.rec)?;
                halt_on!(s.record(self, &self.rec));
                let mut f = *self.frames.last().unwrap();
                f.flags &= !(FLIGHT | EMITTED);
                f.pc = to;
                self.set_top(f);
                Ok(Prog::Go)
            }
            _ => Err(desync(
                self,
                format!(
                    "the handler at {handler} does not cover offset {at} of function {function}"
                ),
            )),
        }
    }
}
