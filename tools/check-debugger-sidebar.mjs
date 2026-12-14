#!/usr/bin/env node
// Sources debugger sidebar behavior (apps/research-ui/debugger_sidebar.js).
// Each case loads the shipped script into a fresh linkedom document with real
// timers, a stub backend that holds an event store of byte-addressed records,
// and stub Traffic and Console globals. Not rendered QA: layout, focus and
// WebKit behavior are test31 in tools/origin-trace-rendered-ui.
// An optional argument names another copy of the script (its parts and
// stylesheet are read from beside it, and a part missing there counts as empty,
// so a copy from before the split runs alone), and REB_DEBUGGER_CASE runs only
// the cases whose name contains it, so a case can be shown to fail without its
// fix:
//   REB_DEBUGGER_CASE=stored node tools/check-debugger-sidebar.mjs old/debugger_sidebar.js
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
//
// The command line, the stub backend and the helpers live in
// debugger-sidebar-check/harness.mjs. The case modules beside it run one at a
// time in the order imported below.
import {results} from './debugger-sidebar-check/harness.mjs';

await import('./debugger-sidebar-check/reads-and-requests.mjs');
await import('./debugger-sidebar-check/threads-and-sections.mjs');
await import('./debugger-sidebar-check/kept-place-and-cancelling.mjs');
await import('./debugger-sidebar-check/show-older-and-arming.mjs');
await import('./debugger-sidebar-check/show-observation-and-flags.mjs');

console.log(`PASS debugger sidebar: ${results.length} cases with real timers (offline DOM model; no rendered layout claimed)`);
for (const name of results) console.log(`  ${name}`);
