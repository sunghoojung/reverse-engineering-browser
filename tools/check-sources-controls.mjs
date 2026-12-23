// The Sources editor controls through every shipped script in the offline DOM
// model: what Show original shows, which text the size and digest describe,
// the Open file popup, and Find after a move to another part of the file. The
// clicks and keys reach the production handlers; only layout is supplied. This
// is not rendered QA.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {setTimeout, clearTimeout, setInterval, clearInterval} from 'node:timers';
import {pathToFileURL} from 'node:url';
import {runInContext, runInThisContext} from 'node:vm';

const sha256 = text => createHash('sha256').update(text).digest('hex');
const artifact = (id, text, extra = {}) => ({protocol_version: 1, artifact_id: id, session_id: '7', navigation_id: '1', frame_id: '1', parent_artifact_id: '0',
  creator_event_id: '0', execution_context_id: '0', capture_origin: 'network_response', kind: 'javascript', url: `https://fixture.invalid/${id}.js`,
  mime_type: 'text/javascript', byte_size: Buffer.byteLength(text), sha256: sha256(text), sensitive: false,
  content: text, sourceTextLength: text.length, contentLossy: false, contentTruncated: false, ...extra});

// The analyzer's document for one replaced span of an ASCII source.
function cleanup(source, before, after) {
  const original = source.content, start = original.indexOf(before), end = start + before.length;
  const text = original.slice(0, start) + after + original.slice(end);
  return {schema: 'deobfuscation-analysis-v1', engine: 'rust-oxc', mode: 'derived', source_truncated: false, artifact_id: source.artifact_id, script_id: null,
    original_source: original, analysis: {source: {sha256: source.sha256, byte_size: source.byte_size}, assumptions: []},
    representation: {text, offset_unit: 'utf-8-byte', truncated: false, segments: [
      {kind: 'verbatim', original_start: 0, original_end: start, derived_start: 0, derived_end: start},
      {kind: 'replacement', original_start: start, original_end: end, derived_start: start, derived_end: start + after.length},
      {kind: 'verbatim', original_start: end, original_end: original.length, derived_start: start + after.length, derived_end: text.length}]}};
}

async function withSources(artifacts, run) {
  const {loadShippedUi} = createRequire(import.meta.url)('./check-native-only-startup.cjs');
  const {window, context, asyncErrors, release} = loadShippedUi();
  try {
    Object.assign(window, {setTimeout, clearTimeout, setInterval, clearInterval, NodeFilter: window.NodeFilter ?? {SHOW_TEXT: 4}});
    window.document.createRange = () => ({setStart() {}, setEnd() {}, getBoundingClientRect: () => ({left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0})});
    let focused = null;
    window.HTMLElement.prototype.focus = function () { focused = this; };
    Object.defineProperty(window.document, 'activeElement', {configurable: true, get: () => focused});
    // The model has no top layer, so nothing is modal.
    const query = window.document.querySelector;
    window.document.querySelector = function (selector) { return selector.includes(':modal') ? null : query.call(this, selector); };
    context.fixtureArtifacts = artifacts;
    const value = expression => runInContext(expression, context);
    value(`state.artifacts = fixtureArtifacts; state.selectedArtifactId = '${artifacts[0].artifact_id}'; state.openArtifactIds = ['${artifacts[0].artifact_id}']; showScreen('sources');`);
    const $ = selector => window.document.querySelector(selector);
    const until = async (check, message) => {
      for (let turn = 0; turn < 500 && !check(); turn++) await new Promise(resolve => setTimeout(resolve, 2));
      assert(check(), message);
    };
    const key = (target, name) => {
      const event = new window.Event('keydown', {bubbles: true, cancelable: true});
      Object.assign(event, {key: name});
      target.dispatchEvent(event);
      return event;
    };
    await run({window, context, value, $, key, until, focused: () => focused});
    assert.deepEqual(asyncErrors, []);
  } finally { release(); }
}

const rows = $ => [...$('#source-code').querySelectorAll('.source-text')].map(row => row.textContent);

