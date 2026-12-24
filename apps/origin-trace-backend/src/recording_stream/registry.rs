//! What a stream defines before it uses it: blobs, Wasm modules and
//! instances, and JavaScript functions.
//!
//! The registry is built by passing the definition records once, in stream
//! order, and every number it hands out is checked as it arrives: blobs,
//! modules and instances count from 1 without a gap, a module names bytes the
//! stream stored and hashes to what it says, an instance names a module.
//! A decoder that resumes in the middle of a stream starts from the registry
//! as it stood there, which the index stores.
use super::{
    cursor::{Cursor, Item, Record},
    error::{Reason, Result, StreamError},
    source::WordSource,
    words::{self, MAX_BLOB_BYTES_PER_RECORD, Pos, VERSION_INPUTS_WASM, VERSION_STEPS, blob, kind},
    wtf8::Utf16Count,
};
use crate::count_text::plural;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Definitions of one kind a registry holds at most: a stream that defines
/// more is a stream this reader refuses, not one it runs out of memory on.
pub const MAX_DEFINITIONS: usize = 1 << 24;
/// The most memory the definitions of one stream may take in the reader, as
/// `Registry::heap_bytes` counts it: the tables of blobs, modules, instances
/// with their imports, and JavaScript functions, which the reader holds whole
/// while it walks and while it answers. A recording of a large site defines a
/// few hundred thousand functions (some 30 MiB); a stream that needs more than
/// this is one this reader refuses, so that a hostile or broken stream cannot
/// take the machine's memory with one record per few words.
pub const MAX_REGISTRY_BYTES: u64 = 256 << 20;
/// The most bytes of one blob the reader will hold at a time.
pub const MAX_BLOB_BYTES: u64 = 512 << 20;
/// Imports one `wasm_instance` record holds before another continues it.
const MAX_IMPORTS_PER_RECORD: usize = 254;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobInfo {
    pub number: u64,
    pub kind: u8,
    pub len: u64,
    /// Index of the `blob_begin` header.
    pub begin: u64,
    /// SHA-256 of the bytes, computed by this reader.
    pub sha256: [u8; 32],
    /// For a `source_text` blob, its length in UTF-16 units, counted by this
    /// reader from the bytes.
    pub units: Option<u64>,
    /// For a `source_text` blob, whether a surrogate stands alone in it.
    pub lone_surrogate: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInfo {
    pub number: u32,
    /// What the stream says the digest is. It has been checked against the
    /// blob, when there is one.
    pub sha256: [u8; 32],
    pub len: u64,
    /// 0 when a light stream leaves the bytes out, which the replay then has.
    pub blob: u64,
}

/// What an import is bound to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Import {
    Host,
    Wasm { instance: u32, function: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceInfo {
    pub number: u32,
    pub module: u32,
    pub imports: Vec<Import>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsFunction {
    pub number: u32,
    pub script_id: u32,
    pub literal_id: u32,
    pub start: u32,
    pub end: u32,
    pub blob: u64,
    pub flags: u64,
}

/// `js_script` flags: 1 compiled by eval, 2 a module, 4 the source has a lone
/// surrogate, 8 V8 has no source for the script, 16 compiled by the Function
/// constructor.
pub mod script_flag {
    pub const LONE_SURROGATE: u64 = 4;
    pub const NO_SOURCE: u64 = 8;
    /// Every bit this reader knows.
    pub const KNOWN: u64 = 1 | 2 | 4 | 8 | 16;
}

/// Where a script's text starts in the resource it came from, as the embedder
/// gave it: the lines and columns before it (a script inside an HTML page
/// starts below the page's first line and to the right of its first column).
/// Each is a 32-bit two's complement number, so a negative offset is possible.
/// A line and column made from a source position of the script must add them,
/// by the rules of the contract's "Scripts" section (the column offset only on
/// the first line, and not at all for a script with a `sourceURL` comment).
/// This reader turns no position into a line and column, and only reports the
/// offsets, beside the script, for a consumer that does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptOrigin {
    pub line_offset: i32,
    pub column_offset: i32,
}

impl ScriptOrigin {
    /// The fifth word of a `js_script`: the line offset in bits 31..0, the
    /// column offset in bits 63..32.
    pub fn from_word(word: u64) -> Self {
        Self {
            line_offset: word as u32 as i32,
            column_offset: (word >> 32) as u32 as i32,
        }
    }

    pub fn to_word(self) -> u64 {
        self.line_offset as u32 as u64 | (self.column_offset as u32 as u64) << 32
    }
}

/// What a `js_script` record says: where the text of one script is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsScript {
    pub id: u32,
    /// The blob number of the whole source, 0 when V8 had no text (flag 8).
    pub blob: u64,
    /// Its length in UTF-16 units, as the record says; checked against the
    /// blob when there is one.
    pub units: u64,
    /// The blob number of the name or URL, 0 for none.
    pub name_blob: u64,
    pub flags: u64,
    /// Where the text starts in its resource, from the fifth word.
    pub origin: ScriptOrigin,
    /// Index of the `js_script` record.
    pub word: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Begin {
    pub time: u64,
    pub v8_version: u64,
    /// The hash of V8's flags and, in the high half, the digest of the recorder's
    /// sources, 0 before V8 patch 0056. Only the replay program compares it.
    pub flag_hash: u64,
    /// What cannot run unrecorded: bit 0 JavaScript, bit 1 Wasm, bit 2
    /// outside inputs.
    pub coverage: u64,
    /// The version of the format.
    pub version: u64,
}

impl Begin {
    /// A light stream: the outside inputs and none of the steps.
    pub fn light(&self) -> bool {
        words::is_light(self.version)
    }

    /// A light stream that says which Wasm module or instance crossed.
    pub fn names_wasm(&self) -> bool {
        self.version == VERSION_INPUTS_WASM
    }
}

struct OpenBlob {
    number: u64,
    kind: u8,
    len: u64,
    begin: u64,
    seen: u64,
    hasher: Sha256,
    /// A `source_text` blob is counted in UTF-16 units as it streams past.
    text: Option<Utf16Count>,
}

#[derive(Default)]
pub struct Registry {
    pub begin: Option<Begin>,
    pub blobs: Vec<BlobInfo>,
    pub modules: Vec<ModuleInfo>,
    pub instances: Vec<InstanceInfo>,
    /// Indexed by function number; a number never defined is `None`.
    pub functions: Vec<Option<JsFunction>>,
    /// The `js_script` records, in stream order.
    pub scripts: Vec<JsScript>,
    /// Where each script ID stands in `scripts`.
    script_at: HashMap<u32, u32>,
    /// The blob number of `js_bytecode_table`.
    pub bytecode_table: Option<u64>,
    /// The word after the last record applied. A record before it was applied
    /// already, which is how a decoder that starts inside the stream ignores
    /// the definitions it passes again.
    pub applied_to: u64,
    /// How many imports the instances hold between them.
    pub imports: u64,
    /// The memory budget in bytes; 0 means `MAX_REGISTRY_BYTES`. Tests make
    /// it small.
    pub limit: u64,
    open: Option<OpenBlobBox>,
}

// Boxed so a registry that is not inside a blob stays small to move.
struct OpenBlobBox(Box<OpenBlob>);

impl Clone for Registry {
    fn clone(&self) -> Self {
        // A clone is taken between records, never inside a blob.
        Self {
            begin: self.begin,
            blobs: self.blobs.clone(),
            modules: self.modules.clone(),
            instances: self.instances.clone(),
            functions: self.functions.clone(),
            scripts: self.scripts.clone(),
            script_at: self.script_at.clone(),
            bytecode_table: self.bytecode_table,
            applied_to: self.applied_to,
            imports: self.imports,
            limit: self.limit,
            open: None,
        }
    }
}

fn digest_of(words: &[u64]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, word) in words.iter().take(4).enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&word.to_le_bytes());
    }
    out
}

