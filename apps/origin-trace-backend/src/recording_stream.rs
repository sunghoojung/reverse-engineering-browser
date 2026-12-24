//! The reader of native recording streams
//! ([`protocol/native-recording-stream-v1.md`](../../../protocol/native-recording-stream-v1.md)).
//!
//! A stream says what one V8 isolate's thread executed, as decisions and
//! records. This module turns it back into the execution: the container
//! reader (`source`) gives words with bounded memory, the cursor (`cursor`)
//! gives decisions and records, the registry (`registry`) keeps definitions,
//! and the walker (`walk`) runs the stored code against the stream and tells
//! a [`walk::Sink`] what happened. Everything else in this module is a sink or
//! a way to start a walker somewhere else.
//!
//! The module offers the whole reader, of which the app calls the five
//! queries and the verdict: the rest (memory sources, word encoders, state
//! and entry accessors, a walker from the start) is what the tests and the
//! next caller use, so dead code is allowed here and nowhere else.
#![allow(dead_code)]

pub mod build;
pub mod chunk_check;
pub mod code_cache;
pub mod cursor;
pub mod dispatch;
pub mod dispatch_tree;
pub mod error;
pub mod follow;
pub mod index;
pub mod inputs;
pub mod js_code;
pub mod js_place;
pub mod query;
pub mod reader;
pub mod registry;
pub mod replay_point;
pub mod replay_values;
pub mod replays;
pub mod script_text;
pub mod service;
pub mod source;
pub mod source_read;
pub mod stats;
pub mod steps;
pub mod switch_labels;
pub mod verify;
pub mod walk;
mod walk_call;
mod walk_js;
mod walk_wasm;
pub mod wasm_map;
pub mod words;
pub mod wtf8;

#[cfg(test)]
pub(crate) mod tests;
