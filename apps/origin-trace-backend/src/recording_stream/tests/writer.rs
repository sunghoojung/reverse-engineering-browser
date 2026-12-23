//! A stream writer for tests, written from the contract and V8's recorder
//! alone. It shares no code with the reader: a bug common to both would show
//! as a decode that agrees with itself and not with the reference executor.
use sha2::{Digest, Sha256};

pub const BRANCH_MAX: u32 = 62;

pub struct Writer {
    pub words: Vec<u64>,
    /// Decisions of the word in progress, under a leading 1.
    pending: u64,
    blobs: u64,
    modules: u64,
    instances: u64,
}

pub fn header(kind: u8, count: usize, payload: u64) -> u64 {
    assert!(payload < 1 << 48 && count < 256);
    1 << 63 | (kind as u64) << 56 | (count as u64) << 48 | payload
}

pub fn entry(route: u8, function: u32, caller: u32) -> u64 {
    assert!(function < 1 << 28);
    3 << 62 | (route as u64) << 60 | (function as u64) << 32 | caller as u64
}

impl Writer {
    /// A stream that has its `stream_begin`.
    pub fn new() -> Self {
        let mut w = Self::bare();
        w.record(0x01, 1, &[1_000, 0x000f_0007_0001_0002, 0xabcd, 3]);
        w
    }

    pub fn bare() -> Self {
        Self {
            words: Vec::new(),
            pending: 1,
            blobs: 0,
            modules: 0,
            instances: 0,
        }
    }

    pub fn bit(&mut self, value: bool) {
        self.pending = self.pending << 1 | value as u64;
        if self.pending >> BRANCH_MAX != 0 {
            self.flush();
        }
    }

    /// `width` decisions, the highest first.
    pub fn symbol(&mut self, width: u32, value: u32) {
        assert!(width >= 1 && (value as u64) < 1 << width);
        for shift in (0..width).rev() {
            self.bit(value >> shift & 1 == 1);
        }
    }

    /// Finishes the word in progress, if it holds a decision.
    pub fn flush(&mut self) {
        if self.pending != 1 {
            self.words.push(self.pending);
            self.pending = 1;
        }
    }

    pub fn record(&mut self, kind: u8, payload: u64, words: &[u64]) {
        self.flush();
        self.words.push(header(kind, words.len(), payload));
        self.words.extend_from_slice(words);
    }

    pub fn entry(&mut self, route: u8, function: u32, caller: u32) {
        self.flush();
        self.words.push(entry(route, function, caller));
    }

    /// The index the next word will have.
    pub fn next_index(&self) -> u64 {
        self.words.len() as u64
    }

    /// One blob: begin, data records of at most 2040 bytes, end. Returns its
    /// number.
    pub fn blob(&mut self, kind: u8, bytes: &[u8]) -> u64 {
        self.blobs += 1;
        let number = self.blobs;
        self.record(0x04, kind as u64, &[number, bytes.len() as u64]);
        for chunk in bytes.chunks(2040) {
            let words: Vec<u64> = chunk
                .chunks(8)
                .map(|part| {
                    let mut buf = [0u8; 8];
                    buf[..part.len()].copy_from_slice(part);
                    u64::from_le_bytes(buf)
                })
                .collect();
            self.record(0x05, chunk.len() as u64, &words);
        }
        self.record(0x06, 0, &[]);
        number
    }

    /// A script: its source as a blob (and its name as another), then its
    /// `js_script` record. The length is counted from the UTF-16 form of the
    /// text, by a count that shares nothing with the reader. Returns the
    /// blob number of the text.
    pub fn script(&mut self, id: u64, text: &str, name: Option<&str>, flags: u64) -> u64 {
        self.script_at(id, text, name, flags, 0)
    }

    /// As `script`, with the fifth word of the record: the line offset in bits
    /// 31..0 and the column offset in bits 63..32.
    pub fn script_at(
        &mut self,
        id: u64,
        text: &str,
        name: Option<&str>,
        flags: u64,
        origin: u64,
    ) -> u64 {
        let units = text.encode_utf16().count() as u64;
        let blob = self.blob(4, text.as_bytes());
        let name_blob = name.map_or(0, |n| self.blob(4, n.as_bytes()));
        self.record(0x17, id, &[blob, units, name_blob, flags, origin]);
        blob
    }

    /// A `js_script` record with the four words that name its text and flags,
    /// and an origin of 0, for the streams that get the text wrong.
    pub fn script_record(&mut self, id: u64, words: [u64; 4]) {
        self.script_record_five(id, [words[0], words[1], words[2], words[3], 0]);
    }

    /// A `js_script` record of five words, with the blobs left to the caller.
    pub fn script_record_five(&mut self, id: u64, words: [u64; 5]) {
        self.record(0x17, id, &words);
    }

    /// A module: its bytes as a blob, then its record. Returns its number.
    pub fn module(&mut self, bytes: &[u8]) -> u32 {
        let blob = self.blob(3, bytes);
        self.module_record(bytes, blob)
    }

    /// The record of a module alone. Blob 0 leaves the bytes out, as a light
    /// stream may.
    pub fn module_record(&mut self, bytes: &[u8], blob: u64) -> u32 {
        self.modules += 1;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let mut words = Vec::new();
        for part in digest.chunks(8) {
            words.push(u64::from_le_bytes(part.try_into().unwrap()));
        }
        words.push(bytes.len() as u64);
        words.push(blob);
        self.record(0x20, self.modules, &words);
        self.modules as u32
    }

    /// An instance of a module; each import is `None` for a host function or
    /// the function reference of a Wasm function.
    pub fn instance(&mut self, module: u32, imports: &[Option<(u32, u32)>]) -> u32 {
        self.instances += 1;
        let number = self.instances;
        let words: Vec<u64> = imports
            .iter()
            .map(|import| match import {
                None => 0,
                Some((instance, function)) => 1 << 63 | fn_ref(*instance, *function),
            })
            .collect();
        // More than 254 imports continue in records with the same number,
        // each of which names the module again.
        let mut first = true;
        for part in words.chunks(254).chain(words.is_empty().then_some(&[][..])) {
            let mut record = vec![module as u64];
            record.extend_from_slice(part);
            self.record(0x21, number, &record);
            first = false;
        }
        let _ = first;
        number as u32
    }

    pub fn end(&mut self, reason: u64) {
        self.flush();
        let at = self.next_index();
        self.record(0x08, reason, &[at]);
    }

    pub fn checkpoint(&mut self) {
        self.flush();
        let at = self.next_index();
        self.record(0x07, 0, &[at, 5]);
    }

    /// The words, with the decisions in progress finished.
    pub fn finish(mut self) -> Vec<u64> {
        self.flush();
        self.words
    }
}

pub fn fn_ref(instance: u32, function: u32) -> u64 {
    (instance as u64) << 20 | function as u64
}
