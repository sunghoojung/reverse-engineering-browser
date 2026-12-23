//! The stored code a decoder looks up while it walks, parsed once and kept
//! within a byte budget.
//!
//! A stream defines its code in itself: Wasm modules and JavaScript function
//! bytecode are blobs. A walker asks for the map of one function by number and
//! this cache reads the blob from the stream, parses it and remembers the
//! result. When the budget is used up everything but the bytecode table is
//! dropped and parsed again when asked for, so a stream with more code than
//! fits still decodes, only slower.
//!
//! One cache serves every stream the service opens, and a blob number means
//! something only in the stream that gave it. Everything here is therefore
//! kept by the SHA-256 the reader computed over the bytes it was parsed from.
use super::{
    error::{Reason, Result, StreamError},
    js_code::{BytecodeTable, JsCode},
    registry::{Registry, blob_bytes},
    source::WordSource,
    wasm_map::{WasmFn, WasmModule},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Bytes of parsed code kept at most.
pub const CACHE_BUDGET: usize = 256 << 20;

type Digest = [u8; 32];

#[derive(Default)]
struct Inner {
    weight: usize,
    table: Option<(Digest, Arc<BytecodeTable>)>,
    modules: HashMap<Digest, Arc<WasmModule>>,
    wasm: HashMap<(Digest, u32), Arc<WasmFn>>,
    /// By the bytecode table it was parsed with, then by its own bytes.
    js: HashMap<(Digest, Digest), Arc<JsCode>>,
}

#[derive(Default)]
pub struct CodeCache {
    inner: Mutex<Inner>,
}

impl CodeCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn reserve(inner: &mut Inner, weight: usize) {
        if inner.weight + weight > CACHE_BUDGET {
            inner.modules.clear();
            inner.wasm.clear();
            inner.js.clear();
            inner.weight = 0;
        }
        inner.weight += weight;
    }

    pub fn table(&self, src: &dyn WordSource, reg: &Registry) -> Result<Arc<BytecodeTable>> {
        let number = reg.bytecode_table.ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                "the stream has no bytecode table before its first function",
            )
        })?;
        let info = reg.blob(number).unwrap();
        if let Some((digest, table)) = &self.inner.lock().unwrap().table
            && *digest == info.sha256
        {
            return Ok(table.clone());
        }
        let bytes = blob_bytes(src, info, 64 << 20)?;
        let table = Arc::new(BytecodeTable::parse(&bytes)?);
        self.inner.lock().unwrap().table = Some((info.sha256, table.clone()));
        Ok(table)
    }

    pub fn js(&self, src: &dyn WordSource, reg: &Registry, function: u32) -> Result<Arc<JsCode>> {
        let info = reg.function(function).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("function {function} is entered and was never defined"),
            )
        })?;
        let table = self.table(src, reg)?;
        let blob = reg.blob(info.blob).unwrap();
        // `table` found the number.
        let table_blob = reg.blob(reg.bytecode_table.unwrap()).unwrap();
        let key = (table_blob.sha256, blob.sha256);
        if let Some(code) = self.inner.lock().unwrap().js.get(&key) {
            return Ok(code.clone());
        }
        let bytes = blob_bytes(src, blob, 64 << 20)?;
        let code = Arc::new(JsCode::parse(&bytes, &table).map_err(|mut error| {
            error.message = format!("function {function}: {}", error.message);
            error
        })?);
        let weight = code.insns.len() * 24 + code.bytecode_len as usize * 4 + 256;
        let mut inner = self.inner.lock().unwrap();
        Self::reserve(&mut inner, weight);
        inner.js.insert(key, code.clone());
        Ok(code)
    }

    pub fn module(
        &self,
        src: &dyn WordSource,
        reg: &Registry,
        number: u32,
    ) -> Result<Arc<WasmModule>> {
        let info = reg.module(number).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("module {number} was never defined"),
            )
        })?;
        if let Some(module) = self.inner.lock().unwrap().modules.get(&info.sha256) {
            return Ok(module.clone());
        }
        // A light stream leaves out the bytes the page itself had.
        let blob = reg.blob(info.blob).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("the bytes of module {number} are not in the stream"),
            )
        })?;
        let bytes = blob_bytes(src, blob, super::registry::MAX_BLOB_BYTES)?;
        let weight = bytes.len() + 64;
        let module = Arc::new(WasmModule::parse(bytes).map_err(|mut error| {
            error.message = format!("module {number}: {}", error.message);
            error
        })?);
        let mut inner = self.inner.lock().unwrap();
        Self::reserve(&mut inner, weight);
        inner.modules.insert(info.sha256, module.clone());
        Ok(module)
    }

    pub fn wasm(
        &self,
        src: &dyn WordSource,
        reg: &Registry,
        module: u32,
        function: u32,
    ) -> Result<Arc<WasmFn>> {
        let info = reg.module(module).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("module {module} was never defined"),
            )
        })?;
        let key = (info.sha256, function);
        if let Some(map) = self.inner.lock().unwrap().wasm.get(&key) {
            return Ok(map.clone());
        }
        let parsed = self.module(src, reg, module)?;
        let map = Arc::new(parsed.function(function).map_err(|mut error| {
            error.message = format!("module {module}: {}", error.message);
            error
        })?);
        let mut inner = self.inner.lock().unwrap();
        Self::reserve(&mut inner, map.weight());
        inner.wasm.insert(key, map.clone());
        Ok(map)
    }
}
