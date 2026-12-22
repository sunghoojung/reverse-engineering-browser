//! The words of a recording stream and what each one is
//! (`protocol/native-recording-stream-v1.md`, "Words").
//!
//! A word is classified from its top two bits alone, so a reader can walk a
//! stream without knowing a record kind: a branch word holds decisions, a
//! header says how many words follow it, and the one-word JavaScript entry
//! stands alone.

/// Decisions in one branch word: bit 62 is the highest the marker can reach.
pub const MAX_BRANCH_BITS: u32 = 62;
/// The most words one record can name after its header.
pub const MAX_RECORD_WORDS: usize = 255;
/// Bytes in one `blob_data` record at most.
pub const MAX_BLOB_BYTES_PER_RECORD: usize = 2040;
/// Words of one native event record.
pub const EVENT_WORDS: usize = 40;
/// "No caller" in an entry or a Wasm record.
pub const NO_CALLER: u32 = u32::MAX;
/// The Wasm function prologue, as a module offset.
pub const PROLOGUE: u32 = u32::MAX;
/// The version of a stream that says what the thread executed.
pub const VERSION_STEPS: u64 = 1;
/// The first version of a light stream: the outside inputs and none of the
/// steps.
pub const VERSION_INPUTS: u64 = 2;
/// A light stream that also says which `WebAssembly.Module` or `Instance`
/// crossed.
pub const VERSION_INPUTS_WASM: u64 = 3;
/// "None" in a `js_switch` payload.
pub const SWITCH_NONE: u64 = (1 << 48) - 1;

/// Whether streams of this version hold the outside inputs and no step.
pub fn is_light(version: u64) -> bool {
    matches!(version, VERSION_INPUTS | VERSION_INPUTS_WASM)
}

/// Record kinds.
pub mod kind {
    pub const STREAM_BEGIN: u8 = 0x01;
    pub const TIME: u8 = 0x02;
    pub const EVENT: u8 = 0x03;
    pub const BLOB_BEGIN: u8 = 0x04;
    pub const BLOB_DATA: u8 = 0x05;
    pub const BLOB_END: u8 = 0x06;
    pub const CHECKPOINT: u8 = 0x07;
    pub const STREAM_END: u8 = 0x08;
    pub const TASK_BEGIN: u8 = 0x09;
    pub const TASK_END: u8 = 0x0a;
    pub const JS_FUNCTION: u8 = 0x10;
    pub const JS_ENTRY_WIDE: u8 = 0x11;
    pub const JS_SWITCH: u8 = 0x12;
    pub const JS_UNWIND: u8 = 0x13;
    pub const JS_CATCH: u8 = 0x14;
    pub const JS_REALM: u8 = 0x15;
    pub const JS_UNCOVERED: u8 = 0x16;
    pub const JS_SCRIPT: u8 = 0x17;
    pub const WASM_MODULE: u8 = 0x20;
    pub const WASM_INSTANCE: u8 = 0x21;
    pub const WASM_ENTER: u8 = 0x22;
    pub const WASM_CALLEE: u8 = 0x23;
    pub const WASM_CALLEE_HOST: u8 = 0x24;
    pub const WASM_TRAP: u8 = 0x25;
    pub const WASM_LAND: u8 = 0x26;
    pub const WASM_UNWIND: u8 = 0x27;
    pub const WASM_STOP: u8 = 0x28;
    pub const WASM_GROW: u8 = 0x29;
    pub const WASM_SUSPEND: u8 = 0x2a;
    pub const WASM_RESUME: u8 = 0x2b;
    pub const HOST_ENTITY: u8 = 0x30;
    pub const HOST_SLOTS: u8 = 0x31;
    pub const HOST_CALL: u8 = 0x32;
    pub const HOST_RETURN: u8 = 0x33;
    pub const HOST_ENTER: u8 = 0x34;
    pub const HOST_EXIT: u8 = 0x35;
    pub const HOST_BUFFER: u8 = 0x36;
    pub const HOST_SETTLE: u8 = 0x37;
    pub const HOST_CALLBACK: u8 = 0x38;
    pub const HOST_READ: u8 = 0x39;
    pub const HOST_LABEL: u8 = 0x3a;
    pub const HOST_WRITE: u8 = 0x3b;
    pub const HOST_GET: u8 = 0x3c;
    /// The next words of the outside input record before it, which has more
    /// than 255 words.
    pub const HOST_MORE: u8 = 0x3d;
    /// Where the page's code made the calls of the embedder that follow. Only
    /// a light stream has it.
    pub const HOST_PLACE: u8 = 0x3e;
    /// The first and last kind of the outside inputs.
    pub const HOST_FIRST: u8 = 0x30;
    pub const HOST_LAST: u8 = HOST_MORE;
}

/// Blob kinds.
pub mod blob {
    pub const JS_BYTECODE_TABLE: u8 = 1;
    pub const JS_FUNCTION_CODE: u8 = 2;
    pub const WASM_MODULE_BYTES: u8 = 3;
    pub const SOURCE_TEXT: u8 = 4;
    pub const INPUT_VALUE: u8 = 5;
}