fn bad(reason: Reason, record: &Record, message: impl Into<String>) -> StreamError {
    StreamError::at_word(reason, record.index, message)
}

impl Registry {
    pub fn blob_open(&self) -> bool {
        self.open.is_some()
    }

    /// The memory the tables take, counted from their element sizes: what
    /// the budget limits, and what a test compares with the process's growth.
    pub fn heap_bytes(&self) -> u64 {
        use std::mem::size_of;
        (self.blobs.len() * size_of::<BlobInfo>()
            + self.modules.len() * size_of::<ModuleInfo>()
            + self.instances.len() * size_of::<InstanceInfo>()
            + self.functions.len() * size_of::<Option<JsFunction>>()
            + self.scripts.len() * (size_of::<JsScript>() + 2 * size_of::<(u32, u32)>()))
            as u64
            + self.imports * size_of::<Import>() as u64
    }

    fn check_budget(&self, record: &Record) -> Result<()> {
        let limit = if self.limit == 0 {
            MAX_REGISTRY_BYTES
        } else {
            self.limit
        };
        if self.heap_bytes() > limit {
            return Err(bad(
                Reason::Limit,
                record,
                format!(
                    "the definitions of this stream take {} and this reader holds at most {limit}",
                    plural(self.heap_bytes(), "byte", "bytes")
                ),
            ));
        }
        Ok(())
    }