async function checkRewrittenText() {
  const text = 'const first = 1;\nconst last = text.at(-1);\n', source = artifact('13', text);
  const payload = cleanup(source, '-1', '(-1)'), rewritten = payload.representation.text;
  await withSources([source], async ({window, value, $, until}) => {
    window.fetch = async url => {
      // Without the formatter, Pretty print uses the whitespace layout.
      if (!/^\/api\/deobfuscation\?artifact_id=13&/.test(String(url))) throw new Error('Offline fixture');
      return new Response(JSON.stringify(payload), {status: 200, headers: {'Content-Type': 'application/json'}});
    };
    const shown = () => ({code: rows($).join('\n').trim(), kind: $('#source-view-kind').textContent, marked: $('#source-view-kind').classList.contains('rewritten'),
      size: $('#source-size').textContent, digest: $('#source-hash').textContent, notice: $('#source-limit-notice').hidden ? '' : $('#source-limit-notice').textContent});
    const captured = {code: text.trim(), kind: 'Original', marked: false, size: value(`formatByteSize(${text.length})`), digest: `sha256 ${source.sha256}`, notice: ''};
    const cleaned = {code: rewritten.trim(), kind: 'Rewritten', marked: true, size: value(`formatByteSize(${rewritten.length})`), digest: `rewritten sha256 ${sha256(rewritten)}`,
      notice: 'Rewritten by static cleanup, not the captured code. Original positions map back to the captured bytes.'};
    value('state.sourceFormatted = true; renderSources()');
    assert.equal(shown().kind, 'Original', 'A layout alone rewrites nothing');
    value("document.querySelector('#source-deob').click()");
    await until(() => $('#source-view-kind').textContent === 'Rewritten', 'The cleaned text is shown and named');
    assert.deepEqual({...shown(), code: ''}, {...cleaned, code: ''}, 'Size, digest and label belong to the rewritten text on screen');
    assert.match($('#source-hash').title, new RegExp(`Captured sha256 ${source.sha256}`), 'The captured digest stays one hover away');

    // Show original is the captured text, never the cleaned text without its layout.
    await until(() => /Show original/.test($('#source-pretty').textContent), 'The cleaned text is laid out');
    assert.equal($('#source-view-kind').textContent, 'Rewritten');
    $('#source-pretty').click();
    assert.deepEqual(shown(), captured, 'Show original shows the captured bytes under their own size and digest');
    assert.equal(value('state.sourceDeobfuscated'), false);

    // The cleaned text without a layout is still named and still has its own digest.
    $('#source-deob').click();
    await until(() => $('#source-view-kind').textContent === 'Rewritten');
    assert.deepEqual(shown(), cleaned);
    // The map draws the captured bytes, whichever text the editor holds behind it.
    $('#source-map').click();
    assert.equal($('#source-hash').textContent, captured.digest); assert.equal($('#source-size').textContent, captured.size);
    assert.equal($('#source-view-kind').classList.contains('rewritten'), false);
    $('#source-map').click();
    assert.deepEqual(shown(), cleaned, 'Closing the map returns to the rewritten text and its digest');
  });

  // A cleanup that changes nothing shows the captured text and says so.
  const same = artifact('14', 'const a = 1;\n'), verbatim = cleanup(same, '1', '1');
  verbatim.representation.segments = [{kind: 'verbatim', original_start: 0, original_end: same.byte_size, derived_start: 0, derived_end: same.byte_size}];
  await withSources([same], async ({window, $, until, value}) => {
    window.fetch = async () => new Response(JSON.stringify(verbatim), {status: 200, headers: {'Content-Type': 'application/json'}});
    $('#source-deob').click();
    await until(() => value("[...state.deobfuscationRequests.values()].some(request => request.status === 'ready')"), 'The analysis is ready');
    assert.equal($('#source-view-kind').textContent, 'Original'); assert.equal($('#source-hash').textContent, `sha256 ${same.sha256}`);
    assert.match($('#source-view-kind').title, /found nothing to rewrite/);
  });
}

// A script whose answer broke off says so above its code, in the status bar, in
// its facts and in the file tree, and keeps its bytes.
async function checkCutShort() {
  const text = 'const half = [1, 2,\n', whole = artifact('15', 'const a = 1;\n');
  for (const [completion, label] of [['aborted', 'cut short'], ['cancelled', 'cut short'], ['unobserved', 'may be cut short']]) {
    const cut = artifact('16', text, {completion});
    await withSources([cut, whole], async ({value, $}) => {
      value('renderSources()');
      assert.equal(rows($).join('\n').trim(), text.trim());
      assert.equal($('#source-view-kind').textContent, `Original · ${label}`);
      assert.equal($('#source-limit-notice').hidden, false);
      assert.match($('#source-limit-notice').textContent, new RegExp(`^${label}: `, 'i'));
      assert($('#artifact-facts').textContent.includes($('#source-limit-notice').textContent));
      const row = id => $(`#source-tree [data-artifact-id="${id}"]`);
      assert(row('16').title.endsWith(` · ${label}`)); assert(row('16').getAttribute('aria-label').endsWith(`, ${label}`));
      assert.doesNotMatch(row('15').title, /cut short/);
      value("selectArtifact('15')");
      assert.equal($('#source-view-kind').textContent, 'Original'); assert.equal($('#source-limit-notice').hidden, true);
      const accepts = change => value(`isArtifact(${JSON.stringify({...cut, content: undefined, ...change})})`);
      assert.equal(accepts({}), true);
      for (const change of [{completion: 'whole'}, {completion: null}, {capture_origin: 'dynamic_javascript', execution_context_id: '3'},
        {kind: 'source_map'}]) assert.equal(accepts(change), false, JSON.stringify(change));
    });
  }
}

