// The Sources editor controls through every shipped script in the offline DOM
// model: what Show original shows, which text the size and digest describe,
// the Open file popup, and Find after a move to another part of the file. The
// clicks and keys reach the production handlers; only layout is supplied. This
// is not rendered QA.
// Requires: npm ci --prefix tools/ui-startup-deps --ignore-scripts --no-audit --no-fund
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {createRequire} from 'node:module';
import {setTimeout, clearTimeout, setInterval, clearInterval} from 'node:timers';
import {pathToFileURL} from 'node:url';
import {runInContext} from 'node:vm';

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
    await run({window, value, $, key, until, focused: () => focused});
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
  await checkQuickOpen();
  await checkMenuFocus();
  await checkGraph();
  console.log("PASS Sources controls in the shipped scripts: Show original returns to the captured bytes, rewritten code is named and keeps its own size and digest, the map keeps the captured ones, an original range leaves the controls usable, Open file by keyboard and every way to close it, a match in view keeps the line numbers, focus back on More after its items, Graph's Linear state, Find and focus around it (offline DOM model; not rendered QA)");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await checkSourcesControls();