    pub fn blob(&self, number: u64) -> Option<&BlobInfo> {
        number
            .checked_sub(1)
            .and_then(|at| self.blobs.get(at as usize))
    }
    pub fn module(&self, number: u32) -> Option<&ModuleInfo> {
        (number as usize)
            .checked_sub(1)
            .and_then(|at| self.modules.get(at))
    }
    pub fn instance(&self, number: u32) -> Option<&InstanceInfo> {
        (number as usize)
            .checked_sub(1)
            .and_then(|at| self.instances.get(at))
    }
    pub fn function(&self, number: u32) -> Option<&JsFunction> {
        self.functions.get(number as usize).and_then(Option::as_ref)
    }
    pub fn script(&self, id: u32) -> Option<&JsScript> {
        self.script_at
            .get(&id)
            .map(|at| &self.scripts[*at as usize])
    }
    /// The first script V8 had no text for.
    pub fn first_script_without_text(&self) -> Option<&JsScript> {
        self.scripts
            .iter()
            .find(|s| s.flags & script_flag::NO_SOURCE != 0)
    }
    /// Takes a script the index stored back in, in stream order.
    pub fn push_script(&mut self, script: JsScript) {
        self.script_at.insert(script.id, self.scripts.len() as u32);
        self.scripts.push(script);
    }

