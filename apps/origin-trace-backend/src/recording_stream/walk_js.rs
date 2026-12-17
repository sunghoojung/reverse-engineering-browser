//! A JavaScript frame at the top of the stack: its conditional jumps,
//! switches, returns and throws.
//!
//! The frame is at a bytecode ordinal. Straight-line bytecodes are crossed in
//! one piece. A caller's frame is brought forward to the bytecode a call-out
//! names before the callee is pushed, and an exception's records name the
//! bytecode the frame had reached, so the same forward move serves them.
use super::{
    cursor::Item,
    error::{Reason, Result, StreamError},
    js_code::JClass,
    walk::{Bit, EMITTED, FLIGHT, Flow, Leave, Micro, Prog, Sink, Walker, desync},
    words::{SWITCH_NONE, kind},
};

/// What a forward move is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Goal {
    /// Go on as the stream says.
    Free,
    /// Stop at a bytecode that calls out; it has run.
    Call(u32),
    /// Stop at the bytecode an exception reached; it has run, and threw.
    Throw(u32),
}

impl Goal {
    fn ordinal(self) -> Option<u32> {
        match self {
            Goal::Free => None,
            Goal::Call(t) | Goal::Throw(t) => Some(t),
        }
    }
}

impl<'a> Walker<'a> {
    /// One unit of work towards `goal`; `None` when the goal is reached,
    /// otherwise what the walk should return.
    pub(super) fn js_drive<S: Sink>(&mut self, s: &mut S, goal: Goal) -> Result<Option<Prog>> {
        Ok(match self.js_micro(s, goal)? {
            Micro::Done => None,
            Micro::Progress => Some(Prog::Go),
            Micro::End => Some(Prog::End),
            Micro::Halt => Some(Prog::Halt),
        })
    }

    pub(super) fn js_step<S: Sink>(&mut self, s: &mut S) -> Result<Prog> {
        let f = *self.frames.last().expect("a frame is on the stack");
        if f.flags & FLIGHT != 0 {
            return match self.cursor.peek()? {
                Item::End => Ok(Prog::End),
                _ => Err(desync(
                    self,
                    "a frame that threw is followed by something other than unwinding",
                )),
            };
        }
        Ok(match self.js_micro(s, Goal::Free)? {
            Micro::Progress | Micro::Done => Prog::Go,
            Micro::End => Prog::End,
            Micro::Halt => Prog::Halt,
        })
    }

    /// One unit of work of the top JavaScript frame towards `goal`.
    pub(super) fn js_micro<S: Sink>(&mut self, s: &mut S, goal: Goal) -> Result<Micro> {
        let mut f = *self.frames.last().expect("a frame is on the stack");
        let code = self.js_code(&f)?;
        // A frame that is already past the bytecode named is not the frame
        // the stream means: it returns first, and the one below gets there.
        let target = goal.ordinal();
        let (target, goal) = match goal {
            Goal::Call(t) if t < f.pc => (None, Goal::Free),
            Goal::Throw(t) if t < f.pc => {
                return Err(desync(
                    self,
                    "an exception names a bytecode the frame is already past",
                ));
            }
            _ => (target, goal),
        };
        if f.flags & EMITTED != 0 {
            if target == Some(f.pc) {
                return Ok(Micro::Done);
            }
            if f.flags & FLIGHT != 0 {
                return Err(desync(self, "a frame that threw goes on"));
            }
            f.flags &= !EMITTED;
            f.pc += 1;
            self.set_top(f);
        }
        let pc = f.pc;
        let end = code.run_end[pc as usize];
        if end > pc {
            return Ok(match target {
                Some(t) if t < end => {
                    if s.run(self, &f, pc, t + 1) == Flow::Stop {
                        return Ok(Micro::Halt);
                    }
                    self.step += (t + 1 - pc) as u64;
                    f.pc = t;
                    f.flags |= EMITTED;
                    self.set_top(f);
                    Micro::Done
                }
                _ => {
                    if s.run(self, &f, pc, end) == Flow::Stop {
                        return Ok(Micro::Halt);
                    }
                    self.step += (end - pc) as u64;
                    f.pc = end;
                    self.set_top(f);
                    Micro::Progress
                }
            });
        }
        let insn = code.insns[pc as usize];
        if target == Some(pc) {
            // The bytecode itself threw, before it took any decision.
            if matches!(goal, Goal::Call(_)) {
                return Err(desync(self, "a call names a bytecode that jumps"));
            }
            if s.insn(self, &f) == Flow::Stop {
                return Ok(Micro::Halt);
            }
            self.step += 1;
            f.flags |= EMITTED | FLIGHT;
            self.set_top(f);
            return Ok(Micro::Done);
        }
        macro_rules! emit {
            () => {
                if s.insn(self, &f) == Flow::Stop {
                    return Ok(Micro::Halt);
                }
            };
            ($outcome:expr) => {
                if s.insn(self, &f) == Flow::Stop || s.outcome(self, &f, $outcome) == Flow::Stop {
                    return Ok(Micro::Halt);
                }
            };
        }
        match insn.class {
            JClass::Jump => {
                emit!();
                self.step += 1;
                f.pc = insn.a;
            }
            JClass::JumpIf => {
                let taken = match self.bit()? {
                    Bit::Got(b) => b,
                    Bit::End => return Ok(Micro::End),
                    Bit::Other => return Err(desync(self, "a conditional jump finds no decision")),
                };
                emit!(taken as u32);
                self.step += 1;
                f.pc = if taken { insn.a } else { pc + 1 };
            }
            JClass::JumpLoop => {
                match self.bit()? {
                    Bit::Got(true) => {}
                    Bit::Got(false) => return Err(desync(self, "a loop jump's decision is 0")),
                    Bit::End => return Ok(Micro::End),
                    Bit::Other => return Err(desync(self, "a loop jump finds no decision")),
                }
                emit!(1);
                self.step += 1;
                f.pc = insn.a;
            }
            JClass::Switch => {
                let index = match self.cursor.peek()? {
                    Item::End => return Ok(Micro::End),
                    Item::Record(h, at) if h.kind == kind::JS_SWITCH => {
                        self.cursor.peek_record(&mut self.rec)?;
                        if self.rec.count != 0 {
                            return Err(StreamError::at_word(
                                Reason::BadWord,
                                at,
                                "js_switch names no words",
                            ));
                        }
                        h.payload
                    }
                    _ => return Err(desync(self, "a switch finds no js_switch record")),
                };
                let to = if index == SWITCH_NONE {
                    pc + 1
                } else {
                    code.switch_target(pc, index as u32)
                        .map_err(|e| e.with_pos(self.cursor.pos()))?
                };
                self.cursor.take_record(&mut self.rec)?;
                emit!(if index == SWITCH_NONE {
                    u32::MAX
                } else {
                    index as u32
                });
                self.step += 1;
                f.pc = to;
            }
            JClass::Return => {
                emit!();
                self.step += 1;
                return Ok(match self.pop(s, Leave::Return)? {
                    Prog::Halt => Micro::Halt,
                    _ => Micro::Progress,
                });
            }
            JClass::Throw => {
                emit!();
                self.step += 1;
                f.flags |= EMITTED | FLIGHT;
            }
            JClass::Plain | JClass::TraceEnter | JClass::WidePrefix | JClass::ExtraWidePrefix => {
                unreachable!("a bytecode that is not a stopper starts a run")
            }
        }
        self.set_top(f);
        Ok(Micro::Progress)
    }
}
