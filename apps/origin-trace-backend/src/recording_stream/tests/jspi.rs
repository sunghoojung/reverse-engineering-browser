//! Suspendable (JSPI) stacks, tail calls to the suspending import, and the
//! runs one `wasm_unwind` removes, written word by word from the contract
//! (`protocol/native-recording-stream-v1.md`, "Suspendable (JSPI) stacks").
//!
//! The streams are hand-written, so each expected order of instructions is
//! derived here from the program and not from the reader.
use super::{
    asm::{Asm, Built, build_module},
    decode::{Decoded, decode, dump},
    reference::NO_CALLER,
    writer::{Writer, fn_ref},
};

pub(super) type Step = (u32, u32, u32);

/// One module of `() -> ()` functions, imports first, and an instance that
/// binds every import to a host function.
pub(super) struct Rig {
    pub(super) w: Writer,
    built: Built,
    inst: u32,
    imports: u32,
}

impl Rig {
    pub(super) fn new(imports: u32, bodies: &[Asm]) -> Self {
        let built = build_module(imports, bodies, 0);
        let mut w = Writer::new();
        let module = w.module(&built.bytes);
        let inst = w.instance(module, &vec![None; imports as usize]);
        Self {
            w,
            built,
            inst,
            imports,
        }
    }

    /// The instruction `op` of function `func`: its place in a step list.
    pub(super) fn at(&self, func: u32, op: usize) -> Step {
        (
            self.inst,
            func,
            self.built.offsets[(func - self.imports) as usize][op],
        )
    }

    /// The host enters `func`; its prologue decision follows.
    pub(super) fn enter(&mut self, func: u32) {
        self.w
            .record(0x22, fn_ref(self.inst, func), &[NO_CALLER as u64]);
        self.w.bit(true);
    }

    /// A function that a Wasm function called: its prologue decision.
    pub(super) fn prologue(&mut self) {
        self.w.bit(true);
    }

    pub(super) fn suspend(&mut self, stack: u64, frames: u64) {
        self.w.record(0x2a, stack, &[frames]);
    }

    pub(super) fn resume(&mut self, stack: u64) {
        self.w.record(0x2b, stack, &[]);
    }

    pub(super) fn returned(&mut self) {
        self.w.bit(false);
    }

    pub(super) fn trap(&mut self, func: u32, op: usize, frames: u64) {
        let offset = self.at(func, op).2 as u64;
        self.w
            .record(0x25, fn_ref(self.inst, func), &[offset, frames]);
    }

    pub(super) fn unwind(&mut self, frames: u64) {
        self.w.record(0x27, frames, &[]);
    }

    pub(super) fn words(self) -> Vec<u64> {
        self.w.finish()
    }
}

pub(super) fn expect(name: &str, words: Vec<u64>, steps: &[Step]) -> Decoded {
    let text = dump(&words);
    let got = decode(words);
    assert!(
        got.is_end(),
        "{name}: the decode ended with {:?}\n{text}",
        got.status
    );
    assert_eq!(got.steps, steps, "{name}: the order of the steps\n{text}");
    got
}

/// The decode fails, and its message says why (`needle`).
pub(super) fn refused(name: &str, needle: &str, words: Vec<u64>) {
    let text = dump(&words);
    let got = decode(words);
    match got.failed() {
        Some(error) => assert!(
            error.message.contains(needle),
            "{name}: the message is {:?}, not {needle:?}\n{text}",
            error.message
        ),
        None => panic!(
            "{name}: the decode ended with {:?} and gave {} steps\n{text}",
            got.status,
            got.steps.len()
        ),
    }
}

/// Calls the suspending import, then does two more things.
fn suspending() -> Asm {
    Asm::new().call(0).const_(1).drop_()
}

#[test]
fn two_stacks_suspended_at_once_resume_in_either_order() {
    // Functions: 0 the suspending import, 1 and 2 two exports that call it.
    let bodies = [suspending(), suspending()];
    for (first, second) in [(1u64, 2u64), (2, 1)] {
        let mut r = Rig::new(1, &bodies);
        r.enter(1);
        r.suspend(1, 1);
        r.enter(2);
        r.suspend(2, 1);
        // The stream is as long as the two exports: each resumes, the
        // import returns to the frame that called it, and it goes on.
        let mut steps = vec![r.at(1, 0), r.at(2, 0)];
        for stack in [first, second] {
            r.resume(stack);
            r.returned();
            let func = stack as u32;
            steps.extend([r.at(func, 1), r.at(func, 2), r.at(func, 3)]);
        }
        let got = expect(&format!("resumed {first} then {second}"), r.words(), &steps);
        assert_eq!(got.frames_left, 0);
    }
}

#[test]
fn a_stack_left_suspended_at_the_end_of_the_stream_is_no_fault() {
    let bodies = [suspending()];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.suspend(1, 1);
    let steps = [r.at(1, 0)];
    let got = expect("never resumed", r.words(), &steps);
    assert_eq!(
        got.frames_left, 0,
        "the frames are set aside, not on the stack"
    );
}

