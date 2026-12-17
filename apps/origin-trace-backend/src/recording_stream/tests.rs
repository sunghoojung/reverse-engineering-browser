//! Tests of the reader against independent writers and executors.
mod asm;
mod cases;
mod damage;
mod decode;
pub(crate) mod files;
mod fuzz;
mod golden;
mod inputs;
mod js_cases;
mod js_ref;
mod large;
pub(crate) mod reader;
mod reference;
mod service;
mod verdicts;
mod writer;