// An original range opened by an owner that still holds the source as it was
// before its text loaded: the controls follow the source as it is now.
async function checkOriginalRange() {
  await withSources([artifact('13', 'const a = 1;\nconst b = 2;\n')], async ({value, $}) => {
    value("var staleOwner = {...selectedSource(), content: undefined}; revealOriginalLine(staleOwner, 1, 6);");
    assert.equal($('#source-position').textContent, 'Original line 2, Column 7');
    assert.equal($('#source-pretty').disabled, false, 'Pretty print stays available after an original range');
    assert.equal($('#source-deob').disabled, false, 'Static cleanup stays available after an original range');
    assert.equal($('#source-view-kind').textContent, 'Original');
  });
}

// A match in view leaves the code where it is, with its line numbers; one out
// of view is brought in from either side.
async function checkSidewaysReveal() {
  await withSources([artifact('13', 'const a = 1; const b = 2; const c = 3;\n')], async ({window, value, $}) => {
    let left = 0;
    window.document.createRange = () => ({setStart() {}, setEnd() {}, getBoundingClientRect: () => ({left, right: left + 8, top: 0, bottom: 18, width: 8, height: 18})});
    const wrap = $('#source-code-wrap'); let scrolled = 0;
    wrap.getBoundingClientRect = () => ({left: 0, right: 600, top: 0, bottom: 400, width: 600, height: 400});
    Object.defineProperty(wrap, 'scrollLeft', {configurable: true, get: () => scrolled, set: next => { scrolled = next; }});
    const reveal = at => { left = at - scrolled; value('revealSourceColumn(elements.sourceCode.querySelector(\'[data-line="1"]\'), 6)'); return scrolled; };
    assert.equal(reveal(300), 0, 'A column in view does not scroll the line numbers away');
    assert.equal(reveal(900), 780); assert.equal(reveal(1000), 780, 'A neighbor in view stays put'); assert.equal(reveal(700), 580, 'Back to a column left of the view');
  });
}

async function checkQuickOpen() {
  const files = [artifact('13', 'a'), ...['cart', 'checkout', 'pixel'].map((name, at) => artifact(String(20 + at), name, {url: `https://fixture.invalid/${name}.js`}))];
  await withSources(files, async ({window, value, $, key, focused}) => {
    const button = $('#source-quick-open'), input = $('#quick-open-input'), list = () => [...$('#quick-open').querySelectorAll('[role="option"]')];
    const selected = () => list().filter(row => row.getAttribute('aria-selected') === 'true').map(row => row.querySelector('span').textContent);
    const open = () => !$('#quick-open').hidden;
    assert.equal(button.getAttribute('aria-expanded'), 'false');
    button.click();
    assert(open()); assert.equal(button.getAttribute('aria-expanded'), 'true'); assert(focused() === input);
    assert.deepEqual(selected(), ['13.js'], 'The first file is selected');
    // Arrows choose a row while typing stays in the field, and stop at the ends.
    assert.equal(key(input, 'ArrowDown').defaultPrevented, true); key(input, 'ArrowDown');
    assert.deepEqual(selected(), ['checkout.js']); assert.equal(input.getAttribute('aria-activedescendant'), list()[2].id); assert(focused() === input);
    key(input, 'ArrowUp'); key(input, 'ArrowUp'); key(input, 'ArrowUp'); assert.deepEqual(selected(), ['13.js']);
    for (let at = 0; at < 9; at++) key(input, 'ArrowDown');
    assert.deepEqual(selected(), ['pixel.js']);
    // Enter opens the selected row, not the first.
    key(input, 'ArrowUp'); key(input, 'Enter');
    assert.equal(value('state.selectedArtifactId'), '21'); assert.equal(open(), false);
    // Escape, Tab, a press outside, the button itself and leaving Sources each close it.
    button.click(); key(input, 'Escape'); assert.equal(open(), false); assert(focused() === button);
    button.click(); assert.equal(key(input, 'Tab').defaultPrevented, false); assert.equal(open(), false);
    button.click(); $('#quick-open-input').dispatchEvent(new window.Event('pointerdown', {bubbles: true})); assert(open(), 'A press inside keeps it open');
    $('#source-code').dispatchEvent(new window.Event('pointerdown', {bubbles: true})); assert.equal(open(), false);
    button.click(); button.dispatchEvent(new window.Event('pointerdown', {bubbles: true})); button.click(); assert.equal(open(), false); assert.equal(button.getAttribute('aria-expanded'), 'false');
    button.click(); value("showScreen('traffic'); showScreen('sources')"); assert.equal(open(), false);
    // A query nothing matches says so.
    button.click(); input.value = 'nothing here'; input.dispatchEvent(new window.Event('input', {bubbles: true}));
    assert.equal(list().length, 0); assert.match($('#quick-open').textContent, /No file matches/); key(input, 'Enter'); assert(open());
  });
}

