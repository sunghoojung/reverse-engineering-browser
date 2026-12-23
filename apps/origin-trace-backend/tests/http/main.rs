//! HTTP integration tests of the Origin Trace backend. They stay one test
//! binary (`--test http`), linked once, with one child module per topic
//! beside this file. The shared backend harness and fixtures are in
//! support.rs and its children.
mod analysis_catalog;
mod analyst;
mod api_collection;
mod artifacts;
mod backend_map;
mod browser_control;
mod capture;
mod cli;
mod concurrent_reads;
mod cookie_provenance;
mod cut_sources;
#[cfg(unix)]
mod damaged_indexes;
mod decoder;
mod deobfuscator_worker;
#[cfg(unix)]
mod error_codes;
mod events;
mod evidence_comparison;
mod evidence_export;
mod evidence_export_integrity;
mod evidence_package;
mod float32;
mod graph_layout;
mod js_invocation_live;
mod js_invocation_sites;
mod lone_surrogates;
mod openapi_contract;
mod openapi_responses;
mod origin_trace;
mod owned_vm;
mod polling;
mod recording;
mod redirect_stops;
mod request_har;
mod requests;
mod retired_cdp;
mod session;
mod session_completeness;
mod session_summary;
mod source_facts;
mod source_format;
mod stored_files;
mod support;
mod transport;
mod unseen_ends;
mod vm_analysis;
mod vm_lexical;
mod vm_states;
mod vm_workspace;
mod wasm_analysis;
mod wasm_annotations;
mod wasm_inspection;
mod wasm_names;
mod wasm_runs;
mod websockets;
mod worker_answers;
mod workspace_lease;
mod xrefs;

// The JavaScript worker re-runs this harness with `--ignored --exact
// __reb_javascript_worker`, so the entry stays at the crate root, where its
// test path is the bare name.
origin_trace_backend::javascript_worker_test_entry!();
