// The color theme (app_start.js startTheme): one setting with Origin Trace's
// appearance inside the app, the browser's own memory outside it, and System
// following macOS while the page is open.
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {runInNewContext} from 'node:vm';

const source = await readFile(new URL('../apps/research-ui/app_start.js', import.meta.url), 'utf8');
const start = source.indexOf('    function startTheme()');
const end = source.indexOf('      // Researcher names', start);
assert(start >= 0 && end > start, 'app_start.js holds startTheme');

function page({app, appearance, stored, systemDark = false} = {}) {
  const posted = [], saved = {}, root = {dataset: {}};
  let click, changed;
  const system = {matches: systemDark, addEventListener: (_, listener) => { changed = listener; }};
  const context = {
    document: {documentElement: root, querySelector: () => ({addEventListener: (_, listener) => { click = listener; }})},
    localStorage: {getItem: () => stored ?? null, setItem: (key, value) => { saved[key] = value; }},
    matchMedia: () => system,
  };
  context.globalThis = context;
  if (app) Object.assign(context, {rebAppearance: appearance, webkit: {messageHandlers: {appearance: {postMessage: body => posted.push({...body})}}}});
  runInNewContext(`${source.slice(start, end)}\nstartTheme();`, context);
  return {
    theme: () => root.dataset.theme,
    click: () => click(),
    macOS: dark => { system.matches = dark; changed(); },
    choose: value => context.RebAppearance.set(value),
    posted, saved,
  };
}

const browser = page();
assert.equal(browser.theme(), undefined, 'a browser with no choice keeps the stylesheet default');
browser.click();
assert.equal(browser.theme(), 'light');
assert.deepEqual(browser.saved, {'reb-theme': 'light'});
browser.macOS(true);
assert.equal(browser.theme(), 'light', 'a chosen theme does not follow the system');
assert.equal(page({stored: 'light'}).theme(), 'light', 'a browser remembers its choice');

const app = page({app: true, appearance: 'light', stored: 'dark'});
assert.equal(app.theme(), 'light', 'the app setting wins over anything the page stored');
app.click();
assert.equal(app.theme(), 'dark');
assert.deepEqual(app.posted, [{appearance: 'dark'}], 'the button changes the app setting');
assert.deepEqual(app.saved, {}, 'the app keeps the setting, not the page');
app.choose('system');
assert.equal(app.theme(), 'light', 'System takes the current macOS appearance');
app.macOS(true);
assert.equal(app.theme(), 'dark', 'and follows it');
app.click();
assert.deepEqual(app.posted.at(-1), {appearance: 'light'}, 'the button leaves System for the other theme');
app.macOS(true);
assert.equal(app.theme(), 'light');
assert.equal(page({app: true, appearance: 'system', systemDark: true}).theme(), 'dark', 'a new document starts in the system theme');

// A button that cannot be used has to look like it in both themes. In the light
// one --faint is nearly as dark as --text, so disabled text has its own color.
const css = await readFile(new URL('../apps/research-ui/app.css', import.meta.url), 'utf8');
const block = selector => { const from = css.indexOf(`${selector} {`); assert(from >= 0, selector); return css.slice(from, css.indexOf('\n      }', from)); };
const luminance = hex => { const [r, g, b] = hex.match(/[a-f0-9]{2}/gi).map(part => parseInt(part, 16) / 255).map(part => part <= .04045 ? part / 12.92 : ((part + .055) / 1.055) ** 2.4); return r * .2126 + g * .7152 + b * .0722; };
const contrast = (a, b) => { const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y); return (high + .05) / (low + .05); };
for (const [name, source] of [['dark', block(':root')], ['light', block(':root[data-theme="light"]')]]) {
  const token = key => { const value = [source, block(':root')].map(rules => rules.match(new RegExp(`\\s--${key}: ([^;]+);`))?.[1]).find(Boolean); assert(value, `${name} --${key}`); const other = value.match(/^var\(--([a-z-]+)\)$/)?.[1]; return other ? token(other) : value; };
  const enabled = contrast(token('text'), token('panel')), disabled = contrast(token('disabled'), token('panel'));
  assert(disabled >= 2.5 && disabled <= enabled * 2 / 3, `${name}: disabled text is ${disabled.toFixed(1)}:1 and enabled text ${enabled.toFixed(1)}:1`);
  // A family is told by its marker alone, so the marker has to be seen.
  for (const family of ['canvas', 'webgl', 'web-audio', 'navigator', 'storage', 'webrtc', 'permissions', 'runtime']) {
    const seen = contrast(token(`family-${family}`), token('panel'));
    assert(seen >= 2.5, `${name}: the ${family} marker is ${seen.toFixed(1)}:1`);
  }
}

// Flow draws a request in the color a request has on every other screen. In the
// light theme it once had the one of a script.
const flow = await readFile(new URL('../apps/research-ui/flow_graph.css', import.meta.url), 'utf8');
const lightFlow = flow.match(/:root\[data-theme="light"\] \{([^}]*)\}/)[1];
assert.match(css, /--kind-request: var\(--rp-rose\);/);
for (const name of ['request-ink', 'edge-sink', 'ink-sink']) assert.match(lightFlow, new RegExp(`--flow-${name}: var\\(--rp-rose\\);`), name);

console.log('PASS app theme: one setting with the app appearance, System following macOS, a browser keeping its own choice, and disabled text apart from enabled in both themes');
