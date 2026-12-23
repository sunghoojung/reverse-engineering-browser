#!/usr/bin/env node
// Every route the page asks for is answered in the stored window (reb://). The
// app forwards a route to its bundled backend, answers it itself, or says that
// it needs a live session (StoredEvidenceBackend.swift). A route in none of
// these gets the scheme handler's 404, which is how cross-references and the
// Flow graph were missing from every ended session although the backend the app
// runs over it answers both.
import assert from 'node:assert/strict';
import {readdirSync, readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const read = path => readFileSync(join(root, path), 'utf8');

// What a stored window cannot do, and why. A route is refused there only when
// it is named here as well, so one the backend could answer is not refused
// without a decision.
const NEEDS_A_LIVE_SESSION = {
  '/api/capture/actions': 'stops or clears a running capture',
  '/api/session/actions': 'drives the capture browser',
  '/api/native-console/actions': 'runs commands in a browser of the session',
  '/api/native-console/document-start': 'reads the scripts armed in that browser',
  '/api/vm-debugger/actions': 'runs the example VM program, not a stored session',
  '/api/vm-debugger/trace': 'reads that program\u2019s run',
};
// Answered by the app itself with a state that says what is missing.
const SAYS_UNAVAILABLE = ['/api/native-console', '/api/vm-debugger'];

// The routes the scripts name, in quotes of any kind. A name that ends in a
// slash is completed from the operations: `/api/analysis/vm/packs/${mode}`.
function pageRoutes(scripts, operations) {
  const routes = new Map();
  for (const [name, text] of scripts) {
    for (const [, route] of text.matchAll(/['"`](\/api\/[a-z0-9/-]+)/g)) {
      const found = route.endsWith('/') ? Object.keys(operations).filter(path => path.startsWith(route)) : [route];
      assert(found.length, `${name} asks for ${route}, which starts no operation`);
      for (const path of found) routes.set(path, name);
    }
  }
  return routes;
}

function storedWindow(forwarder, native) {
  const set = name => {
    const body = forwarder.match(new RegExp(`static let ${name}: Set<String> = \\[([^\\]]+)\\]`));
    assert(body, `StoredEvidenceBackend.swift declares ${name}`);
    return new Set([...body[1].matchAll(/"([^"]+)"/g)].map(match => match[1]));
  };
  const table = forwarder.match(/static let liveOnly: \[String: String\] = \[([\s\S]*?)\n  \]/);
  assert(table, 'StoredEvidenceBackend.swift declares liveOnly');
  const own = new Set([...native.matchAll(/^ *case ((?:"[^"]*"(?:, )?)+):$/gm)]
    .flatMap(match => [...match[1].matchAll(/"(\/api\/[^"]+)"/g)].map(route => route[1])));
  return {get: set('getRoutes'), post: set('postRoutes'), own,
    liveOnly: new Map([...table[1].matchAll(/"(\/api\/[^"]+)": "([^"]+)"/g)].map(match => [match[1], match[2]]))};
}

// Each route of the page with a method the stored window answers in no way.
function unanswered(routes, operations, window) {
  const missing = [];
  for (const [route, name] of routes) {
    // Named for the page, answered under a path with an ID in it or before the
    // tables are read (StoredEvidenceBackend.serves).
    if (['/api/events', '/api/artifacts'].includes(route) || route.startsWith('/api/artifacts/{')) continue;
    if (!operations[route]) { missing.push(`${name}: ${route} is no operation`); continue; }
    if (window.liveOnly.has(route) || window.own.has(route)) continue;
    for (const [method, answered] of [['get', window.get], ['post', window.post]]) {
      if (operations[route][method] && !answered.has(route)) missing.push(`${name}: ${method.toUpperCase()} ${route}`);
    }
  }
  return missing;
}

const operations = JSON.parse(read('protocol/openapi.json')).paths;
const folder = 'apps/research-ui';
// `placeholder` text shows a path of the researcher's own site, not a route.
const scripts = readdirSync(join(root, folder)).filter(name => name.endsWith('.js'))
  .map(name => [name, read(`${folder}/${name}`).replace(/placeholder = '[^']*'/g, '')]);
const routes = pageRoutes(scripts, operations);
assert(routes.size > 50, `the page's routes are read from its scripts: ${routes.size}`);
const app = read(`${folder}/macos/OriginTraceApp.swift`);
const native = app.slice(app.indexOf('start urlSchemeTask'), app.indexOf('final class OriginTraceApp'));
const window = storedWindow(read(`${folder}/macos/StoredEvidenceBackend.swift`), native);

assert.deepEqual(unanswered(routes, operations, window), [],
  'every route the page asks for is forwarded, answered by the app, or named as needing a live session');
assert.deepEqual([...window.liveOnly.keys()].sort(), Object.keys(NEEDS_A_LIVE_SESSION).sort(),
  'only what needs a live session is refused in the stored window');
for (const [route, message] of window.liveOnly) assert.match(message, /live session\.$/, `${route} says what it needs`);
// The table is the one place a stored window refuses a route the backend has.
assert(native.includes('StoredEvidenceBackend.liveOnly[requestURL.path]'), 'the scheme handler refuses from the table');
assert.equal(native.split('dependency_unavailable').length - 1, 1, 'no route is refused outside the table');
assert.deepEqual([...native.matchAll(/case "([^"]+)":(?:(?!case ")[\s\S])*?available\\?": ?false/g)].map(match => match[1]).sort(), SAYS_UNAVAILABLE);
for (const route of [...window.get, ...window.post]) {
  assert(!window.own.has(route) && !window.liveOnly.has(route), `${route} has one answer`);
}

// The check itself: a route the page asks for and nobody answers is found.
const lost = {...window, get: new Set([...window.get].filter(route => route !== '/api/xrefs'))};
assert.deepEqual(unanswered(routes, operations, lost), ['xrefs_view.js: GET /api/xrefs']);
assert.deepEqual(unanswered(pageRoutes([['new.js', "fetch('/api/recording/steps')"]], operations), operations, window),
  ['new.js: GET /api/recording/steps']);

// The page offers these in a stored window: no script asks for the live
// origin alone, except where the feature is one of the table's.
const gated = scripts.filter(([, text]) => /\['http:', ?'https:'\]\.includes\((?:location\.)?protocol\)|location\.protocol === 'http:' \|\|/.test(text)).map(([name]) => name).sort();
assert.deepEqual(gated, ['debugger_pause.js', 'debugger_sidebar_mount.js'], 'the only features gated on the live origin');

console.log(`PASS the stored window answers all ${routes.size} routes the page asks for: ${window.get.size + window.post.size} forwarded, ${window.liveOnly.size} named as needing a live session`);
