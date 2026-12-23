//! `WebAssembly.Module` and `WebAssembly.Instance` objects that cross towards
//! the page, and the ends of the page's asynchronous Wasm calls.
//!
//! A stream of steps holds every module and instance, so an object only names
//! its record. A light stream holds what a replay cannot make: from version 3
//! an object says which call of the page made it, and a module no call of the
//! page made has its bytes in the stream.
use super::{Cell, Inputs, Reader};
use crate::recording_stream::{error::Result, registry::Registry};

const MODULE: u64 = 1;
const INSTANCE: u64 = 2;
/// The compile-time imports a module can take, one bit each, and the one that
/// has a name of its own: the string constants.
const COMPILE_IMPORTS: u64 = 0x3f;
const STRING_CONSTANTS: u64 = 1 << 1;

/// The value of an `int` cell, which holds it in the low 56 bits.
fn int(r: &mut Reader) -> Result<u64> {
    r.int()?;
    Ok(r.rec.words[r.at - 1] & ((1 << 56) - 1))
}

impl Inputs {
    /// The cells after the name of a Wasm object.
    pub(super) fn wasm_object(&mut self, r: &mut Reader, reg: &Registry) -> Result<()> {
        let which = int(r)?;
        let number = u32::try_from(int(r)?).unwrap_or(0);
        if !reg.begin.is_some_and(|b| b.names_wasm()) {
            let held = match which {
                MODULE => reg.module(number).is_some(),
                INSTANCE => reg.instance(number).is_some(),
                _ => false,
            };
            return if held {
                Ok(())
            } else {
                Err(r.bad("a Wasm object names no record of the stream"))
            };
        }
        let Some(module) = reg
            .module(number)
            .filter(|_| matches!(which, MODULE | INSTANCE))
        else {
            return Err(r.bad("a Wasm object names no module of the stream"));
        };
        let call = int(r)?;
        if call != 0 && call != self.wasm_call {
            return Err(r.bad(format!(
                "a Wasm object is of call {call}, and the last call that went on is {}",
                self.wasm_call
            )));
        }
        // The first object of a module says where its bytes come from. Later
        // ones find them where the replay already has them.
        let first = u64::from(number) > self.wasm_named;
        self.wasm_named = self.wasm_named.max(number.into());
        if call != 0 {
            return Ok(());
        }
        if which == INSTANCE {
            return Err(r.bad("a Wasm instance names no call of the page"));
        }
        if first && module.blob == 0 {
            return Err(r.bad(format!(
                "module {number} came from outside the page and its bytes are not in the stream"
            )));
        }
        // A text too long to keep is a mark, as in a value.
        let text = |c| matches!(c, Cell::Str | Cell::NotKept(_));
        r.expect("a string or undefined", |c| text(c) || c == Cell::Undefined)?;
        let imports = int(r)?;
        if imports & !COMPILE_IMPORTS != 0 {
            return Err(r.bad("a Wasm module names an unknown compile-time import"));
        }
        if imports & STRING_CONSTANTS != 0 {
            r.expect("a string", text)?;
        } else {
            r.expect("undefined", |c| c == Cell::Undefined)?;
        }
        Ok(())
    }
}

/// `host_read` of kind 12: V8 went on with an asynchronous Wasm call of the
/// page. Bit 0 of `flags` says that the instantiation ended, not the
/// compilation.
pub(super) fn call_went_on(r: &mut Reader, flags: u32) -> Result<()> {
    if flags > 1 {
        return Err(r.bad("the end of a Wasm call sets a flag its layout reserves"));
    }
    let call = r.raw()?;
    if call == 0 {
        return Err(r.bad("the end of a Wasm call names no call"));
    }
    r.wasm_call = Some(call);
    Ok(())
}