// The More menu closes when one of its items is chosen, so an item cannot take
// focus back; the menu's own button does.
async function checkMenuFocus() {
  const module = artifact('30', '', {kind: 'wasm', url: 'https://fixture.invalid/a.wasm', mime_type: 'application/wasm', content: null, byte_size: 8});
  await withSources([artifact('13', 'const a = 1;\n'), module], async ({window, value, $, key, focused}) => {
    window.HTMLInputElement.prototype.select ??= function () {};
    const menu = $('#source-more'), summary = menu.querySelector('summary');
    const choose = item => { menu.open = true; $(item).focus(); $(item).click(); menu.open = false; };
    choose('#source-facts-toggle');
    assert.equal($('#source-facts-details').open, true);
    key($('#source-facts-details'), 'Escape');
    assert.equal($('#source-facts-details').open, false); assert(focused() === summary, 'Escape in Facts returns to More');
    choose('#source-rename');
    key($('#source-name-host').querySelector('input'), 'Escape');
    assert.equal($('#source-name-host').querySelector('input'), null); assert(focused() === summary, 'Escape in Rename returns to More');
    value("state.selectedArtifactId = '30'; state.openArtifactIds = ['13', '30']; renderSources()");
    choose('#source-run-offline');
    const dialog = $('.wasm-run-dialog');
    assert.equal(dialog.open, true);
    dialog.close(); dialog.dispatchEvent(new window.Event('close')); // the model's close() reports nothing
    assert(focused() === summary, 'Closing Run offline returns to More');
  });
}

// Coloring a page of 1,000 rows costs the DOM model about a second, and these cases read no colors.
const plainRows = value => value("createSourceHighlighter = () => ({language: 'javascript', ready: () => false, advance() {}, done: () => true, rows: () => null})");

// A layout of one statement per line, served in pages the check lets through.
function pagedLayout(statements) {
  const text = statements.join(''), at = [0];
  for (const statement of statements) at.push(at.at(-1) + statement.length);
  const stride = 1000, held = new Map(), anchors = [];
  for (let line = 0; line < statements.length; line += stride) anchors.push(at[line]);
  const answer = (source, start) => new Response(JSON.stringify({schema: 'source-format-v2', status: 'formatted', mapping: 'whitespace-only', language: 'javascript',
    source: {artifact_id: source.artifact_id, sha256: source.sha256}, line_count: statements.length, anchors: {lines: stride, source_utf16: anchors},
    window: {start_line: start, line_count: Math.min(stride, statements.length - start + 1)},
    text: statements.slice(start - 1, start - 1 + stride).join('\n') + (start - 1 + stride < statements.length ? '\n' : '')}), {status: 200});
  return {text, at, fetch: source => url => {
    const start = Number(/start_line=(\d+)/.exec(String(url))?.[1]);
    if (!String(url).startsWith('/api/source-format') || !start) return Promise.reject(new Error('Offline fixture'));
    return new Promise(resolve => held.set(start, () => { held.delete(start); resolve(answer(source, start)); }));
  }, asked: () => [...held.keys()], serve: start => held.get(start)()};
}

