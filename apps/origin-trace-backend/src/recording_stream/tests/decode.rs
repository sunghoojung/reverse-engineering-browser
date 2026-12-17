//! The reader's output, collected the way a test compares it.
use crate::recording_stream::{
    code_cache::CodeCache,
    error::{Reason, StreamError},
    source::{MemorySource, WordSource},
    walk::{Flow, Frame, FrameKind, Prog, Sink, Walker},
};

/// What a decode gave: the instructions in order and how it ended.
#[derive(Debug)]
pub struct Decoded {
    /// Wasm: (instance, function, module offset). JavaScript: (u32::MAX,
    /// function, bytecode offset).
    pub steps: Vec<(u32, u32, u32)>,
    pub status: Result<Prog, StreamError>,
    /// Outcomes by step number: the decision taken at that step.
    pub outcomes: Vec<(u64, u32)>,
    pub frames_left: usize,
    /// Of those, the stand-ins of host functions a tail call ended up in: no
    /// record says such a function returned to the embedder.
    pub stand_ins: usize,
    pub step: u64,
    /// Index of the record the stream ends inside.
    pub cut: Option<u64>,
}

pub struct Collect {
    pub steps: Vec<(u32, u32, u32)>,
    pub outcomes: Vec<(u64, u32)>,
    /// Walker turns left before the test gives up: a hang is a failure.
    pub turns: u64,
}

impl Collect {
    fn push(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) {
        match f.kind {
            FrameKind::Wasm => {
                let code = w
                    .wasm_fn(f.id, f.func)
                    .expect("the code of a running frame");
                for ordinal in from..to {
                    self.steps
                        .push((f.id, f.func, code.offsets[ordinal as usize]));
                }
            }
            FrameKind::Js => {
                let code = w.js_fn(f.id).expect("the code of a running frame");
                for ordinal in from..to {
                    self.steps
                        .push((u32::MAX, f.id, code.insns[ordinal as usize].offset));
                }
            }
        }
    }
}

impl Sink for Collect {
    fn boundary(&mut self, _w: &Walker) -> Flow {
        if self.turns == 0 {
            return Flow::Stop;
        }
        self.turns -= 1;
        Flow::Go
    }
    fn run(&mut self, w: &Walker, f: &Frame, from: u32, to: u32) -> Flow {
        self.push(w, f, from, to);
        Flow::Go
    }
    fn insn(&mut self, w: &Walker, f: &Frame) -> Flow {
        self.push(w, f, f.pc, f.pc + 1);
        Flow::Go
    }
    fn outcome(&mut self, w: &Walker, _f: &Frame, outcome: u32) -> Flow {
        self.outcomes.push((w.step, outcome));
        Flow::Go
    }
}

pub fn decode_source(src: &dyn WordSource) -> Decoded {
    let codes = CodeCache::new();
    let mut walker = Walker::new(src, &codes);
    let mut sink = Collect {
        steps: Vec::new(),
        outcomes: Vec::new(),
        turns: 5_000_000,
    };
    let status = walker.run(&mut sink);
    Decoded {
        steps: sink.steps,
        status,
        outcomes: sink.outcomes,
        frames_left: walker.frames.len(),
        stand_ins: walker
            .frames
            .iter()
            .filter(|f| f.flags & crate::recording_stream::walk::TAIL != 0)
            .count(),
        step: walker.step,
        cut: walker.cut,
    }
}

pub fn decode(words: Vec<u64>) -> Decoded {
    decode_source(&MemorySource(words))
}

impl Decoded {
    pub fn is_end(&self) -> bool {
        matches!(self.status, Ok(Prog::End))
    }
    pub fn failed(&self) -> Option<&StreamError> {
        self.status.as_ref().err()
    }
    pub fn reason(&self) -> Option<Reason> {
        self.failed().map(|e| e.reason)
    }
}

/// The stream as lines of text, for a failing test to print.
pub fn dump(words: &[u64]) -> String {
    use crate::recording_stream::words::{Word, classify, kind_name};
    let mut out = String::new();
    let mut i = 0;
    while i < words.len() {
        match classify(words[i]) {
            Word::Branch { bits } => {
                let value = words[i] & ((1u64 << bits) - 1);
                out.push_str(&format!(
                    "{i:5} bits {bits:2} {value:0width$b}\n",
                    width = bits as usize
                ));
            }
            Word::Entry(e) => out.push_str(&format!(
                "{i:5} entry route {} fn {} caller {:#x}\n",
                e.route, e.function, e.caller
            )),
            Word::Header(h) => {
                let n = h.count as usize;
                let rest: Vec<String> = words[i + 1..(i + 1 + n).min(words.len())]
                    .iter()
                    .map(|w| format!("{w:#x}"))
                    .collect();
                if h.kind != 0x05 {
                    out.push_str(&format!(
                        "{i:5} {} payload {:#x} [{}]\n",
                        kind_name(h.kind),
                        h.payload,
                        rest.join(" ")
                    ));
                }
                i += n;
            }
            Word::Invalid => out.push_str(&format!("{i:5} INVALID\n")),
        }
        i += 1;
    }
    out
}