    /// Takes one record. Definitions change the registry; every other record
    /// is left to its reader. While a blob is open nothing else may come.
    pub fn apply(&mut self, record: &Record) -> Result<()> {
        self.applied_to = record.index + 1 + record.count as u64;
        let h = record.header;
        let w = record.words();
        if self.open.is_some() && h.kind != kind::BLOB_DATA && h.kind != kind::BLOB_END {
            return Err(bad(
                Reason::BadBlob,
                record,
                "a record stands inside a blob",
            ));
        }
        match h.kind {
            kind::STREAM_BEGIN => {
                if record.index != 0 {
                    return Err(bad(Reason::BadStart, record, "stream_begin is not first"));
                }
                if !(h.payload == VERSION_STEPS || words::is_light(h.payload)) || w.len() != 4 {
                    return Err(bad(
                        Reason::BadStart,
                        record,
                        "stream_begin is not version 1, 2 or 3",
                    ));
                }
                self.begin = Some(Begin {
                    time: w[0],
                    v8_version: w[1],
                    flag_hash: w[2],
                    coverage: w[3],
                    version: h.payload,
                });
            }
            kind::BLOB_BEGIN => {
                if w.len() != 2 {
                    return Err(bad(Reason::BadBlob, record, "blob_begin names 2 words"));
                }
                let (number, len) = (w[0], w[1]);
                if number != self.blobs.len() as u64 + 1 {
                    return Err(bad(
                        Reason::BadBlob,
                        record,
                        format!(
                            "blob {number} follows {}",
                            plural(self.blobs.len(), "blob", "blobs")
                        ),
                    ));
                }
                if self.blobs.len() >= MAX_DEFINITIONS {
                    return Err(bad(Reason::Limit, record, "too many blobs"));
                }
                if !(blob::JS_BYTECODE_TABLE..=blob::INPUT_VALUE).contains(&(h.payload as u8))
                    || h.payload > 0xff
                {
                    return Err(bad(
                        Reason::UnknownKind,
                        record,
                        format!("blob kind {}", h.payload),
                    ));
                }
                self.open = Some(OpenBlobBox(Box::new(OpenBlob {
                    number,
                    kind: h.payload as u8,
                    len,
                    begin: record.index,
                    seen: 0,
                    hasher: Sha256::new(),
                    text: (h.payload as u8 == blob::SOURCE_TEXT).then(Utf16Count::default),
                })));
            }
            kind::BLOB_DATA => {
                let Some(open) = self.open.as_mut().map(|open| &mut *open.0) else {
                    return Err(bad(Reason::BadBlob, record, "blob_data outside a blob"));
                };
                let bytes = h.payload as usize;
                if !(1..=MAX_BLOB_BYTES_PER_RECORD).contains(&bytes) || w.len() != bytes.div_ceil(8)
                {
                    return Err(bad(
                        Reason::BadBlob,
                        record,
                        format!(
                            "blob_data of {} names {}",
                            plural(bytes, "byte", "bytes"),
                            plural(w.len(), "word", "words")
                        ),
                    ));
                }
                let mut buffer = [0u8; MAX_BLOB_BYTES_PER_RECORD];
                for (i, word) in w.iter().enumerate() {
                    buffer[i * 8..i * 8 + 8].copy_from_slice(&word.to_le_bytes());
                }
                if buffer[bytes..w.len() * 8].iter().any(|byte| *byte != 0) {
                    return Err(bad(
                        Reason::BadWord,
                        record,
                        "the padding of blob_data is not zero",
                    ));
                }
                open.seen += bytes as u64;
                if open.seen > open.len {
                    return Err(bad(
                        Reason::BadBlob,
                        record,
                        "a blob holds more bytes than it names",
                    ));
                }
                if let Some(text) = open.text.as_mut() {
                    text.feed(&buffer[..bytes]).map_err(|why| {
                        bad(
                            Reason::BadBlob,
                            record,
                            format!("source text blob {} holds {why}", open.number),
                        )
                    })?;
                }
                open.hasher.update(&buffer[..bytes]);
            }
            kind::BLOB_END => {
                let Some(OpenBlobBox(open)) = self.open.take() else {
                    return Err(bad(Reason::BadBlob, record, "blob_end outside a blob"));
                };
                if h.payload != 0 || !w.is_empty() {
                    return Err(bad(Reason::BadWord, record, "blob_end is not empty"));
                }
                if open.seen != open.len {
                    return Err(bad(
                        Reason::BadBlob,
                        record,
                        format!(
                            "a blob names {} and holds {}",
                            plural(open.len, "byte", "bytes"),
                            open.seen
                        ),
                    ));
                }
                let open = *open;
                let (units, lone_surrogate) = match open.text {
                    Some(text) => {
                        let (units, lone) = text.finish().map_err(|why| {
                            bad(
                                Reason::BadBlob,
                                record,
                                format!("source text blob {} holds {why}", open.number),
                            )
                        })?;
                        (Some(units), lone)
                    }
                    None => (None, false),
                };
                if open.kind == blob::JS_BYTECODE_TABLE && self.bytecode_table.is_none() {
                    self.bytecode_table = Some(open.number);
                }
                self.blobs.push(BlobInfo {
                    number: open.number,
                    kind: open.kind,
                    len: open.len,
                    begin: open.begin,
                    sha256: open.hasher.finalize().into(),
                    units,
                    lone_surrogate,
                });
            }
            kind::WASM_MODULE => {
                if w.len() != 6 {
                    return Err(bad(Reason::BadWord, record, "wasm_module names 6 words"));
                }
                let number = h.payload;
                if number != self.modules.len() as u64 + 1 {
                    return Err(bad(
                        Reason::Inconsistent,
                        record,
                        format!(
                            "module {number} follows {}",
                            plural(self.modules.len(), "module", "modules")
                        ),
                    ));
                }
                if self.modules.len() >= MAX_DEFINITIONS {
                    return Err(bad(Reason::Limit, record, "too many modules"));
                }
                let declared = digest_of(w);
                let module = ModuleInfo {
                    number: number as u32,
                    sha256: declared,
                    len: w[4],
                    blob: w[5],
                };
                // The page had the bytes, or the calls of the browser into the
                // streaming compilation hold them: a replay has them.
                if w[5] == 0 && self.begin.is_some_and(|b| b.names_wasm()) {
                    self.modules.push(module);
                    return Ok(());
                }
                let Some(stored) = self.blob(w[5]) else {
                    return Err(bad(
                        Reason::Undefined,
                        record,
                        format!("module {number} names blob {}, which is not stored", w[5]),
                    ));
                };
                if stored.kind != blob::WASM_MODULE_BYTES {
                    return Err(bad(
                        Reason::Inconsistent,
                        record,
                        "a module names a blob of another kind",
                    ));
                }
                if stored.len != w[4] {
                    return Err(bad(
                        Reason::Inconsistent,
                        record,
                        format!(
                            "module {number} is {} and its blob {}",
                            plural(w[4], "byte", "bytes"),
                            stored.len
                        ),
                    ));
                }
                if stored.sha256 != declared {
                    return Err(bad(
                        Reason::Inconsistent,
                        record,
                        format!("module {number}'s bytes do not hash to its digest"),
                    ));
                }
                self.modules.push(module);
            }
            kind::WASM_INSTANCE => {
                if w.is_empty() {
                    return Err(bad(
                        Reason::BadWord,
                        record,
                        "wasm_instance names no module",
                    ));
                }
                let number = h.payload as u32;
                let module = w[0] as u32;
                if w[0] >> 32 != 0 || self.module(module).is_none() {
                    return Err(bad(
                        Reason::Undefined,
                        record,
                        format!(
                            "instance {number} names module {}, which is not defined",
                            w[0]
                        ),
                    ));
                }
                let imports = w[1..].iter().map(|&word| {
                    if word >> 63 == 0 {
                        Ok(Import::Host)
                    } else if (word >> 48) & 0x7fff != 0 {
                        Err(())
                    } else {
                        let (instance, function) = words::fn_ref(word);
                        Ok(Import::Wasm { instance, function })
                    }
                });
                let mut parsed = Vec::with_capacity(w.len() - 1);
                for import in imports {
                    parsed.push(import.map_err(|()| {
                        bad(
                            Reason::BadWord,
                            record,
                            "an import word has reserved bits set",
                        )
                    })?);
                }
                match self.instances.last_mut() {
                    Some(last) if last.number == number => {
                        // More than 254 imports continue in the next record,
                        // which only follows a full one.
                        if last.imports.is_empty()
                            || !last.imports.len().is_multiple_of(MAX_IMPORTS_PER_RECORD)
                            || parsed.is_empty()
                        {
                            return Err(bad(
                                Reason::Inconsistent,
                                record,
                                format!(
                                    "instance {number} is defined again, and it did not fill a record with imports"
                                ),
                            ));
                        }
                        if last.module != module {
                            return Err(bad(
                                Reason::Inconsistent,
                                record,
                                "a continued instance names another module",
                            ));
                        }
                        self.imports += parsed.len() as u64;
                        last.imports.extend(parsed);
                    }
                    _ => {
                        if number as usize != self.instances.len() + 1 {
                            return Err(bad(
                                Reason::Inconsistent,
                                record,
                                format!(
                                    "instance {number} follows {}",
                                    plural(self.instances.len(), "instance", "instances")
                                ),
                            ));
                        }
                        if self.instances.len() >= MAX_DEFINITIONS {
                            return Err(bad(Reason::Limit, record, "too many instances"));
                        }
                        self.imports += parsed.len() as u64;
                        self.instances.push(InstanceInfo {
                            number,
                            module,
                            imports: parsed,
                        });
                    }
                }
            }
            kind::JS_FUNCTION => {
                if w.len() != 4 {
                    return Err(bad(Reason::BadWord, record, "js_function names 4 words"));
                }
                let number = h.payload as usize;
                if self.bytecode_table.is_none() {
                    return Err(bad(
                        Reason::Undefined,
                        record,
                        "a function is defined before the bytecode table",
                    ));
                }
                if number >= MAX_DEFINITIONS || number > self.functions.len() + (1 << 22) {
                    return Err(bad(Reason::Limit, record, "function number too large"));
                }
                if self
                    .blob(w[2])
                    .is_none_or(|b| b.kind != blob::JS_FUNCTION_CODE)
                {
                    return Err(bad(
                        Reason::Undefined,
                        record,
                        format!(
                            "function {number} names blob {}, which is not stored code",
                            w[2]
                        ),
                    ));
                }
                let script = w[0] as u32;
                // Script ID 0 is no script, so no `js_script` stands for it.
                if script != 0 && !self.script_at.contains_key(&script) {
                    return Err(bad(
                        Reason::Undefined,
                        record,
                        format!(
                            "function {number} names script {script}, which has no js_script before it"
                        ),
                    ));
                }
                if self.functions.len() <= number {
                    self.functions.resize(number + 1, None);
                }
                if self.functions[number].is_some() {
                    return Err(bad(
                        Reason::Inconsistent,
                        record,
                        format!("function {number} is defined twice"),
                    ));
                }
                self.functions[number] = Some(JsFunction {
                    number: number as u32,
                    script_id: w[0] as u32,
                    literal_id: (w[0] >> 32) as u32,
                    start: w[1] as u32,
                    end: (w[1] >> 32) as u32,
                    blob: w[2],
                    flags: w[3],
                });
            }
            kind::JS_SCRIPT => self.apply_script(record)?,
            _ => {}
        }
        if matches!(
            h.kind,
            kind::BLOB_END
                | kind::WASM_MODULE
                | kind::WASM_INSTANCE
                | kind::JS_FUNCTION
                | kind::JS_SCRIPT
        ) {
            self.check_budget(record)?;
        }
        Ok(())
    }
}