#[test]
fn a_stack_number_is_free_again_after_its_resume() {
    let bodies = [suspending()];
    let mut r = Rig::new(1, &bodies);
    for _ in 0..3 {
        r.enter(1);
        r.suspend(1, 1);
        r.resume(1);
        r.returned();
    }
    let mut steps = Vec::new();
    for _ in 0..3 {
        steps.extend([r.at(1, 0), r.at(1, 1), r.at(1, 2), r.at(1, 3)]);
    }
    expect("one number, three times", r.words(), &steps);
}

#[test]
fn a_resumer_in_wasm_stands_below_the_resumed_frames_and_a_trap_counts_both() {
    // Functions: 0 suspends, 1 resumes (a host function), 2 is the export that
    // suspends and traps once resumed, 3 is the Wasm function that resumes it.
    let bodies = [
        Asm::new().call(0).unreachable(),
        Asm::new().call(1).const_(1).drop_(),
    ];
    let mut r = Rig::new(2, &bodies);
    r.enter(2);
    r.suspend(1, 1);
    r.enter(3);
    // Function 3 calls the host function that resumes stack 1.
    r.resume(1);
    r.returned();
    // The resumed frame traps: two Wasm frames stand, the resumer's and its
    // own. Its run ends at the stack boundary, and the exception rejects the
    // promise instead of going on into the resumer.
    r.trap(2, 1, 2);
    r.unwind(1);
    r.returned();
    let steps = [
        r.at(2, 0),
        r.at(3, 0),
        r.at(2, 1),
        r.at(3, 1),
        r.at(3, 2),
        r.at(3, 3),
    ];
    expect("a Wasm resumer", r.words(), &steps);
}

#[test]
fn a_trap_that_counts_only_its_own_run_is_not_the_trap_of_that_frame() {
    let bodies = [
        Asm::new().call(0).unreachable(),
        Asm::new().call(1).const_(1).drop_(),
    ];
    let mut r = Rig::new(2, &bodies);
    r.enter(2);
    r.suspend(1, 1);
    r.enter(3);
    r.resume(1);
    r.returned();
    // One frame is the count of the resumed run alone: V8 counts every Wasm
    // frame it can see, so the stream that says one is not any execution.
    r.trap(2, 1, 1);
    r.unwind(1);
    r.returned();
    refused("a trap counting its run", "", r.words());
}

#[test]
fn a_tail_call_to_the_suspending_import_from_the_bottom_frame_holds_no_frame() {
    // Function 1 tail-calls the import: its frame is gone and the import
    // stands in its place, so the stack holds no Wasm frame (K is 0).
    let bodies = [Asm::new().return_call(0), Asm::new().const_(1).drop_()];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.suspend(1, 0);
    // While it is suspended another export runs to its end.
    r.enter(2);
    r.resume(1);
    let steps = [r.at(1, 0), r.at(2, 0), r.at(2, 1), r.at(2, 2)];
    let got = expect("K is 0", r.words(), &steps);
    assert_eq!(
        got.frames_left, got.stand_ins,
        "only the stand-in of the import is left, which no record ends"
    );
}

#[test]
fn a_tail_call_to_the_suspending_import_returns_to_the_frame_below() {
    // 1 calls 2, which tail-calls the import. The stack holds one Wasm frame
    // (1) and the import's stand-in above it; when the import returns the
    // return bit is the call of function 1.
    let bodies = [
        Asm::new().call(2).const_(1).drop_(),
        Asm::new().return_call(0),
        Asm::new().const_(1).drop_(),
    ];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.prologue();
    r.suspend(1, 1);
    r.enter(3);
    r.resume(1);
    r.returned();
    let steps = [
        r.at(1, 0),
        r.at(2, 0),
        r.at(3, 0),
        r.at(3, 1),
        r.at(3, 2),
        r.at(1, 1),
        r.at(1, 2),
        r.at(1, 3),
    ];
    let got = expect("K is 1 with a stand-in", r.words(), &steps);
    assert_eq!(got.frames_left, 0);
}

#[test]
fn a_stand_in_counts_as_no_wasm_frame_for_a_trap() {
    // The export tail-calls a host function, which enters another export that
    // traps. One Wasm frame stands, the callee's; the first export is gone.
    let bodies = [Asm::new().return_call(0), Asm::new().unreachable()];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.enter(2);
    r.trap(2, 0, 1);
    r.unwind(1);
    let steps = [r.at(1, 0), r.at(2, 0)];
    expect("a trap beside a stand-in", r.words(), &steps);
}