/// The name a record kind goes by in results.
pub fn kind_name(kind: u8) -> &'static str {
    use self::kind::*;
    match kind {
        STREAM_BEGIN => "stream_begin",
        TIME => "time",
        EVENT => "event",
        BLOB_BEGIN => "blob_begin",
        BLOB_DATA => "blob_data",
        BLOB_END => "blob_end",
        CHECKPOINT => "checkpoint",
        STREAM_END => "stream_end",
        TASK_BEGIN => "task_begin",
        TASK_END => "task_end",
        JS_FUNCTION => "js_function",
        JS_ENTRY_WIDE => "js_entry_wide",
        JS_SWITCH => "js_switch",
        JS_UNWIND => "js_unwind",
        JS_CATCH => "js_catch",
        JS_REALM => "js_realm",
        JS_UNCOVERED => "js_uncovered",
        JS_SCRIPT => "js_script",
        WASM_MODULE => "wasm_module",
        WASM_INSTANCE => "wasm_instance",
        WASM_ENTER => "wasm_enter",
        WASM_CALLEE => "wasm_callee",
        WASM_CALLEE_HOST => "wasm_callee_host",
        WASM_TRAP => "wasm_trap",
        WASM_LAND => "wasm_land",
        WASM_UNWIND => "wasm_unwind",
        WASM_STOP => "wasm_stop",
        WASM_GROW => "wasm_grow",
        WASM_SUSPEND => "wasm_suspend",
        WASM_RESUME => "wasm_resume",
        HOST_ENTITY => "host_entity",
        HOST_SLOTS => "host_slots",
        HOST_CALL => "host_call",
        HOST_RETURN => "host_return",
        HOST_ENTER => "host_enter",
        HOST_EXIT => "host_exit",
        HOST_BUFFER => "host_buffer",
        HOST_SETTLE => "host_settle",
        HOST_CALLBACK => "host_callback",
        HOST_READ => "host_read",
        HOST_LABEL => "host_label",
        HOST_WRITE => "host_write",
        HOST_GET => "host_get",
        HOST_MORE => "host_more",
        HOST_PLACE => "host_place",
        _ => "unknown",
    }
}

/// Whether this reader decodes the kind. A stream with a kind it only steps
/// over is reported as not fully understood.
pub fn kind_known(kind: u8) -> bool {
    !matches!(kind_name(kind), "unknown" | "reserved")
}

/// What one word is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// Decisions, oldest highest: the highest set bit is the marker. The
    /// count can be 0 (the value 1).
    Branch { bits: u32 },
    /// One JavaScript function entry.
    Entry(Entry),
    /// A record header.
    Header(Header),
    /// The value 0, which no writer stores.
    Invalid,
}

/// A record header: the words it names follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    /// Words that follow the header.
    pub count: u8,
    pub payload: u64,
}

/// The one-word JavaScript entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub route: u8,
    pub function: u32,
    pub caller: u32,
}

impl Header {
    pub fn encode(self) -> u64 {
        (1 << 63) | ((self.kind as u64 & 0x3f) << 56) | ((self.count as u64) << 48) | self.payload
    }
}

impl Entry {
    pub fn encode(self) -> u64 {
        (3 << 62)
            | ((self.route as u64 & 3) << 60)
            | ((self.function as u64 & 0x0fff_ffff) << 32)
            | self.caller as u64
    }
}

pub fn classify(word: u64) -> Word {
    if word == 0 {
        return Word::Invalid;
    }
    if word >> 63 == 0 {
        return Word::Branch {
            bits: 63 - word.leading_zeros(),
        };
    }
    if (word >> 62) & 1 == 1 {
        return Word::Entry(Entry {
            route: ((word >> 60) & 3) as u8,
            function: ((word >> 32) & 0x0fff_ffff) as u32,
            caller: word as u32,
        });
    }
    Word::Header(Header {
        kind: ((word >> 56) & 0x3f) as u8,
        count: ((word >> 48) & 0xff) as u8,
        payload: word & ((1 << 48) - 1),
    })
}

/// A place in a stream: `bits` decisions into the branch word at index
/// `word`. A branch word that is used up is the start of the next word, so
/// every place has one spelling and places compare as pairs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub word: u64,
    pub bits: u32,
}

impl Pos {
    pub const ZERO: Pos = Pos { word: 0, bits: 0 };
    pub fn new(word: u64, bits: u32) -> Self {
        Self { word, bits }
    }
}

/// The two halves of a Wasm function reference: the instance number in bits
/// 47..20 and the function index in bits 19..0.
pub fn fn_ref(value: u64) -> (u32, u32) {
    (
        ((value >> 20) & 0x0fff_ffff) as u32,
        (value & 0xf_ffff) as u32,
    )
}

pub fn fn_ref_encode(instance: u32, function: u32) -> u64 {
    ((instance as u64 & 0x0fff_ffff) << 20) | (function as u64 & 0xf_ffff)
}

/// The number of bits a symbol with values 0..=`n` takes, at least one.
pub fn symbol_width(n: u32) -> u32 {
    (32 - n.leading_zeros()).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_each_kind_of_word() {
        assert_eq!(classify(0), Word::Invalid);
        assert_eq!(classify(1), Word::Branch { bits: 0 });
        assert_eq!(classify(0b1011), Word::Branch { bits: 3 });
        assert_eq!(classify(1 << 62), Word::Branch { bits: 62 });
        let header = Header {
            kind: kind::WASM_TRAP,
            count: 2,
            payload: 0xabc,
        };
        assert_eq!(classify(header.encode()), Word::Header(header));
        let entry = Entry {
            route: 3,
            function: 0x0fff_ffff,
            caller: u32::MAX,
        };
        assert_eq!(classify(entry.encode()), Word::Entry(entry));
    }

    #[test]
    fn symbol_widths_hold_zero_to_n() {
        assert_eq!(symbol_width(0), 1);
        assert_eq!(symbol_width(1), 1);
        assert_eq!(symbol_width(2), 2);
        assert_eq!(symbol_width(3), 2);
        assert_eq!(symbol_width(4), 3);
        assert_eq!(symbol_width(65520), 16);
    }

    #[test]
    fn function_references_round_trip() {
        assert_eq!(fn_ref(fn_ref_encode(7, 123456)), (7, 123456));
    }
}