impl Registry {
    /// `js_script`: where the whole source of one script is, once per script
    /// and stream, before the first function that names it.
    fn apply_script(&mut self, record: &Record) -> Result<()> {
        let w = record.words();
        // Five words, and no other count: the fifth is where the text starts
        // in its resource (`ScriptOrigin`). A record of four came from a
        // recorder before the origin was recorded, which the contract does not
        // describe and no recording outside the build checks holds.
        if w.len() != 5 {
            return Err(bad(
                Reason::BadWord,
                record,
                format!("js_script names 5 words, not {}", w.len()),
            ));
        }
        let origin = ScriptOrigin::from_word(w[4]);
        let id = u32::try_from(record.header.payload).map_err(|_| {
            bad(
                Reason::BadWord,
                record,
                "a js_script names a script ID that is not 32 bits",
            )
        })?;
        let (blob_number, units, name_blob, flags) = (w[0], w[1], w[2], w[3]);
        if self.script_at.contains_key(&id) {
            return Err(bad(
                Reason::Inconsistent,
                record,
                format!("script {id} is stored twice"),
            ));
        }
        if self.scripts.len() >= MAX_DEFINITIONS {
            return Err(bad(Reason::Limit, record, "too many scripts"));
        }
        let lone_flag = flags & script_flag::LONE_SURROGATE != 0;
        if flags & script_flag::NO_SOURCE != 0 {
            // V8 had no source for the script: the blob and the length are 0,
            // and there is no text for a lone surrogate to stand in.
            if blob_number != 0 || units != 0 || lone_flag {
                return Err(bad(
                    Reason::Inconsistent,
                    record,
                    format!(
                        "script {id} has no source (flag 8) and names blob {blob_number}, length {units} and flags {flags:#x}"
                    ),
                ));
            }
        } else if blob_number == 0 {
            // An empty source is a blob of no bytes, never blob 0.
            return Err(bad(
                Reason::BadWord,
                record,
                format!("script {id} names no source blob and has no flag 8 that says V8 had none"),
            ));
        } else {
            let Some(blob) = self.blob(blob_number) else {
                return Err(bad(
                    Reason::Undefined,
                    record,
                    format!("script {id} names blob {blob_number}, which was not stored"),
                ));
            };
            let Some(held) = blob.units.filter(|_| blob.kind == words::blob::SOURCE_TEXT) else {
                return Err(bad(
                    Reason::Undefined,
                    record,
                    format!("script {id} names blob {blob_number}, which is not source text"),
                ));
            };
            if held != units {
                return Err(bad(
                    Reason::Inconsistent,
                    record,
                    format!(
                        "script {id} says {} and blob {blob_number} holds {held}",
                        plural(units, "UTF-16 unit", "UTF-16 units")
                    ),
                ));
            }
            if lone_flag != blob.lone_surrogate {
                return Err(bad(
                    Reason::Inconsistent,
                    record,
                    format!(
                        "script {id} {} a lone surrogate (flag 4) and blob {blob_number} {}",
                        if lone_flag { "has" } else { "has none of" },
                        if blob.lone_surrogate {
                            "holds one"
                        } else {
                            "holds none"
                        }
                    ),
                ));
            }
            if name_blob == blob_number {
                return Err(bad(
                    Reason::Inconsistent,
                    record,
                    format!("script {id} has one blob for its source and its name"),
                ));
            }
        }
        if name_blob != 0
            && self
                .blob(name_blob)
                .is_none_or(|b| b.kind != words::blob::SOURCE_TEXT)
        {
            return Err(bad(
                Reason::Undefined,
                record,
                format!("script {id} names blob {name_blob} for its name, which is not text"),
            ));
        }
        self.push_script(JsScript {
            id,
            blob: blob_number,
            units,
            name_blob,
            flags,
            origin,
            word: record.index,
        });
        Ok(())
    }
}