// { }, Show original and static cleanup keep the reader at the same code, also
// when the page that holds it is still to be read. A move made meanwhile wins,
// and Go to line drops a Find that waits for its page.
async function checkReadingPlace() {
  const statements = Array.from({length: 4500}, (_, line) => `call${line}();`), layout = pagedLayout(statements), source = artifact('13', layout.text);
  await withSources([source], async ({window, value, $, key, until}) => {
    window.fetch = layout.fetch(source); plainRows(value);
    value("state.sourceFormatChoices.set(sourceIdentity(selectedSource()), false)");
    const current = () => $('#source-code .current-line').querySelector('.source-text').textContent, line = () => value('state.sourceEditorView.window.line');
    const settled = () => value("state.sourceEditorView.view.formatted?.paged && state.sourceEditorView.view.pageLoadingLine == null");
    assert(value(`moveSourceWindow(0, ${layout.at[2100]}, {focus: false})`));
    $('#source-pretty').click();
    assert.equal(value('state.sourceEditorView.window.column'), layout.at[2100], 'The captured text stays at the place while the layout is made');
    await until(() => layout.asked().includes(1), 'The first page is asked for'); layout.serve(1);
    await until(() => layout.asked().includes(2001), 'Then the page that holds the place'); assert.match($('#source-position').textContent, /reading this part of the layout/);
    layout.serve(2001); await until(settled);
    assert.deepEqual([line(), current()], [2100, 'call2100();'], 'Pretty print goes to the line that holds the same code');
    $('#source-pretty').click();
    assert.deepEqual([line(), value('state.sourceEditorView.window.column')], [0, layout.at[2100]], 'Show original returns to it');
    $('#source-pretty').click(); assert.deepEqual([line(), current()], [2100, 'call2100();'], 'A page read earlier shows at once');

    // Find waits for page 2; Go to line on the page shown gives it up.
    const find = $('#source-search'), go = to => { $('#source-window-line').value = String(to + 1); $('#source-window-column').value = '1'; $('#source-window').dispatchEvent(new window.Event('submit', {bubbles: true, cancelable: true})); };
    find.value = 'call1500'; find.dispatchEvent(new window.Event('input', {bubbles: true}));
    await until(() => layout.asked().includes(1001), 'Find asks for the page of its match'); assert.match($('#source-position').textContent, /1 of 1 match .* reading its part of the layout/);
    go(2300); assert.deepEqual([line(), current()], [2300, 'call2300();']);
    assert.doesNotMatch($('#source-position').textContent, /reading/);
    layout.serve(1001); await new Promise(resolve => setTimeout(resolve, 20));
    assert.deepEqual([line(), current()], [2300, 'call2300();'], 'The page Find waited for does not move the editor when it arrives');
    assert.match($('#source-position').textContent, /^Line 2301, Column 1 /);
    key(find, 'Enter'); assert.deepEqual([line(), current()], [1500, 'call1500();'], 'Next goes to the match'); find.value = '';

    // The same for a place: a line chosen while its page is read wins.
    $('#source-pretty').click(); assert(value(`moveSourceWindow(0, ${layout.at[3200]}, {focus: false})`)); $('#source-pretty').click();
    await until(() => layout.asked().includes(3001), 'The page of the place is asked for'); go(5);
    layout.serve(3001); await new Promise(resolve => setTimeout(resolve, 20)); assert.deepEqual([line(), current()], [5, 'call5();']);
    go(4200); await until(() => layout.asked().includes(4001), 'Go to line reads an unread page'); layout.serve(4001); await until(settled);
    assert.deepEqual([line(), current()], [4200, 'call4200();'], 'and stays on the line once it is read');
  });

  // Cleanup and its report. Lines before the replaced span keep their place in
  // either text, and Next change moves the code to that change.
  const text = Array.from({length: 40}, (_, row) => `const v${row} = "\\x4${row % 10}";\n`).join(''), cleaned = artifact('14', text);
  const payload = cleanup(cleaned, '"\\x45"', '"E"'), third = cleanup({...cleaned, content: payload.representation.text}, 'v30', 'renamed\n30').representation;
  const middle = text.indexOf('"\\x45"'), late = text.indexOf('v30');
  payload.representation = {...third, segments: [
    {kind: 'verbatim', original_start: 0, original_end: middle, derived_start: 0, derived_end: middle},
    {kind: 'replacement', original_start: middle, original_end: middle + 6, derived_start: middle, derived_end: middle + 3},
    {kind: 'verbatim', original_start: middle + 6, original_end: late, derived_start: middle + 3, derived_end: late - 3},
    {kind: 'replacement', original_start: late, original_end: late + 3, derived_start: late - 3, derived_end: late + 7},
    {kind: 'verbatim', original_start: late + 3, original_end: text.length, derived_start: late + 7, derived_end: text.length + 4}]};
  await withSources([cleaned], async ({window, value, $, until, focused}) => {
    window.fetch = async url => { if (!/^\/api\/deobfuscation/.test(String(url))) throw new Error('Offline fixture'); return new Response(JSON.stringify(payload), {status: 200, headers: {'Content-Type': 'application/json'}}); };
    value("state.sourceFormatChoices.set(sourceIdentity(selectedSource()), false)");
    const current = () => $('#source-code .current-line').querySelector('.source-text').textContent, button = label => [...$('#deobfuscation-report').querySelectorAll('button')].find(node => node.textContent === label);
    assert(value('moveSourceWindow(35, 6, {focus: false})')); $('#source-deob').click();
    await until(() => $('#source-view-kind').textContent === 'Rewritten');
    assert.deepEqual([value('state.sourceEditorView.window.line'), current()], [36, 'const v35 = "\\x45";'], 'The cleaned text shows the same code, one line further down');
    button('Next change').focus(); button('Next change').click();
    assert.deepEqual([current(), value('state.sourceEditorView.window.column')], ['const renamed', 6], 'Next change moves the code to it');
    assert(focused() === button('Previous change'), 'and leaves the focus in the report');
    button('Previous change').click(); assert.equal(current(), 'const v5 = "E";');
    // In the captured text the report moves to the captured side of a change.
    $('#source-deob').click(); assert.equal(current(), 'const v5 = "\\x45";'); button('Next change').click();
    assert.deepEqual([current(), value('state.sourceEditorView.window.column')], ['const v30 = "\\x40";', 6]);
  });
}

// The line numbers of a mapped view are one Tab stop; the arrows move in it.
async function checkGutterStop() {
  await withSources([artifact('13', Array.from({length: 60}, (_, line) => `f(${line});g(${line});`).join('\n'))], async ({window, value, $, key, until, focused}) => {
    window.fetch = async () => { throw new Error('Offline fixture'); };
    $('#source-pretty').click(); if (!value('state.sourceFormatted')) $('#source-pretty').click();
    await until(() => /Show original/.test($('#source-pretty').textContent) && value('Boolean(state.sourceEditorView?.view.formatted)'));
    const gutters = () => [...$('#source-code').querySelectorAll('.source-gutter:not([disabled])')], stops = () => gutters().filter(node => node.getAttribute('tabindex') === '0').map(node => node.textContent);
    assert(gutters().length > 100); assert.deepEqual(stops(), ['1'], 'One line number is in the Tab order');
    assert(value('moveSourceWindow(40, 0)')); assert.deepEqual(stops(), ['41'], "It is the current line's");
    gutters()[40].focus();
    for (const [name, line] of [['ArrowDown', '42'], ['ArrowUp', '41'], ['ArrowUp', '40'], ['PageDown', '60'], ['Home', '1'], ['ArrowUp', '1'], ['End', gutters().at(-1).textContent], ['PageUp', gutters().at(-21).textContent]]) {
      assert.equal(key(focused(), name).defaultPrevented, true); assert.equal(focused().textContent, line, name); assert.deepEqual(stops(), [line]);
    }
    assert.equal(key(focused(), 'a').defaultPrevented, false);
    // A line number focused by another view becomes the stop.
    gutters()[3].dispatchEvent(new window.Event('focusin', {bubbles: true})); assert.deepEqual(stops(), ['4']);
  });
}

