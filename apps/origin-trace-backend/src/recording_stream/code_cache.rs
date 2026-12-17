//! The stored code a decoder looks up while it walks, parsed once and kept
//! within a byte budget.
//!
//! A stream defines its code in itself: Wasm modules and JavaScript function
//! bytecode are blobs. A walker asks for the map of one function by number and
//! this cache reads the blob from the stream, parses it and remembers the
//! result. When the budget is used up everything but the bytecode table is
//! dropped and parsed again when asked for, so a stream with more code than
//! fits still decodes, only slower.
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

#[derive(Default)]
struct Inner {
    weight: usize,
    table: Option<(u64, Arc<BytecodeTable>)>,
    modules: HashMap<u64, Arc<WasmModule>>,
    wasm: HashMap<(u64, u32), Arc<WasmFn>>,
    js: HashMap<u64, Arc<JsCode>>,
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
        if let Some((n, table)) = &self.inner.lock().unwrap().table
            && *n == number
        {
            return Ok(table.clone());
        }
        let info = reg.blob(number).unwrap();
        let bytes = blob_bytes(src, info, 64 << 20)?;
        let table = Arc::new(BytecodeTable::parse(&bytes)?);
        self.inner.lock().unwrap().table = Some((number, table.clone()));
        Ok(table)
    }

    pub fn js(&self, src: &dyn WordSource, reg: &Registry, function: u32) -> Result<Arc<JsCode>> {
        let info = reg.function(function).ok_or_else(|| {
            StreamError::new(
                Reason::Undefined,
                format!("function {function} is entered and was never defined"),
            )
        })?;
        if let Some(code) = self.inner.lock().unwrap().js.get(&info.blob) {
            return Ok(code.clone());
        }
        let table = self.table(src, reg)?;
        let blob = reg.blob(info.blob).unwrap();
        let bytes = blob_bytes(src, blob, 64 << 20)?;
        let code = Arc::new(JsCode::parse(&bytes, &table).map_err(|mut error| {
            error.message = format!("function {function}: {}", error.message);
            error
        })?);
        let weight = code.insns.len() * 24 + code.bytecode_len as usize * 4 + 256;
        let mut inner = self.inner.lock().unwrap();
        Self::reserve(&mut inner, weight);
        inner.js.insert(info.blob, code.clone());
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
        if let Some(module) = self.inner.lock().unwrap().modules.get(&info.blob) {
            return Ok(module.clone());
        }
        let blob = reg.blob(info.blob).unwrap();
        let bytes = blob_bytes(src, blob, super::registry::MAX_BLOB_BYTES)?;
        let weight = bytes.len() + 64;
        let module = Arc::new(WasmModule::parse(bytes).map_err(|mut error| {
            error.message = format!("module {number}: {}", error.message);
            error
        })?);
        let mut inner = self.inner.lock().unwrap();
        Self::reserve(&mut inner, weight);
        inner.modules.insert(info.blob, module.clone());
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
        let key = (info.blob, function);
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