#[test]
fn a_suspend_the_stream_cannot_place_is_refused() {
    let bodies = [suspending(), suspending()];
    // Each case writes a prefix and the record that does not fit.
    #[allow(clippy::type_complexity)]
    let cases: Vec<(&str, &str, Box<dyn Fn(&mut Rig)>)> = vec![
        (
            "a count larger than the frames of the stack",
            "holds 2 Wasm frames and the run on top has 1",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 2);
            }),
        ),
        (
            "a count of 0 with no tail call to the import",
            "holds no Wasm frame and no tail call",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 0);
            }),
        ),
        (
            "a count of two frames where two host calls began one each",
            "not one run that a wasm_enter began",
            Box::new(|r| {
                // Function 1 is at its call to the import, and the host
                // enters function 2 from it: two entries stand.
                r.enter(1);
                r.enter(2);
                r.suspend(2, 2);
            }),
        ),
        (
            "a stack number that is suspended already",
            "suspends again",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 1);
                r.enter(2);
                r.suspend(1, 1);
            }),
        ),
        (
            "a resume of a stack that never suspended",
            "was not suspended",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 1);
                r.resume(2);
            }),
        ),
        (
            "a resume of a stack twice",
            "was not suspended",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 1);
                r.resume(1);
                r.returned();
                r.resume(1);
            }),
        ),
        (
            "stack number 0",
            "stack number from 1",
            Box::new(|r| {
                r.enter(1);
                r.suspend(0, 1);
            }),
        ),
        (
            "a suspend with no frame",
            "no frame on the stack",
            Box::new(|r| {
                r.suspend(1, 0);
            }),
        ),
        (
            "a suspend that carries no count",
            "the count of its Wasm frames",
            Box::new(|r| {
                r.enter(1);
                r.w.record(0x2a, 1, &[]);
            }),
        ),
        (
            "a resume that carries a word",
            "the count of its Wasm frames",
            Box::new(|r| {
                r.enter(1);
                r.suspend(1, 1);
                r.w.record(0x2b, 1, &[0]);
            }),
        ),
    ];
    for (name, needle, make) in cases {
        let mut r = Rig::new(1, &bodies);
        make(&mut r);
        refused(name, needle, r.words());
    }
}

#[test]
fn a_frame_set_aside_is_not_the_frame_a_later_bit_belongs_to() {
    // After a suspend the bit that follows is the return bit of the frame that
    // is now on top, not of the suspended one. Here nothing is below: a bit
    // is a decision with no Wasm frame.
    let bodies = [suspending()];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.suspend(1, 1);
    r.returned();
    refused("a bit with no frame on top", "", r.words());
}

#[test]
fn an_unwind_removes_one_whole_run() {
    // Function 0 calls 1, which traps: one run of two frames.
    let bodies = [Asm::new().call(1), Asm::new().unreachable()];
    let build = |unwinds: &[u64]| {
        let mut r = Rig::new(0, &bodies);
        r.enter(0);
        r.prologue();
        r.trap(1, 0, 2);
        for n in unwinds {
            r.unwind(*n);
        }
        r.words()
    };
    let steps = {
        let r = Rig::new(0, &bodies);
        [r.at(0, 0), r.at(1, 0)]
    };
    expect("one record for the run", build(&[2]), &steps);
    refused("a run split in two records", "holds 2", build(&[1, 1]));
    refused("a run longer than it is", "holds 2", build(&[3]));
    refused("an unwind of nothing", "holds 2", build(&[0]));
}

#[test]
fn an_unwind_does_not_cross_a_frame_a_host_began() {
    // Function 0 calls the host function that enters function 1, which traps.
    // Two runs: the callee's (a frame) and then the caller's (a frame).
    let bodies = [Asm::new().call(0).const_(1), Asm::new().unreachable()];
    // Imports: 1, so the functions are 0 (the import), 1 and 2.
    let build = |unwinds: &[u64]| {
        let mut r = Rig::new(1, &bodies);
        r.enter(1);
        r.enter(2);
        r.trap(2, 0, 2);
        for n in unwinds {
            r.unwind(*n);
        }
        r.words()
    };
    let steps = {
        let r = Rig::new(1, &bodies);
        [r.at(1, 0), r.at(2, 0)]
    };
    expect("one record for each run", build(&[1, 1]), &steps);
    refused("two runs in one record", "holds 1", build(&[2]));
}

#[test]
fn a_located_event_shows_no_frame_for_the_stand_in_of_a_host_function() {
    // Function 2 enters the host function that function 1 tail-called; an
    // event is recorded while it stands. V8 has one Wasm frame there (the
    // callee), so the stack the reader reports has one, with depth 1.
    use super::{files::StreamSpec, reader::event};
    let bodies = [Asm::new().return_call(0), suspending()];
    let mut r = Rig::new(1, &bodies);
    r.enter(1);
    r.enter(2);
    // The callee stands at its call of an import when the event is made.
    r.w.record(0x03, 0, &event(501, 100));
    r.returned();
    r.w.end(2);
    let words = r.words();
    let disk = super::files::Disk::new();
    disk.write(&[StreamSpec::new(1, words, "ended")], true);
    let reader = super::reader::open(&disk, 1);
    reader.build(None).unwrap();
    let located = reader.locate(501, 100).unwrap().unwrap();
    assert_eq!(located.stack.len(), 1, "{:#?}", located.stack);
    assert_eq!(located.stack[0].function.function, Some(2));
}