// The layout worker's module, with the two scripts it imports as globals, which load once.
let layoutModel = null;
function graphLayoutModel() {
  if (!layoutModel) for (const name of ['graph_layout_client.js', 'block_graph_model.js']) runInThisContext(readFileSync(new URL(`../apps/research-ui/${name}`, import.meta.url), 'utf8'));
  return layoutModel ??= createRequire(import.meta.url)('../apps/research-ui/block_graph_layout.js');
}

// A function opened from Compare shows beside its graph in the hex pane, also
// when the module's bytes arrive after the graph, and Graph keeps the focus.
async function checkOpenedFunction() {
  const layout = graphLayoutModel(), rows = '540 i32.const 1\n542 end\n';
  const graph = {count: 1, offsets: Float64Array.of(0x540), ends: Float64Array.of(0x543), firstRow: new Uint32Array(1), rowCount: Uint32Array.of(2), instructionCount: Uint32Array.of(2), flags: Uint32Array.of(2),
    from: new Int32Array(0), to: new Int32Array(0), kind: new Uint8Array(0), labels: [], rows, roots: [0], title: 'func 1', status: 'decoded', instructions: 2, omissions: [], evidence: 'declared', functionIndex: 1, byteOffset: 0x540, comments: null};
  const starts = layout.rowStarts(rows), bytes = new Uint8Array(4096), sha = createHash('sha256').update(bytes).digest('hex');
  const module = artifact('30', '', {kind: 'wasm', url: 'https://fixture.invalid/a.wasm', mime_type: 'application/wasm', byte_size: bytes.length, sha256: sha});
  delete module.content;
  await withSources([artifact('13', 'const a = 1;\n'), module], async ({window, context, value, $, until, focused}) => {
    const noop = new Proxy({}, {get: (_, name) => name === 'measureText' ? () => ({width: 8}) : () => noop, set: () => true});
    window.HTMLCanvasElement.prototype.getContext = () => noop; window.Path2D ??= class { rect() {} moveTo() {} lineTo() {} arcTo() {} closePath() {} };
    context.openedResult = {graph, starts, layout: {...layout.layoutGraph(graph, layout.nodeSizes(graph, starts, layout.METRICS), layout.METRICS), engine: {name: 'layered'}}};
    value("readWasmFunctionIndex = async () => ({index: [0, 1], size: new Map([[0, 9], [1, 3]]), names: new Map(), status: 'decoded', omissions: []}); loadWasmFunctionGraph = async () => openedResult;");
    plainRows(value);
    let deliver; window.fetch = url => String(url).startsWith('/api/artifacts/30/content') ? new Promise(resolve => { deliver = () => resolve(new Response(bytes, {headers: {'X-Artifact-Total-Bytes': '4096', 'X-Artifact-Offset': '0', 'X-Artifact-Truncated': 'false'}})); }) : Promise.reject(new Error('Offline fixture'));
    assert.equal(value("openWasmFunction('30', 1)"), true);
    await until(() => /func 1/.test($('#source-graph-host').textContent) && deliver && value('state.sourceReveal'), 'The graph is drawn before the bytes are read');
    const canvas = $('#source-graph-host .block-graph-canvas'); assert(focused() === canvas);
    deliver(); await until(() => value('Boolean(state.sourceEditorView?.view.hex)') && !value('state.sourceReveal'));
    assert.deepEqual([value('state.sourceEditorView.window.line'), $('#source-code .current-line').querySelector('.source-text').textContent.slice(0, 8)], [0x54, '00000540'], 'Hex shows the function');
    assert(focused() === canvas, 'Graph keeps the focus');
    // Choosing another function in Graph leaves the hex pane to the researcher.
    assert(value('moveSourceWindow(3, 0, {focus: false})')); $('#source-graph-host [aria-label="Previous function"]').click(); await new Promise(resolve => setTimeout(resolve, 20));
    assert.equal(value('state.sourceEditorView.window.line'), 3);
  });
}