/// The bytes of one stored blob, read from the stream. A reader that wants
/// only the middle of a large blob still pays for the whole of it, which is
/// why the size is bounded.
pub fn blob_bytes(src: &dyn WordSource, info: &BlobInfo, limit: u64) -> Result<Vec<u8>> {
    if info.len > limit.min(MAX_BLOB_BYTES) {
        return Err(StreamError::at_word(
            Reason::Limit,
            info.begin,
            format!(
                "blob {} is {} bytes, more than the reader holds",
                info.number, info.len
            ),
        ));
    }
    let mut cursor = Cursor::at(src, Pos::new(info.begin, 0))?;
    let mut record = Record::empty();
    cursor.take_record(&mut record)?;
    let mut bytes = Vec::with_capacity(info.len as usize);
    loop {
        match cursor.peek()? {
            Item::Record(header, _) if header.kind == kind::BLOB_DATA => {
                cursor.take_record(&mut record)?;
                let n = header.payload as usize;
                for word in record.words() {
                    bytes.extend_from_slice(&word.to_le_bytes());
                }
                bytes.truncate(bytes.len() - (record.count * 8 - n));
            }
            Item::Record(header, _) if header.kind == kind::BLOB_END => break,
            _ => {
                return Err(StreamError::at(
                    Reason::BadBlob,
                    cursor.pos(),
                    "a blob is cut short",
                ));
            }
        }
        if bytes.len() as u64 > info.len {
            return Err(StreamError::at_word(
                Reason::BadBlob,
                info.begin,
                "a blob is longer than it names",
            ));
        }
    }
    if bytes.len() as u64 != info.len {
        return Err(StreamError::at_word(
            Reason::BadBlob,
            info.begin,
            "a blob is shorter than it names",
        ));
    }
    Ok(bytes)
}
