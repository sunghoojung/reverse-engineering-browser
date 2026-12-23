//! End-to-end tests of `reb-api mcp`, the stdio MCP projection of the
//! loopback API. They stay one test binary (`--test mcp_stdio`), linked once,
//! with one child module per topic beside this file. The shared harness is in
//! support.rs.
mod agent_sessions;
mod annotations_at_scale;
mod calls_in_flight;
mod content_boundary;
mod cookbook;
mod debugger_observations;
mod large_session;
mod live_endpoint;
mod native_debugger;
mod openapi_projection;
mod permissions;
mod real_launcher;
mod session_options;
mod session_stores;
mod startup;
mod support;
mod wasm_runs;

// The JavaScript worker re-runs this harness with `--ignored --exact
// __reb_javascript_worker`, so the entry stays at the crate root, where its
// test path is the bare name.
origin_trace_backend::javascript_worker_test_entry!();