// Graph and Readable open on the function that holds the selected byte, on the
// one the other view showed, or else on the largest, and say which it was.
async function checkFunctionChoice() {
  const layout = graphLayoutModel(), bytes = new Uint8Array(4096);
  const functions = [[0, 0x40, 0x48, 0], [1, 0x48, 0x60, 0], [2, 0x100, 0x200, 0]];
  const drawn = index => {
    const at = functions[index][1], rows = `${at.toString(16)} i32.const 1\n${(at + 4).toString(16)} end\n`, starts = layout.rowStarts(rows);
    const graph = {count: 1, offsets: Float64Array.of(at), ends: Float64Array.of(functions[index][2]), firstRow: new Uint32Array(1), rowCount: Uint32Array.of(2), instructionCount: Uint32Array.of(2), flags: Uint32Array.of(2),
      from: new Int32Array(0), to: new Int32Array(0), kind: new Uint8Array(0), labels: [], rows, roots: [0], title: `func ${index}`, status: 'decoded', instructions: 2, omissions: [], evidence: 'declared', functionIndex: index, byteOffset: at, comments: null};
    return {graph, starts, layout: {...layout.layoutGraph(graph, layout.nodeSizes(graph, starts, layout.METRICS), layout.METRICS), engine: {name: 'layered'}}};
  };
  const lifted = index => { const [, start, end] = functions[index], text = `func ${index}\n  first\n  second\n`;
    return {schema: 'wasm-pseudocode-v1', artifact_id: '30', function_index: index, name: `func_${index}`, byte_size: 4096, status: 'complete', line_count: 3, instruction_count: 2, fallback_count: 0, spill_count: 0,
      window: {line_offset: 0, next_line_offset: null}, text, lines: [[0, 0, 0, [[start, start + 1]]], [1, 1, 1, [[start + 1, start + 4]]], [1, 1, 1, [[start + 4, end]]]], omissions: []}; };
  const module = artifact('30', '', {kind: 'wasm', url: 'https://fixture.invalid/a.wasm', mime_type: 'application/wasm', byte_size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex')});
  delete module.content;
  await withSources([artifact('13', 'const a = 1;\n'), module], async ({window, context, value, $, until}) => {
    const noop = new Proxy({}, {get: (_, name) => name === 'measureText' ? () => ({width: 8}) : () => noop, set: () => true});
    window.HTMLCanvasElement.prototype.getContext = () => noop; window.Path2D ??= class { rect() {} moveTo() {} lineTo() {} arcTo() {} closePath() {} };
    context.drawn = drawn;
    value('loadWasmFunctionGraph = async ({functionIndex}) => drawn(functionIndex);');
    plainRows(value);
    const json = body => new Response(JSON.stringify(body), {status: 200, headers: {'Content-Type': 'application/json'}});
    window.fetch = async url => {
      if (/^\/api\/artifacts\/30\/content/.test(url)) return new Response(bytes, {headers: {'X-Artifact-Total-Bytes': '4096', 'X-Artifact-Offset': '0', 'X-Artifact-Truncated': 'false'}});
      if (/^\/api\/wasm\/functions\?/.test(url)) return json({schema: 'wasm-function-index-v1', artifact_id: '30', functions, names: [], status: 'decoded', omissions: []});
      const index = /^\/api\/wasm\/pseudocode\?.*&function=(\d)/.exec(url)?.[1];
      if (index) return json(lifted(Number(index)));
      throw new Error('Offline fixture');
    };
    value("selectArtifact('30')"); await until(() => value('Boolean(state.sourceEditorView?.view.hex)'), 'The hex rows are shown');
    const graph = () => `${$('#source-graph-host .block-graph-title').textContent} | ${$('#source-graph-host .block-graph-stats').textContent}`;
    const readable = () => `${$('.wasm-readable-title').textContent} | ${$('.wasm-readable-stats').textContent}`;
    const shows = async (button, text, words) => { $(button).click(); await until(() => (button === '#source-graph' ? graph() : readable()).startsWith(words), `${text}: ${words}, not ${graph()} / ${readable()}`); };
    const close = button => $(button).click();
    await shows('#source-graph', 'A file that was only opened', 'func 2 | largest function · 1 block');
    // Readable replaces Graph and stays on its function.
    $('#source-graph-host [aria-label="Previous function"]').click(); await until(() => graph().startsWith('func 1 | 1 block'), 'A function the researcher picked needs no reason');
    await shows('#source-readable', 'Readable after Graph', 'func_1 (func 1) | shown last in Graph · 3 lines');
    close('#source-readable');
    // A byte the rows are moved to, as by Go to line, and one a view moved them to.
    const at = (line, byte) => value(`moveSourceWindow(${line}, ${10 + (byte % 16) * 3}, {focus: false})`);
    assert(at(4, 0x4c)); assert.equal(value('sourceSelectedByte(selectedSource()).byte'), 0x4c, $('#source-position').textContent);
    assert.match($('#source-position').textContent, /byte 0x4c$/);
    await shows('#source-readable', 'The selected byte', 'func_1 (func 1) | holds byte 0x4c · 3 lines');
    assert.equal($('.wasm-readable-line[aria-selected="true"] .wasm-readable-text').textContent, '  second', 'Its line is selected');
    close('#source-readable');
    assert(at(4, 0x41)); await shows('#source-graph', 'Another byte of the same row', 'func 0 | holds byte 0x41 · 1 block');
    assert.match($('#source-graph-host .block-graph-selection').textContent, /^loc_40 /, 'Its block is selected');
    // Graph shows the next function's first byte in the rows: that row starts in this function.
    value('sourceGraphPanel.openFunction(1)'); await until(() => value('sourceSelectedByte(selectedSource())?.byte') === 0x48, 'The rows moved to the function');
    assert.equal(value('sourceSelectedByte(selectedSource()).beside'), true);
    await shows('#source-readable', 'Rows a view moved choose nothing', 'func_1 (func 1) | shown last in Graph');
    close('#source-readable');
    assert(at(0, 3)); await shows('#source-readable', 'A byte outside every function', 'func_2 (func 2) | largest function; none holds byte 0x3 · 3 lines');
  });
}

// Facts stay with each open source: another tab and back shows them again.
async function checkFactsKept() {
  await withSources([artifact('13', 'const a = 1;\n'), artifact('14', 'const b = 2;\n')], async ({value, $}) => {
    value("sourceFactsPanel.model.report = {counts: {bindings: 0, scopes: 0, operations: 0, regions: 0, frontiers: 0}, coverage: {status: 'complete', diagnostics: []}, cached: false}; sourceFactsPanel.model.page = {table: 'operations', offset: 0, total: 0, rows: [], bindings: [], view: sourceFactsPanel.model.view};");
    const report = value('sourceFactsPanel.model.report');
    value("selectArtifact('14')"); assert.equal(value('sourceFactsPanel.model.report'), null);
    value("selectArtifact('13')"); assert.equal(value('sourceFactsPanel.model.report'), report);
    value("selectArtifact('14'); closeSource(state.artifacts[0]); selectArtifact('13')"); assert.equal(value('sourceFactsPanel.model.report'), null, 'A closed tab starts again');
  });
}

// Graph's Linear button says whether the linear pane is on screen, Find
// answers for the view that returns, and a function opened from Compare moves
// focus to the drawing, because the table that held it is closed.
async function checkGraph() {
  const module = artifact('30', '', {kind: 'wasm', url: 'https://fixture.invalid/a.wasm', mime_type: 'application/wasm', content: null, byte_size: 8});
  await withSources([module], async ({value, $, until, focused}) => {
    value(`readWasmFunctionIndex = async () => ({index: [1], size: new Map([[1, 2]]), names: new Map(), status: 'decoded', omissions: []});
      loadWasmFunctionGraph = () => new Promise(() => {});`);
    const button = $('#source-graph'), linear = () => [...$('#source-graph-host').querySelectorAll('button')].find(node => node.textContent === 'Linear');
    const pane = () => !$('.sources-editor').hasAttribute('data-graph-linear-hidden');
    button.click(); await until(linear, 'The graph tools are built');
    assert.equal(linear().getAttribute('aria-pressed'), 'true'); assert(pane());
    button.click(); value('innerHeight = 500'); button.click();
    assert.equal(pane(), false, 'A short window starts without the linear pane'); assert.equal(linear().getAttribute('aria-pressed'), 'false');
    linear().click(); assert(pane()); assert.equal(linear().getAttribute('aria-pressed'), 'true');
    $('#source-search').value = 'local.tee'; $('#source-position').textContent = 'No row matches in 1 block.';
    button.click();
    assert.equal($('#source-position').textContent, '0 matches in complete retained text.', "Closing Graph drops the drawing's Find answer");
    $('#source-search').value = '';
    $('#source-wasm-diff').click(); $('.wasm-diff-picker').focus();
    assert.equal(value("openWasmFunction('30', 1)"), true);
    assert($('#source-diff-view').hidden); assert(focused() === $('#source-graph-host .block-graph-canvas'), 'Focus follows to the graph');
  });
}

export async function checkSourcesControls() {
  await checkRewrittenText();
  await checkOriginalRange();
  await checkSidewaysReveal();
  await checkCutShort();
  await checkQuickOpen();
  await checkMenuFocus();
  await checkGraph();
  await checkReadingPlace();
  await checkGutterStop();
  await checkOpenedFunction();
  await checkFunctionChoice();
  await checkFactsKept();
  console.log("PASS Sources controls in the shipped scripts: Show original returns to the captured bytes, pretty print and cleanup keep the reader's place, Next change moves the code, Go to line drops a waiting Find, one Tab stop for the line numbers, a function opened from Compare in the hex pane, Graph and Readable on the function that holds the selected byte with the reason named, Facts kept per open source, a script that was cut short says so, rewritten code is named and keeps its own size and digest, the map keeps the captured ones, an original range leaves the controls usable, Open file by keyboard and every way to close it, a match in view keeps the line numbers, focus back on More after its items, Graph's Linear state, Find and focus around it (offline DOM model; not rendered QA)");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await checkSourcesControls();
