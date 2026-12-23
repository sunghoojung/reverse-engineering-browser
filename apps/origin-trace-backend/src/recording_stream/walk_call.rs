//! Frames coming and going: calls out of a frame, pushes, pops, and the
//! records of an exception that walks the stack.
use super::{
    cursor::Item,
    error::{Reason, Result, StreamError},
    walk::{
        CALLED, CALLING, EMITTED, FLIGHT, FRESH, Frame, FrameKind, HOST, Leave, Micro, Prog,
        RET_BIT, Sink, TAIL, Walker, counts_as_wasm, desync, halt_on, route,
    },
    walk_js::Goal,
    wasm_map::{RET, WKind},
    words::{NO_CALLER, fn_ref, kind, symbol_width},
};
use crate::count_text::plural;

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

    /// Whether the next item can belong to the host function a tail call
    /// left a stand-in for: the entries and records of calls out of it. A
    /// `wasm_enter` with no caller may be its own or the embedder's after it
    /// returned: both readings give the same frames and steps, because the
    /// stand-in is no Wasm frame, so it stays and the entry stands above it.
    /// A suspend or a resume is also the host function's own. Anything else is
    /// the frame below's, and the stand-in is gone.
    pub(super) fn stand_in_owns(&mut self, item: Item) -> Result<bool> {
        Ok(match self.peek_callout(item)? {
            Some(Callout::Js { route, .. }) => route == route::HOST || route == route::WASM,
            Some(Callout::Wasm { caller, .. }) => caller == NO_CALLER,
            None => match item {
                Item::End => true,
                // The import a tail call reached suspends its own stack, and
                // a host function resumes another: calls out of the host
                // function, which has not returned.
                Item::Record(h, _) => matches!(h.kind, kind::WASM_SUSPEND | kind::WASM_RESUME),
                _ => false,
            },
        })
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
        if let Some(top) = self.frames.last_mut() {
            top.flags |= CALLED;
        }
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
        if let Some(top) = self.frames.last_mut() {
            top.flags |= CALLED;
        }
        self.frames.push(frame);
        self.wasm_frames += 1;
        halt_on!(s.enter(self, caller.as_ref(), &frame));
        Ok(Prog::Go)
    }

    /// Removes the top frame. A Wasm caller reads its return bit next.
    pub(super) fn pop<S: Sink>(&mut self, s: &mut S, how: Leave) -> Result<Prog> {
        let frame = self.frames.pop().expect("a frame is on the stack");
        if counts_as_wasm(&frame) {
            self.wasm_frames -= 1;
        }
        halt_on!(s.leave(self, &frame, how));
        Ok(Prog::Go)
    }

    /// The offset the nearest JavaScript frame holds, which a call-out names
    /// when something other than that frame's own bytecode made it, or
    /// `NO_CALLER` when no JavaScript frame is below.
    fn js_offset_below(&mut self) -> Result<u32> {
        let Some(frame) = self
            .frames
            .iter()
            .rev()
            .find(|f| f.kind == FrameKind::Js)
            .copied()
        else {
            return Ok(NO_CALLER);
        };
        let code = self.js_code(&frame)?;
        Ok(code.insns[frame.pc as usize].offset)
    }

    /// A call that starts a frame. The stream says who made it: a return is
    /// a decision of its own, so no frame is left on the stack that has
    /// returned, and the caller is the top frame or the entry is an error.
    pub(super) fn call_out<S: Sink>(&mut self, s: &mut S, c: Callout) -> Result<Prog> {
        let (route, at) = match c {
            Callout::Js { route, caller, .. } => (Some(route), caller),
            Callout::Wasm { caller, .. } => (None, caller),
        };
        match self.frames.last().copied() {
            None => {
                // The host, or a builtin the host called (a reaction job, an
                // `await`, a resumed generator), with no JavaScript frame
                // below: the offset says so. Nothing else has a caller.
                let from_nobody = route.is_none_or(|r| r == route::HOST || r == route::BUILTIN);
                if !(from_nobody && at == NO_CALLER) {
                    return Err(desync(self, "a call that names a caller starts the stack"));
                }
            }
            Some(top) if top.kind == FrameKind::Js => {
                if route == Some(route::WASM) {
                    return Err(desync(
                        self,
                        "an entry from Wasm stands over a JavaScript frame",
                    ));
                }
                if at == NO_CALLER {
                    return Err(desync(
                        self,
                        "an entry names no caller offset and a JavaScript frame is on top",
                    ));
                }
                if top.flags & FLIGHT != 0 {
                    return Err(desync(self, "a frame that threw makes a call"));
                }
                let code = self.js_code(&top)?;
                let target = code.ordinal(at).ok_or_else(|| {
                    desync(
                        self,
                        format!(
                            "an entry names offset {at}, which starts no bytecode of function {}",
                            top.id
                        ),
                    )
                })?;
                if route == Some(route::DIRECT) && !code.insns[target as usize].call {
                    return Err(desync(
                        self,
                        format!(
                            "a direct entry names offset {at}, which is no call bytecode of function {}",
                            top.id
                        ),
                    ));
                }
                if let Some(prog) = self.js_drive(s, Goal::Call(target))? {
                    return Ok(prog);
                }
            }
            Some(top) => {
                if top.flags & (CALLING | FLIGHT) == 0 {
                    // The frame has not reached its call yet: let it run.
                    return self.wasm_step(s);
                }
                if top.flags & CALLING == 0 || top.flags & (HOST | TAIL) == 0 {
                    return Err(desync(
                        self,
                        "a call from the host while its Wasm caller is not at a call to the host",
                    ));
                }
                match route {
                    // Wasm into JavaScript: nothing names a JavaScript caller.
                    Some(route::WASM) | None if at != NO_CALLER => {
                        return Err(desync(
                            self,
                            "an entry over a Wasm frame names a JavaScript caller",
                        ));
                    }
                    // The embedder, called by a host function that Wasm
                    // called, runs JavaScript: the caller is the nearest
                    // JavaScript frame below, and a frame that has frames
                    // above it is parked at the bytecode that made them.
                    Some(route::HOST) => {
                        let below = self.js_offset_below()?;
                        if below != at {
                            return Err(desync(
                                self,
                                format!(
                                    "an entry from the host names offset {at} and the nearest JavaScript frame below holds {below}"
                                ),
                            ));
                        }
                    }
                    Some(route::DIRECT) | Some(route::BUILTIN) => {
                        return Err(desync(
                            self,
                            "a direct or builtin entry stands over a Wasm frame",
                        ));
                    }
                    _ => {}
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

    /// `wasm_suspend` and `wasm_resume`: a Wasm stack of JSPI leaves the stack
    /// the walker follows, and later comes back on top of whatever stands
    /// there then.
    ///
    /// A suspend names the stack and the count K of Wasm frames the stack
    /// holds: the K topmost the walker has, a run a `wasm_enter` began at its
    /// first frame and no other frame of it. They are set aside under the
    /// stack number and the frames below go on first. With K = 0 (a tail call
    /// to the suspending import from the stack's bottom frame) only the
    /// stand-in of that import is set aside. A resume puts the frames of its
    /// number back on top of what stands now. A count that does not fit, a
    /// number suspended twice or never, or a JavaScript frame on top, is an
    /// error: the walker never settles one by guessing.
    pub(super) fn switch_stack<S: Sink>(&mut self, s: &mut S, record: u8) -> Result<Prog> {
        self.cursor.peek_record(&mut self.rec)?;
        let (index, number, count) = (self.rec.index, self.rec.header.payload, self.rec.count);
        let suspend = record == kind::WASM_SUSPEND;
        if count != usize::from(suspend) || number == 0 {
            return Err(StreamError::at_word(
                Reason::BadWord,
                index,
                "wasm_suspend names a stack number from 1 and the count of its Wasm frames; wasm_resume names a stack number and no word",
            ));
        }
        let what = if suspend { "a suspend" } else { "a resume" };
        match self.frames.last().copied() {
            Some(top) if top.kind == FrameKind::Wasm && top.flags & (CALLING | FLIGHT) == 0 => {
                // The frame has not reached its call, or has not returned
                // yet: let it run to where the stream's next word is its own.
                return self.wasm_step(s);
            }
            Some(top) if top.kind == FrameKind::Js => {
                return Err(desync(
                    self,
                    format!(
                        "{what} with a JavaScript frame on top: where that frame stands is not in the stream, so the order of the steps would be a guess"
                    ),
                ));
            }
            Some(top) if top.flags & FLIGHT != 0 => {
                return Err(desync(
                    self,
                    format!("{what} while an exception is in flight"),
                ));
            }
            _ => {}
        }
        if suspend {
            let Some(top) = self.frames.last().copied() else {
                return Err(desync(self, "a suspend with no frame on the stack"));
            };
            if top.flags & HOST == 0 {
                return Err(desync(
                    self,
                    "a suspend while the top Wasm frame is not at a call to a host function",
                ));
            }
            let want = self.rec.words[0];
            // The K topmost Wasm frames: the stand-in a tail call to the
            // suspending import left is theirs too, and is the only frame
            // when K is 0.
            let mut base = self.frames.len();
            let mut seen = 0u64;
            while base > 0 && seen < want {
                let f = &self.frames[base - 1];
                if f.kind != FrameKind::Wasm {
                    break;
                }
                base -= 1;
                if counts_as_wasm(f) {
                    seen += 1;
                }
            }
            if want == 0 {
                if top.flags & TAIL == 0 {
                    return Err(desync(
                        self,
                        "a suspend that holds no Wasm frame and no tail call to the suspending import",
                    ));
                }
                base = self.frames.len() - 1;
            }
            if seen != want {
                return Err(desync(
                    self,
                    format!(
                        "stack {number} holds {} and the run on top has {seen}",
                        plural(want, "Wasm frame", "Wasm frames")
                    ),
                ));
            }
            if want > 0 {
                let first = &self.frames[base];
                let others = self.frames[base + 1..]
                    .iter()
                    .filter(|f| f.route == route::WASM_ENTER && counts_as_wasm(f))
                    .count();
                if first.route != route::WASM_ENTER || others != 0 {
                    return Err(desync(
                        self,
                        format!(
                            "on stack {number} {} not one run that a wasm_enter began",
                            plural(want, "frame is", "frames are")
                        ),
                    ));
                }
            }
            if self.suspended.contains_key(&number) {
                return Err(desync(
                    self,
                    format!("stack {number} is suspended and suspends again"),
                ));
            }
            self.cursor.take_record(&mut self.rec)?;
            halt_on!(s.record(self, &self.rec));
            let aside = self.frames.split_off(base);
            self.wasm_frames -= aside.iter().filter(|f| counts_as_wasm(f)).count() as u32;
            self.suspended.insert(number, aside);
        } else {
            if let Some(top) = self.frames.last()
                && top.flags & HOST == 0
            {
                return Err(desync(
                    self,
                    "a resume while the Wasm frame on top is not at a call to a host function",
                ));
            }
            if !self.suspended.contains_key(&number) {
                return Err(desync(
                    self,
                    format!("stack {number} resumes and was not suspended"),
                ));
            }
            self.cursor.take_record(&mut self.rec)?;
            halt_on!(s.record(self, &self.rec));
            let frames = self.suspended.remove(&number).expect("checked above");
            self.wasm_frames += frames.iter().filter(|f| counts_as_wasm(f)).count() as u32;
            self.frames.extend(frames);
        }
        Ok(Prog::Go)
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
                        "{} names {}, not {n}",
                        super::words::kind_name(k),
                        plural(count, "word", "words")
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
        // One record removes one whole run, down to the frame a host began:
        // two records for a run, or one for two, are not the stream of any
        // execution.
        if n != self.run_of_wasm() as u64 {
            return Err(desync(
                self,
                format!(
                    "wasm_unwind removes {} and the run on top of the stack holds {}",
                    plural(n, "frame", "frames"),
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

    /// The Wasm frames at the top of the stack that one host call began: from
    /// the top down to and including the nearest frame a `wasm_enter` began
    /// (the boundary of a run; a stack a suspendable export started ends one
    /// too), or down to the first frame that is not Wasm. An exception removes
    /// one such run with one `wasm_unwind`.
    pub(super) fn run_of_wasm(&self) -> u32 {
        let mut n = 0;
        for f in self.frames.iter().rev() {
            if !counts_as_wasm(f) {
                break;
            }
            n += 1;
            if f.route == route::WASM_ENTER {
                break;
            }
        }
        n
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
            .filter(|o| {
                matches!(
                    code.ops[*o as usize].kind,
                    WKind::TryTable | WKind::Try | WKind::TryToCaller
                )
            })
            .ok_or_else(|| {
                desync(
                    self,
                    format!("wasm_land names offset {offset}, which is not a try block"),
                )
            })?;
        let clauses = code.clauses_of(&code.ops[ord as usize]);
        // A delegate to the caller names no clause: the landing is followed
        // by no symbol, and the frame goes with the next `wasm_unwind`.
        let to_caller = code.ops[ord as usize].kind == WKind::TryToCaller;
        let width = symbol_width(clauses.len() as u32);
        // The symbol follows the record; if it is not stored yet nothing
        // changes.
        let mark = self.cursor.mark();
        self.cursor.take_record(&mut self.rec)?;
        let taken = if to_caller {
            0
        } else {
            match self.cursor.take_symbol(width)? {
                Some(v) => v as usize,
                None => {
                    self.cursor.reset(mark);
                    return Ok(Prog::End);
                }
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
            return Err(desync(
                self,
                format!(
                    "js_unwind removes function {function} and the frame on top is function {}",
                    top.id
                ),
            ));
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
            return Err(desync(
                self,
                format!(
                    "js_catch names function {function} and the frame on top is function {}",
                    top.id
                ),
            ));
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
