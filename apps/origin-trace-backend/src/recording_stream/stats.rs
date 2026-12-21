//! What the index counts while one walk passes the stream, and the filter
//! that tells a search which stretches of the stream a function ran in.
//!
//! Everything here is bounded by the size of the code, not of the stream:
//! a loop that runs a billion times adds to one counter.
use super::walk::FuncKey;
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
};

/// A multiplicative hasher for the small integer keys of the counters: the
/// walker bumps one per decision, so the default hasher is the slowest part
/// of a pass over a long loop.
#[derive(Default)]
pub struct FastHasher(u64);

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(*b as u64);
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64);
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// Bytes of one stretch's filter. 16,384 bits with three probes keep false
/// positives under 1% for a thousand functions in a stretch.
pub const BLOOM_BYTES: usize = 2048;

/// The functions that ran in one stretch of the stream.
#[derive(Clone)]
pub struct Bloom {
    pub bits: Vec<u8>,
}

fn mix(key: FuncKey, probe: u64) -> usize {
    let mut x = ((key.wasm as u64) << 63)
        ^ ((key.id as u64) << 32)
        ^ key.func as u64
        ^ probe.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x % (BLOOM_BYTES as u64 * 8)) as usize
}

impl Bloom {
    pub fn new() -> Self {
        Self {
            bits: vec![0; BLOOM_BYTES],
        }
    }
    pub fn from_bytes(bytes: Vec<u8>) -> Option<Self> {
        (bytes.len() == BLOOM_BYTES).then_some(Self { bits: bytes })
    }
    pub fn add(&mut self, key: FuncKey) {
        for probe in 0..3 {
            let bit = mix(key, probe);
            self.bits[bit / 8] |= 1 << (bit % 8);
        }
    }
    pub fn may_contain(&self, key: FuncKey) -> bool {
        (0..3).all(|probe| {
            let bit = mix(key, probe);
            self.bits[bit / 8] & (1 << (bit % 8)) != 0
        })
    }
    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|b| *b == 0)
    }
}

impl Default for Bloom {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FnStat {
    /// Frames of the function pushed.
    pub entered: u64,
    /// Instructions of the function that ran.
    pub steps: u64,
}

/// A caller in an edge: a function, or `None` for the host and the top of
/// the stack.
pub type EdgeKey = (Option<FuncKey>, FuncKey);

/// Counts since the last checkpoint.
#[derive(Default)]
pub struct Stats {
    pub funcs: FastMap<FuncKey, FnStat>,
    /// (function, site, outcome) to times taken. While a walk counts, the
    /// site is the instruction's ordinal in its function; the index stores
    /// the module offset of a Wasm instruction or the bytecode offset of a
    /// JavaScript one, which does not change with how the code is decoded.
    pub sites: FastMap<(FuncKey, u32, u32), u64>,
    pub edges: FastMap<EdgeKey, u64>,
    /// (caller, the site it called from, callee) to times entered, the site
    /// as in `sites`. The host is no caller here: it has no site.
    pub calls: FastMap<(FuncKey, u32, FuncKey), u64>,
}

impl Stats {
    pub fn is_empty(&self) -> bool {
        self.funcs.is_empty()
            && self.sites.is_empty()
            && self.edges.is_empty()
            && self.calls.is_empty()
    }
    /// Distinct counters held: the sink flushes when this is large, so a
    /// huge program cannot grow the table without bound between checkpoints.
    pub fn len(&self) -> usize {
        self.funcs.len() + self.sites.len() + self.edges.len() + self.calls.len()
    }
}

/// One event copy found in the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventRow {
    pub process_id: u32,
    pub sequence: u64,
    /// Index of the `event` record's header.
    pub word: u64,
    pub step: u64,
    pub category: u16,
    pub kind: u16,
    pub thread_id: u32,
    pub time_ns: u64,
}

impl EventRow {
    /// The fields of the native event header that sit in the record's 40
    /// words (`include/reb/event.hpp`): the sequence number at byte 16, the
    /// time at 24, process and thread at 40 and 44, category and type at 4
    /// and 6.
    pub fn parse(words: &[u64], word: u64, step: u64) -> Option<Self> {
        if words.len() != super::words::EVENT_WORDS {
            return None;
        }
        Some(Self {
            process_id: words[5] as u32,
            thread_id: (words[5] >> 32) as u32,
            sequence: words[2],
            word,
            step,
            category: (words[0] >> 32) as u16,
            kind: (words[0] >> 48) as u16,
            time_ns: words[3],
        })
    }
}
