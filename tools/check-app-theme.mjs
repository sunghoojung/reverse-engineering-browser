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

console.log('PASS app theme: one setting with the app appearance, System following macOS, and a browser keeping its own choice');
