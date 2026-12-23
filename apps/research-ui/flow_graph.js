/* Session flow graph (protocol/flow-graph-v2.md): every recorded stack of one
 * session as one graph of functions, read top to bottom like a disassembler's
 * CFG. Realms are bands packed into columns in call order. A card lists the
 * calls its function made, one row each, the way a disassembly block lists its
 * instructions; its header is tinted by its kind (JavaScript, Wasm, eval, a
 * request), and edges are coloured by what they are: a call, an await or task,
 * a crossing (a frame, JavaScript and Wasm, a call into eval) or a request. A
 * call into a same-process iframe, a posted task into one, a JavaScript to
 * Wasm call and a call into eval code also say so on their row. A chosen
 * request or card lights the stacks through it, read from the backend on
 * demand, and its lineage can be drawn alone, left to right. The drawing is
 * one canvas; reading, folding, sizing and layout run in flow_graph_worker.js
 * as a Web Worker. Captured names and URLs are painted as glyphs or inserted
 * as text. flow_graph_model.js holds the model, fold and cards. */
/* The CSS custom property stem of each kind: --flow-<stem> is its hue and
 * --flow-<stem>-ink its text colour. */
const FLOW_GRAPH_KIND_TOKENS = Object.freeze({javascript: 'js', eval: 'eval', wasm: 'wasm', request: 'request', navigation: 'navigation', cookie_write: 'cookie', chain: 'chain'});
const FLOW_GRAPH_EDGE_FAMILIES = Object.freeze(['call', 'async', 'cross', 'sink', 'omitted']);
/* Realm bands cycle --flow-realm-0 to -5. */
const FLOW_GRAPH_REALM_HUES = 6;
const FLOW_GRAPH_LIMITS = 'Observed stacks only. A call that never reached a recorded request, navigation, task or cookie write is not drawn.';
/* At and above this zoom a card shows its rows; below it, its name is painted
 * at screen size over a sketch of the rows; below the sketch zoom only boxes
 * remain, and below the band zoom each realm is one block with its counts and
 * the calls between realms bundled, so the whole session fits one view. */
const FLOW_GRAPH_TEXT_ZOOM = 0.85;
const FLOW_GRAPH_SKETCH_ZOOM = 0.2;
const FLOW_GRAPH_BAND_ZOOM = 0.045;
/* The first view fits the whole graph when its rows stay legible; a taller
 * or wider one opens at reading size at its top, never as an unreadable
 * overview: the minimap and Fit are the overview. Below this zoom it starts
 * at the busiest entry of the first band instead of the whole width. */
const FLOW_GRAPH_START_ZOOM = 0.92;
/* The minimap shows only on a canvas at least this wide: on a narrower one
 * it would cover the cards it maps (M still shows it). */
const FLOW_GRAPH_MINIMAP_MIN_W = 820;
/* Stack answers kept per generation: stepping back and forth between cards
 * asks the backend once per card. */
const FLOW_GRAPH_PATH_CACHE = 256;
/* Rows of a Details list drawn at once; the list scrolls over all of them. */
const FLOW_GRAPH_LIST_ROW = 24;

/** Why a realm keeps the layered layout (a graphLayoutClient reason, or
 * one_card, not_served or pending from the pipeline), or '' when it needs
 * none. */
function flowGraphLayoutReason(reason) {
  const {AUTOMATIC} = graphLayoutClient;
  switch (reason?.code) {
    case 'large': return `over ${AUTOMATIC.graphNodes.toLocaleString()} cards or ${AUTOMATIC.graphEdges.toLocaleString()} calls, where Triskel runs only when asked`;
    case 'cancelled': return 'Triskel was stopped';
    case 'wider': return `Triskel would draw it ${reason.ratio.toFixed(1)}\u00d7 wider`;
    case 'taller': return `Triskel would draw it ${reason.ratio.toFixed(1)}\u00d7 taller`;
    case 'mismatch': return 'Triskel\u2019s answer did not match the realm';
    case 'failed': return `Triskel ${reason.status}${reason.detail ? `: ${reason.detail}` : ''}`;
    case 'status': return `the layout route returned ${reason.status}`;
    case 'route_failed': return 'the layout route was unavailable';
    case 'not_served': return 'the layout route is not served here';
    case 'pending': return 'waiting for Triskel';
    default: return '';
  }
}

/** Parses a colour token (#rgb, #rrggbb, rgb() or rgba()) into a canvas
 * colour at `alpha`, for shadows, which take no global alpha of their own. */
function flowGraphAlpha(color, alpha) {
  const text = String(color ?? '').trim();
  let r, g, b;
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})([0-9a-f]{2})?$/i.exec(text);
  if (hex) {
    const digits = hex[1].length === 3 ? [...hex[1]].map(digit => digit + digit).join('') : hex[1];
    [r, g, b] = [0, 2, 4].map(at => parseInt(digits.slice(at, at + 2), 16));
  } else {
    const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/i.exec(text);
    if (!rgb) return text || 'transparent';
    [r, g, b] = rgb.slice(1, 4).map(Number);
  }
  return `rgba(${r}, ${g}, ${b}, ${Math.max(0, Math.min(1, alpha))})`;
}

/** Yields the page's thread between slices of work. A message is never
 * clamped the way a timer is, so a large graph lands at full speed. */
function flowGraphPause() {
  return new Promise(resolve => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => { channel.port1.close(); resolve(); };
    channel.port2.postMessage(null);
  });
}

/** The Graph pane's pipeline (flow_graph_worker.js) in a Web Worker, or on
 * this thread where none starts; `receive` hears every message it sends. A
 * worker that fails is replaced by the pipeline on this thread, which holds
 * no graph yet, so `receive` hears {type: 'restarted'} and loads again. */
function createFlowGraphPipelineClient(receive) {
  let worker = null, local = null;
  const runLocal = () => { local ??= createFlowGraphPipeline(message => queueMicrotask(() => receive(message))); };
  try {
    worker = new Worker('flow_graph_worker.js');
    worker.onmessage = event => receive(event.data);
    worker.onerror = event => { event.preventDefault?.(); worker?.terminate(); worker = null; runLocal(); receive({type: 'restarted'}); };
  } catch {
    worker = null; runLocal();
  }
  return {send(message) { if (worker) worker.postMessage(message); else local.handle(message); }};
}

/**
 * The flow graph view: the Graph pane of the Flow workspace.
 * `open(node)` reveals a resolved function in Sources; `available()` says
 * whether this shell serves the route. `onSelect(info | null, {requested})`
 * hears every change of the selected card or row, clears included, with its
 * cause; `onFollow(info)`, when given, takes Enter or a double-click on a Wasm
 * card instead of Sources; `hostKeys(event)` says which keys the host owns,
 * which the canvas then leaves to it. The README's Flow graph section
 * documents `info` and the returned methods.
 */
function createFlowGraphPanel({host, open = () => {}, available = () => true, onSelect = null, onFollow = null, hostKeys = () => false}) {
  const make = (tag, className = '', text = '') => { const element = document.createElement(tag); if (className) element.className = className; if (text) element.textContent = text; return element; };
  const button = (label, action, aria, className = 'flow-graph-tool') => { const element = make('button', className, label); element.type = 'button'; element.setAttribute('aria-label', aria ?? label); element.addEventListener('click', action); return element; };
  host.classList.add('flow-graph');
  host.hidden = true;
  const body = make('div', 'flow-graph-body');
  const stage = make('div', 'flow-graph-stage');
  const canvas = make('canvas', 'flow-graph-canvas');
  canvas.tabIndex = 0; canvas.setAttribute('role', 'application');
  canvas.setAttribute('aria-label', 'Flow graph of every recorded stack');
  const help = make('p', 'flow-graph-help', 'Arrow keys move between functions. J and K step through the selected function\u2019s calls; Enter follows the call or opens the function (in Sources, or for a Wasm function in the pane beside the graph when there is one); Backspace goes back. Space expands a chain, U goes to a caller, O opens in Sources, S copies the call site, the context menu key or Shift F10 opens actions, I shows details, F centers, C and L copy the name and location, V draws the lit stack\u2019s lineage alone, left to right, M shows or hides the minimap, slash finds, Escape clears the selection or closes details, plus and minus zoom, 0 fits, Shift and arrows pan. A card with more calls than it shows pages through them on its last row; J and K page with the selection.');
  help.id = `flow-graph-help-${Math.random().toString(36).slice(2, 8)}`; help.hidden = true;
  canvas.setAttribute('aria-describedby', help.id);

  // Heading and tools float over the top of the canvas.
  const heading = make('div', 'flow-graph-heading');
  const title = make('strong', 'flow-graph-title', 'Flow graph');
  const stats = make('span', 'flow-graph-stats', '');
  const evidence = make('span', 'flow-graph-evidence', '');
  heading.append(title, stats, evidence);
  const tools = make('div', 'flow-graph-tools');
  const filterLabel = make('label', 'flow-graph-filter');
  const filter = make('input'); filter.type = 'search'; filter.maxLength = 256; filter.placeholder = 'Find function or host'; filter.setAttribute('aria-label', 'Find in the flow graph'); filter.autocomplete = 'off'; filter.spellcheck = false;
  filterLabel.append(filter);
  const matchLabel = make('span', 'flow-graph-matches', ''); matchLabel.setAttribute('aria-live', 'polite');
  const find = make('div', 'flow-graph-find'); find.hidden = true;
  find.append(button('\u25b2', () => stepMatch(-1), 'Previous match'), matchLabel, button('\u25bc', () => stepMatch(1), 'Next match'));
  // Folded or every frame: one radio group, one tab stop, arrows switch.
  const segment = make('div', 'flow-graph-segment'); segment.setAttribute('role', 'radiogroup'); segment.setAttribute('aria-label', 'Pass-through frames');
  const renderCollapse = value => {
    for (const [item, on] of [[folded, value], [every, !value]]) {
      item.setAttribute('aria-checked', String(on));
      item.setAttribute('aria-pressed', String(on));
      item.tabIndex = on ? 0 : -1;
    }
  };
  const setCollapse = (value, focus = false) => {
    renderCollapse(value);
    if (focus) (value ? folded : every).focus();
    if (collapse === value) return;
    collapse = value;
    rebuild();
  };
  const folded = button('Folded', () => setCollapse(true), 'Fold pass-through frames into chains', 'flow-graph-segment-item');
  const every = button('Every frame', () => setCollapse(false), 'Draw every frame', 'flow-graph-segment-item');
  folded.title = 'Fold frames that only pass one call through, inside one realm, into a chain card';
  for (const item of [folded, every]) item.setAttribute('role', 'radio');
  segment.addEventListener('keydown', event => { if (['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key)) { event.preventDefault(); setCollapse(!collapse, true); } });
  segment.append(folded, every);
  renderCollapse(true);
  const zoomBar = make('div', 'flow-graph-zoom-bar');
  const zoomLabel = make('span', 'flow-graph-zoom', '100%');
  zoomBar.append(button('−', () => zoomAt(0.8), 'Zoom out'), zoomLabel, button('+', () => zoomAt(1.25), 'Zoom in'), button('Fit', fit, 'Fit graph to view'));
  // Lineage draws only the lit stack's cards, left to right, in place of the
  // session; the session is one press away.
  const lineageButton = button('Lineage', () => setLineage(!lineageOn), 'Draw only the lit stack\u2019s lineage, left to right', 'flow-graph-tool flow-graph-lineage-toggle');
  lineageButton.setAttribute('aria-pressed', 'false'); lineageButton.disabled = true;
  lineageButton.title = 'Draw only the cards the lit stack walks, causes left of what they led to (V)';
  const refresh = button('Refresh', () => load(true), 'Reload the flow graph');
  tools.append(filterLabel, find, segment, lineageButton, zoomBar, refresh);
  // The banner holds what stays true until dealt with (a failed refresh);
  // passing feedback (a copy) uses the toast, so it never hides a warning.
  const banner = make('div', 'flow-graph-banner'); banner.setAttribute('role', 'status'); banner.hidden = true;
  const bannerText = make('span', '', ''), bannerRetry = make('button', 'secondary-button', 'Retry'); bannerRetry.type = 'button'; bannerRetry.hidden = true;
  bannerRetry.addEventListener('click', () => load(true));
  banner.append(bannerText, bannerRetry);
  const toast = make('div', 'flow-graph-toast'); toast.setAttribute('role', 'status'); toast.hidden = true;
  const stateBox = make('div', 'flow-graph-state'); stateBox.setAttribute('role', 'status'); stateBox.setAttribute('aria-live', 'polite');
  const stateTitle = make('strong', '', ''), stateText = make('p', '', ''), retry = make('button', 'secondary-button', 'Retry'); retry.type = 'button'; retry.hidden = true;
  retry.addEventListener('click', () => load(true));
  stateBox.append(stateTitle, stateText, retry);
  const minimap = make('canvas', 'flow-graph-minimap'); minimap.setAttribute('aria-hidden', 'true');
  const tooltip = make('div', 'flow-graph-tooltip'); tooltip.setAttribute('role', 'tooltip'); tooltip.hidden = true;
  const menu = make('div', 'flow-graph-menu'); menu.setAttribute('role', 'menu'); menu.setAttribute('aria-label', 'Card actions'); menu.hidden = true;
  // Heading and tools come first in tab order; they float over the canvas.
  stage.append(heading, tools, canvas, help, banner, toast, minimap, tooltip, menu, stateBox);
  const inspector = make('aside', 'flow-graph-inspector'); inspector.setAttribute('aria-label', 'Flow graph details'); inspector.hidden = true;
  body.append(stage, inspector);

  // Status bar: the selection, the evidence behind the graph, the key.
  const status = make('div', 'flow-graph-status');
  // The selection line: what is selected gives way, its count never does.
  const selectionText = make('span', 'flow-graph-selection', ''); selectionText.setAttribute('aria-live', 'polite');
  const selectionWhat = make('span', 'flow-graph-selection-what', ''), selectionCount = make('span', 'flow-graph-selection-count', '');
  selectionText.append(selectionWhat, selectionCount);
  function setSelectionText(what = '', count = '') {
    selectionWhat.textContent = what; selectionCount.textContent = count;
    selectionText.title = [what, count].filter(Boolean).join(' · ');
    selectionText.toggleAttribute('data-empty', !what && !count);
  }
  setSelectionText();
  const summary = make('span', 'flow-graph-summary', '');
  const engineLabel = make('span', 'flow-graph-engine', '');
  // Triskel has no deadline: its elapsed seconds while it runs in the
  // background, and a button that lays out the realms it did not run on
  // unasked, or stops it while it runs.
  const engineRun = make('span', 'flow-graph-engine-run', ''); engineRun.setAttribute('role', 'status'); engineRun.setAttribute('aria-live', 'polite'); engineRun.hidden = true;
  const triskelButton = button('Lay out with Triskel', () => {
    // A stopped run asks again only when asked again.
    triskelAll = !triskelRunning;
    pipeline.send({op: triskelRunning ? 'cancel' : 'triskel'});
  }, 'Lay out the large realms with Triskel', 'flow-graph-tool flow-graph-triskel');
  triskelButton.hidden = true;
  // What this graph is missing, in a row of its own over the status bar.
  const limits = make('p', 'flow-graph-limits'); limits.setAttribute('role', 'note');
  // The key scrolls in the pane, so it takes focus: the arrow keys read it.
  const legend = make('div', 'flow-graph-legend'); legend.id = `flow-graph-legend-${Math.random().toString(36).slice(2, 8)}`;
  legend.tabIndex = 0; legend.setAttribute('role', 'region'); legend.setAttribute('aria-label', 'Key to the flow graph');
  const requestAgain = button('Request stack', () => { if (requestKey) lightRequest(requestKey); canvas.focus({preventScroll: true}); }, 'Light the stack of the chosen request again', 'flow-graph-tool flow-graph-request-again');
  requestAgain.hidden = true;
  const keyToggle = button('Key', () => {
    const opening = !status.hasAttribute('data-key-open');
    setKey(opening);
    if (opening) { legend.scrollTop = 0; legend.focus({preventScroll: true}); }
  }, 'Show the key', 'flow-graph-tool flow-graph-key-toggle');
  keyToggle.setAttribute('aria-expanded', 'false'); keyToggle.setAttribute('aria-controls', legend.id);
  const setKey = isOpen => { status.toggleAttribute('data-key-open', isOpen); keyToggle.setAttribute('aria-expanded', String(isOpen)); };
  status.addEventListener('focusout', event => { if (event.relatedTarget && !status.contains(event.relatedTarget)) setKey(false); });
  // WebKit does not focus a clicked button, so focus alone never closes the
  // key there: any press outside it, or Escape anywhere in the view, does.
  host.ownerDocument?.addEventListener?.('pointerdown', event => { if (status.hasAttribute('data-key-open') && !legend.contains(event.target) && event.target !== keyToggle) setKey(false); }, true);
  // The keyboard goes from the key back to its button, never to the page.
  host.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || !status.hasAttribute('data-key-open')) return;
    event.stopPropagation(); setKey(false);
    if (status.contains(event.target)) keyToggle.focus();
  }, true);
  // Two columns, side by side in a wide pane: what is drawn, then the rest.
  let keyColumn = null, keyPart = null;
  const addKeyColumn = () => { keyColumn = make('div', 'flow-graph-key-column'); legend.append(keyColumn); };
  const keySection = title => { keyPart = make('section', 'flow-graph-key-section'); keyPart.append(make('h4', '', title)); keyColumn.append(keyPart); };
  const keyRow = (mark, label) => { const item = make('span', 'flow-graph-key'); item.append(mark, make('span', '', label)); keyPart.append(item); };
  const keyTag = (text, tone, kind) => { const tag = make('b', 'flow-graph-key-tag', text); if (tone) tag.dataset.tone = tone; if (kind) tag.dataset.kind = kind; return tag; };
  addKeyColumn();
  keySection('Edges');
  for (const [family, label] of [['call', 'call'], ['async', 'await or posted task'], ['cross', 'crosses a frame, JS ↔ Wasm or into eval'], ['sink', 'request, navigation or cookie write'], ['omitted', 'frames omitted']]) keyRow(make('i', `flow-graph-key-line flow-graph-key-${family}`), label);
  keyRow(make('i', 'flow-graph-key-line flow-graph-key-glow'), 'the lit stack glows; edges off it fade');
  keySection('Rows');
  keyRow(keyTag('call', 'call'), 'a mnemonic in its edge\u2019s colour');
  keyRow(keyTag('setTimeout', 'async'), 'an await or a posted task');
  keyRow(keyTag('; → frame', 'cross'), 'what a call crosses, after its callee');
  keyRow(keyTag('request', 'sink'), 'a request, navigation or cookie write it made');
  keySection('Cards');
  // The kinds in one wrapped row: each tints its card's header and names
  // its pill.
  const kinds = make('div', 'flow-graph-key-kinds');
  for (const kind of ['javascript', 'eval', 'wasm', 'request', 'chain']) { const item = make('span', 'flow-graph-key-kind'); item.append(keyTag(FLOW_GRAPH_KIND_TAGS[kind].toUpperCase(), null, kind), make('span', '', FLOW_GRAPH_KIND_LABELS[kind])); kinds.append(item); }
  kinds.append(make('span', 'flow-graph-key-kinds-note', 'each tints its card\u2019s header'));
  keyPart.append(kinds);
  keyRow(keyTag('18', 'badge'), 'distinct stacks that passed through the card');
  keyRow(make('i', 'flow-graph-key-mark'), 'dashed: an unresolved frame');
  keyRow(make('i', 'flow-graph-key-stub'), 'a dashed stub above: earlier async callers not recorded');
  keyRow(make('i', 'flow-graph-key-sample'), 'a dashed ring around it: the function a timeline sample is in');
  addKeyColumn();
  keySection('Realms');
  keyRow(make('i', 'flow-graph-key-band'), 'a band each, stacked in call order: a realm that calls or posts into another sits above it');
  keySection('Keys');
  for (const [keys, label] of [['\u2190\u2191\u2192\u2193', 'move between cards'], ['J K', 'step through calls'], ['\u21a9', 'follow the call, or open'], ['\u232b', 'go back'], ['U', 'go to the caller'], ['O  S', 'open in Sources, copy call site'],
    ['I  F  M', 'details, center, minimap'], ['C  L', 'copy name, location'], ['V', 'lineage of the lit stack'], ['/', 'find'], ['0  +  \u2212', 'fit and zoom']]) keyRow(keyTag(keys, 'call'), label);
  const keyLimits = make('p', '', FLOW_GRAPH_LIMITS); keyColumn.append(keyLimits);
  const detailsToggle = button('Details', () => setDetails(!detailsOpen), 'Show details', 'flow-graph-tool flow-graph-details-toggle');
  detailsToggle.setAttribute('aria-pressed', 'false');
  status.append(selectionText, requestAgain, summary, engineLabel, engineRun, triskelButton, keyToggle, legend, detailsToggle);
  // The rename editor's own slot: Details is rebuilt on every refresh.
  const nameHost = make('div', 'flow-graph-name-host');
  stage.append(nameHost);
  host.append(body, limits, status);

  const ctx = canvas.getContext?.('2d');
  const miniCtx = minimap.getContext?.('2d');
  const tokenNames = {bg: '--graph-canvas', card: '--flow-card', cardLine: '--flow-card-line', cardRule: '--flow-card-rule', shadow: '--flow-card-shadow',
    badgeFill: '--flow-badge-fill', badge: '--flow-badge', tagFill: '--flow-tag-fill', rowFill: '--flow-row-fill', box: '--flow-box', mini: '--flow-minimap',
    text: '--text', muted: '--muted', faint: '--faint', accent: '--accent', soft: '--accent-soft', mono: '--mono', sans: '--sans',
    site: '--flow-site', note: '--flow-note', mark: '--flow-mark', viewport: '--flow-viewport', researcher: '--researcher-name'};
  const alphaNames = {head: '--flow-tint-head', tag: '--flow-tint-tag', tagLine: '--flow-tint-tag-line', row: '--flow-tint-row', band: '--flow-tint-band', bandLine: '--flow-tint-band-line', border: '--flow-tint-border'};
  let tokens = {kind: {}, ink: {}, edge: {}, rowInk: {}, realm: [], alpha: {}};
  // Without a 2D context (an offline DOM) cards take the default advances.
  let measure = FLOW_GRAPH_MEASURE;
  const pillWidths = new Map();
  const readTokens = () => {
    const style = getComputedStyle(host);
    const read = name => style.getPropertyValue(name).trim();
    const next = {kind: {}, ink: {}, edge: {}, rowInk: {}, alpha: {}};
    for (const [key, name] of Object.entries(tokenNames)) next[key] = read(name);
    // A kind's hue tints its card; its ink is the text in that colour.
    for (const [kind, stem] of Object.entries(FLOW_GRAPH_KIND_TOKENS)) { next.kind[kind] = read(`--flow-${stem}`); next.ink[kind] = read(`--flow-${stem}-ink`); }
    for (const family of FLOW_GRAPH_EDGE_FAMILIES) { next.edge[family] = read(`--flow-edge-${family}`); next.rowInk[family] = read(`--flow-ink-${family}`); }
    next.realm = Array.from({length: FLOW_GRAPH_REALM_HUES}, (_, index) => read(`--flow-realm-${index}`));
    for (const [key, name] of Object.entries(alphaNames)) next.alpha[key] = Number.parseFloat(read(name));
    tokens = next; tokensRead = true; miniKey = ''; miniHighlightKey = ''; labelSides = null; pillWidths.clear();
    cards?.forEach(item => { item.fit = null; });
    if (ctx) {
      // Monospace: one advance per font sizes every card. The pipeline sizes
      // cards where no canvas measures, so the pills go to it as numbers.
      const advance = font => { ctx.font = font; return ctx.measureText('0000000000').width / 10; };
      measure = {row: advance(`11.5px ${tokens.mono}`), head: advance(`600 12.5px ${tokens.mono}`), badge: advance(`10.5px ${tokens.mono}`), pill: FLOW_GRAPH_MEASURE.pill,
        pills: Object.fromEntries(Object.values(FLOW_GRAPH_KIND_TAGS).map(tag => [tag, pillWidth(tag)]))};
    }
  };
  /** The kind pill's text width: small capitals, letter-spaced. */
  function pillWidth(tag) {
    if (!pillWidths.has(tag)) { setPillFont(); pillWidths.set(tag, ctx.measureText(tag.toUpperCase()).width); clearLetterSpacing(); }
    return pillWidths.get(tag);
  }
  const setPillFont = () => { ctx.font = `600 9.5px ${tokens.sans}`; if ('letterSpacing' in ctx) ctx.letterSpacing = '0.6px'; };
  const clearLetterSpacing = () => { if ('letterSpacing' in ctx) ctx.letterSpacing = '0px'; };
  if (typeof MutationObserver === 'function') new MutationObserver(() => { readTokens(); requestDraw(); }).observe(document.documentElement, {attributes: true, attributeFilter: ['data-theme']});
  globalThis.matchMedia?.('(prefers-color-scheme: dark)')?.addEventListener?.('change', () => { readTokens(); requestDraw(); });

  // Reading, folding, sizing and layout run in the pipeline's worker, or on
  // this thread where none starts; all it sends comes to receive().
  const pipeline = createFlowGraphPipelineClient(message => receive(message));
  let session = null, requested = null, status_ = 'idle', error = '', model = null, display = null, cards = null, layout = null;
  // The session's layout, and while Lineage is on the lineage drawn in its
  // place (`lineage` is the layout the pipeline laid out for the lit stack).
  let sessionLayout = null, lineage = null, lineageOn = false;
  // `triskelAll` sends every realm, whatever its size, until the session
  // changes or a run is stopped; `triskelWait` stops the elapsed seconds.
  let triskelAll = false, triskelRunning = false, triskelWait = null;
  let collapse = true, expanded = new Set(), selected = -1, selectedRow = -1, highlight = null, highlightLabel = '', matches = [], matchSet = new Set(), matchIndex = -1, requestKey = null, requestUnrecorded = false, shownRequest = '', visible = false;
  // The workspace's timeline mark: a Wasm function (and row) a sample points
  // to, apart from the selection. The selection last reported to onSelect.
  let mark = null, markTarget = null, reported = '', keyIndex = null, labelSides = null;
  // Who is changing the selection while a call runs, as onSelect reports it:
  // null is the researcher ('pick'); 'host' a public setter or show() acting
  // for the host; 'replay' the graph putting back what it had after a
  // refresh or a new layout; 'silent' a setter whose return value answers.
  let cause = null;
  const as = (next, run) => { const was = cause; cause = next; try { return run(); } finally { cause = was; } };
  // What to select once the next layout lands, asked for while there was
  // none or it was being replaced, each with the cause that asked: a `key`
  // the host asked for, the lit `request`, the `card` (and row) the graph
  // had. The first of them that is in the new graph wins, in that order.
  let intent = null;
  const expect = (kind, wanted) => { intent = {...intent, [kind]: wanted}; };
  // Jobs the pipeline answers. A load, a refold, a lineage and a Find each
  // carry the id of the request that started them; an answer to an older
  // one is dropped. A load's document arrives in slices into `incoming`, and
  // a fold waits in `packedFold` for its layout. Landing a fold awaits its
  // unpacking, so what follows it waits in `landing`.
  let jobs = 0, loadJob = 0, foldJob = 0, shownFold = 0, lineageJob = 0, findJob = 0, incoming = null, packedFold = null, landing = Promise.resolve();
  // The cause each fold job reports its selection change with.
  const reasons = new Map();
  // A fold asked for while a refresh read applies to the graph on screen;
  // the refreshed graph is folded again with it once it lands.
  let foldedDuringLoad = false;
  // The minimap shows on a wide canvas unless M hid it, and on a narrow one
  // only when M showed it: null follows the width.
  let layingOut = false, highlightFromRequest = false, detailsOpen = false, minimapPref = null;
  // A stack answer being read for the selection or the request; the lit set
  // and the fold the drawn lineage was laid out for.
  let stacksPending = false, lineageFor = null;
  // A read in flight; the stack count the host gave on the last show() and
  // when the last read started, so an empty graph asks again only for more.
  let reading = false, hostStacks = null, loadedStacks = null, tokensRead = false;
  // The first row each paged card shows, by card key.
  const pages = new Map();
  // This generation's stack answers, by query, and the latest asked for.
  const stackAnswers = new Map();
  let stackToken = 0;
  // Cards visited by following calls, for Backspace.
  const history = [];
  // What the pointer is over: a card and its row or pager half (-1 back, 1
  // on), an edge, or in the overview a realm's band.
  const noHover = () => ({node: -1, row: -1, edge: -1, pager: 0, band: -1});
  let hover = noHover(), edgeBounds = null, edgeFlat = [], overview = null;
  let view = {x: 0, y: 0, z: 1}, cssW = 0, cssH = 0, dpr = 1, frame = 0, needsStart = false, miniKey = '', miniBase = null, miniHighlightKey = '', miniLit = null, miniFit = null;
  const ROUTE = flowGraphLayout.ROUTE;

  // Every change of view asks for a draw, so the view is kept on the drawing
  // here, as in the block graph.
  const requestDraw = () => {
    if (layout && cssW) view = graphBoundView(view, layout.width, layout.height, cssW, cssH);
    if (visible && !frame) frame = requestAnimationFrame(() => { frame = 0; draw(); });
  };
  /** How much of the stage's right Details covers: in a narrow panel it is
   * a drawer over the canvas, beside it otherwise. */
  const drawerWidth = () => detailsOpen && globalThis.getComputedStyle?.(inspector)?.position === 'absolute' ? inspector.offsetWidth ?? 0 : 0;
  /** The heading and the tools share the top of the stage left of any
   * drawer. When the heading's whole text and the tools do not fit side by
   * side, as when Find widens or Details opens, the tools move under the
   * heading rather than cut it, and wrap there rather than run under the
   * drawer; the backdrop ends below whichever reaches lower. */
  function syncToolsWidth() {
    const drawer = drawerWidth();
    host.style.setProperty('--flow-drawer-w', `${drawer}px`);
    const toolsW = Math.ceil(tools.offsetWidth || 0);
    host.style.setProperty('--flow-tools-w', `${toolsW}px`);
    let want = 0;
    for (const part of heading.children) if (part.textContent) want += part.scrollWidth + (want ? 12 : 0);
    // The heading's left inset, the tools' right one and the gap between.
    host.toggleAttribute('data-tools-below', 18 + want + 48 + toolsW + 12 > stage.clientWidth - drawer);
    host.style.setProperty('--flow-band-h', `${Math.max(heading.offsetTop + heading.offsetHeight, tools.offsetTop + tools.offsetHeight) + 18}px`);
  }
  function resize() {
    if (!visible) return;
    const shown = selected >= 0 && onScreen(selected);
    ({cssW, cssH, dpr} = graphFitCanvas(canvas, stage));
    miniKey = ''; miniHighlightKey = '';
    syncToolsWidth();
    if (needsStart && layout && cssW > 1) { needsStart = false; start(); return; }
    // A pane opening beside or under the stage never hides the selected card:
    // the view pans, at the same zoom, until the card's right and bottom edges
    // are in view or its left or top edge would leave.
    if (shown) {
      const box = nodeBox(selected), area = freeArea(), margin = 24;
      const pan = (from, to, low, high) => Math.max(0, Math.min(to + margin - high, from - margin - low)) / view.z;
      const x = (box.x - view.x) * view.z, y = (box.y - view.y) * view.z;
      view.x += pan(x, x + box.w * view.z, area.left, area.right);
      view.y += pan(y, y + box.h * view.z, area.top, area.bottom);
    }
    requestDraw();
  }
  if (typeof ResizeObserver === 'function') {
    new ResizeObserver(resize).observe(stage);
    // Find opening widens the tools; the heading gives way at once.
    new ResizeObserver(syncToolsWidth).observe(tools);
  }
  window.addEventListener('resize', resize);

  function setState(kind, headingText = '', message = '', canRetry = false, retryLabel = 'Retry') {
    status_ = kind;
    stateBox.hidden = kind === 'ready';
    stateBox.dataset.kind = kind;
    stateTitle.textContent = headingText; stateText.textContent = message; retry.hidden = !canRetry; retry.textContent = retryLabel;
    host.dataset.state = kind;
  }
  /** Whether the pipeline has Triskel requests in flight: their elapsed
   * seconds beside Cancel. */
  function triskelProgress(running) {
    if (!running) { stopTriskelWait(); return; }
    if (triskelRunning) return;
    triskelRunning = true;
    triskelWait = graphTriskelElapsed(text => { engineRun.textContent = text; });
    renderTriskel();
  }
  function stopTriskelWait() {
    triskelWait?.(); triskelWait = null; triskelRunning = false;
    engineRun.textContent = '';
    renderTriskel();
  }
  function renderTriskel() {
    const realms = sessionLayout?.engine?.realms ?? [];
    const offered = available() && realms.some(item => item.reason?.code === 'large' || item.reason?.code === 'cancelled');
    const focused = host.ownerDocument?.activeElement === triskelButton;
    // A lineage is laid out in the app; the session's realms run behind it.
    const behind = Boolean(lineageOn && lineage);
    engineRun.hidden = behind || !triskelRunning;
    triskelButton.hidden = behind || !(triskelRunning || offered);
    triskelButton.textContent = triskelRunning ? 'Cancel' : 'Lay out with Triskel';
    triskelButton.setAttribute('aria-label', triskelRunning ? 'Stop Triskel and keep the layered layout' : 'Lay out the large realms with Triskel');
    triskelButton.title = triskelRunning ? 'Stop Triskel and keep the layered layout.'
      : `Triskel lays out realms of up to ${graphLayoutClient.AUTOMATIC.graphNodes.toLocaleString()} cards unasked. A larger realm takes it longer, and it has no size limit.`;
    if (focused && triskelButton.hidden) canvas.focus({preventScroll: true});
  }
  let flashTimer = 0;
  /** Passing feedback, in its own toast: a warning in the banner stays. */
  function flash(text, kind = 'info') {
    toast.hidden = false; toast.dataset.kind = kind; toast.textContent = text;
    clearTimeout(flashTimer); flashTimer = setTimeout(() => { toast.hidden = true; }, 1800);
  }
  function setBanner(kind, text) {
    banner.hidden = !kind; banner.dataset.kind = kind ?? ''; bannerText.textContent = text ?? ''; bannerRetry.hidden = kind !== 'error';
  }
  function setDetails(isOpen) {
    if (isOpen) setKey(false);
    detailsOpen = isOpen;
    inspector.hidden = !isOpen; host.toggleAttribute('data-details', isOpen);
    syncToolsWidth();
    detailsToggle.setAttribute('aria-pressed', String(isOpen));
    detailsToggle.setAttribute('aria-label', isOpen ? 'Hide details' : 'Show details');
    if (isOpen) renderInspector();
    // A Details sheet over the bottom of a narrow canvas must not hide the
    // card it describes.
    if (isOpen && selected >= 0 && layout) requestAnimationFrame(() => { if (detailsOpen && selected >= 0) ensureVisible(selected); });
  }

  const sessionKey = () => session ? String(session) : null;
  function load(force = false) {
    if (!available()) {
      setState('unavailable', 'Flow graph needs the live backend', 'This stored-evidence window has no flow graph route. Open the session in the live workspace or with make ui.');
      return;
    }
    if (!session) { setState('empty', 'No capture session', 'Capture requests in a live session, then return here to see every recorded stack as one graph.'); return; }
    // A read already running for this session is left to finish.
    if (reading && requested === sessionKey()) return;
    if (!force && requested === sessionKey() && model) return;
    requested = sessionKey();
    loadedStacks = hostStacks;
    reading = true;
    if (!model) setState('loading', 'Building the flow graph…', 'Folding every recorded stack of this session.');
    else setBanner('loading', 'Refreshing the flow graph…');
    refresh.disabled = true;
    // Expanded chains are named by their function, since a new generation
    // numbers its nodes anew.
    const keepExpanded = model ? [...expanded].map(id => flowGraphNodeKey(model.nodes[Number(id)])) : [];
    loadJob = foldJob = ++jobs; incoming = null; packedFold = null; foldedDuringLoad = false;
    reasons.set(loadJob, 'replay');
    pipeline.send({op: 'load', id: loadJob, session: requested, measure, collapse, expanded: keepExpanded, triskel: available(), all: triskelAll});
  }

  /** Folds the model again (a chain expanded or folded, every frame drawn or
   * not); the pipeline lays out again only the bands that changed. A
   * selection change it makes is reported with `why` unless an intent it
   * applies has its own cause. */
  function rebuild({cause: why = 'pick'} = {}) {
    if (!model) return;
    if (reading) foldedDuringLoad = true;
    // Once the refreshed document is here the pipeline holds its graph, and
    // this fold waits for it.
    if (incoming) return;
    foldJob = ++jobs; packedFold = null; layingOut = true;
    reasons.set(foldJob, why);
    if (layout) setBanner('loading', 'Laying out the realms that changed…');
    pipeline.send({op: 'refold', id: foldJob, generation: model.doc.generation, collapse, expanded: [...expanded], measure});
  }

  /** Every message the pipeline sends. */
  function receive(message) {
    const {id, type} = message;
    if (type === 'restarted') { reading = false; if (session) load(true); return; }
    if (type === 'error') { landing = landing.then(() => failed(message)); return; }
    if (id === loadJob && reading) {
      if (type === 'progress') { renderProgress(message); return; }
      if (type === 'doc') {
        incoming = {head: message.head, nodes: [], edges: [], expanded: []};
        if (!model) setState('loading', 'Laying out…', `${countText(message.head.node_count, 'function')} and sinks in ${message.head.contexts.length.toLocaleString()} ${message.head.contexts.length === 1 ? 'realm' : 'realms'}.`);
        return;
      }
      if (type === 'nodes') { if (incoming) for (const node of message.items) incoming.nodes.push(node); return; }
      if (type === 'edges') { if (incoming) for (const edge of message.items) incoming.edges.push(edge); return; }
      if (type === 'expanded') { if (incoming) incoming.expanded = message.expanded; return; }
    }
    // A refresh's fold lands even when a fold of the graph on screen was
    // asked for while it read.
    if (id === foldJob || (id === loadJob && incoming)) {
      if (type === 'fold') { packedFold = message.packed; return; }
      if (type === 'layout') {
        const packed = packedFold;
        packedFold = null;
        landing = landing.then(() => (message.swap ? swapIn(id, message.layout) : land(id, packed, message.layout))).catch(problem => failed({id, error: problem?.message}));
        return;
      }
      if (type === 'engine') { landing = landing.then(() => { if (id === shownFold && sessionLayout) { sessionLayout.engine = message.engine; renderEngine(); if (detailsOpen && selected < 0) renderInspector(); } }); return; }
      if (type === 'triskel') { landing = landing.then(() => { if (id === shownFold) triskelProgress(message.running); }); return; }
    }
    if (type === 'lineage' && id === lineageJob) { landing = landing.then(() => landLineage(message)); return; }
    if (type === 'find' && id === findJob) landing = landing.then(() => landFind(message));
  }
  function renderProgress(message) {
    let text;
    if (message.stage === 'folding') {
      const done = Number(message.coverage?.folded_bytes ?? 0), end = Number(message.coverage?.store_end ?? 0);
      text = `Folding every recorded stack of this session${end ? `: ${Math.min(99, Math.floor(done / end * 100))}% of the store read` : ''}.`;
    } else text = `Reading the graph: ${message.read.toLocaleString()} of ${countText(message.total, 'function')} and sinks.`;
    if (!model) setState('loading', 'Building the flow graph…', text); else setBanner('loading', `Refreshing the flow graph. ${text}`);
  }
  function failed({id, error: text}) {
    if (id === lineageJob) { lineageJob = 0; flash(`The lineage could not be laid out. ${text ?? ''}`.trim(), 'error'); return; }
    if (id === findJob) { flash(`Find failed. ${text ?? ''}`.trim(), 'error'); return; }
    if (id !== loadJob && id !== foldJob) return;
    const refreshing = id === loadJob && reading;
    reading = false; refresh.disabled = false; layingOut = false; incoming = null;
    error = text ?? 'The flow graph could not be loaded.';
    if (model) setBanner('error', `${refreshing ? 'Refresh failed' : 'Layout failed'}. Showing the previous graph. ${error}`);
    else setState('error', refreshing ? 'Could not build the flow graph' : 'Could not lay out the flow graph', error, true);
  }

  /** A fold and its layout, drawn together: the drawn display, cards and
   * layout change only when both are ready, so a card is never drawn at
   * another card's position. A load lands its new model with them. */
  async function land(id, packed, nextLayout) {
    let nextModel = model;
    const fresh = id === loadJob && incoming;
    if (fresh) { nextModel = flowGraphModel({...incoming.head, nodes: incoming.nodes, edges: incoming.edges}); nextModel.session = requested; }
    const nextDisplay = await flowGraphUnpack(nextModel, packed, {pause: flowGraphPause});
    if (fresh ? id !== loadJob : id !== foldJob) return;
    const why = reasons.get(id) ?? 'pick';
    reasons.delete(id);
    if (fresh) {
      foldJob = id;
      const refold = foldedDuringLoad && model ? [...expanded].map(index => flowGraphNodeKey(model.nodes[Number(index)])) : null;
      foldedDuringLoad = false;
      // A refresh keeps the lit request or the selection, the expanded
      // chains and the view wherever the same functions are still there.
      if (highlightFromRequest && !intent?.request) expect('request', {reveal: false, cause: 'replay'});
      else if (selected >= 0 && display && !intent?.card) expect('card', {key: cardKey(selected), row: selectedRow, cause: 'replay'});
      const first = !model;
      model = nextModel; expanded = new Set(incoming.expanded); incoming = null; reading = false; refresh.disabled = false;
      selected = -1; selectedRow = -1; highlight = null; highlightLabel = ''; stackAnswers.clear(); stackToken += 1;
      setBanner(null);
      apply(nextDisplay, nextLayout, {first, why, id});
      if (refold) { expanded = new Set(refold.map(modelIndexOfKey).filter(index => index >= 0).map(String)); rebuild({cause: 'replay'}); }
    } else {
      setBanner(null);
      apply(nextDisplay, nextLayout, {first: false, why, id});
    }
  }
  function apply(nextDisplay, nextLayout, {first, why, id}) {
    layingOut = false; shownFold = id;
    const keep = selected >= 0 ? display?.nodes[selected]?.members?.[0] : null;
    // A refold keeps the selected card where it was on screen: an expanded
    // chain's members start where the chain card was.
    const anchor = keep !== null && keep !== undefined && layout && Number.isFinite(layout.x[selected]) ? screenOf(selected) : null;
    if (!nextDisplay.nodes.length) {
      display = nextDisplay; cards = []; layout = null; sessionLayout = null; lineage = null; keyIndex = null; markTarget = null; overview = null;
      selected = -1; selectedRow = -1; highlight = null; highlightFromRequest = false; setSelectionText(); requestAgain.hidden = true;
      notify(why);
      const records = model.doc.stacks?.records ?? {}, walked = Object.values(model.doc.stacks?.not_walked ?? {}).reduce((sum, value) => sum + value, 0);
      const stacks = FLOW_GRAPH_STACK_RECORDS.reduce((sum, type) => sum + (records[type] ?? 0), 0);
      setState('empty', 'No recorded stacks in this session', stacks > walked
        ? 'Stack records were found, but none could be decoded into frames. Details lists why.'
        : walked
          ? 'Every recorded request in this session started with no script on the stack: the parser, a preload, or a deferred start.'
          : 'Request stacks are recorded when the session runs with request stacks on (the packaged app does when Network and Artifact capture are on). Refresh once the page has made requests.', true, 'Refresh');
      renderSummary(); renderInspector(); renderLineageButton();
      return;
    }
    display = nextDisplay; cards = new Array(display.nodes.length); sessionLayout = nextLayout; lineage = null; layout = sessionLayout;
    keyIndex = null; labelSides = null; invalidateGeometry(); hover = noHover();
    findMark();
    selected = keep === null || keep === undefined ? -1 : display.displayOf[keep] ?? -1;
    selectedRow = -1;
    if (highlight?.answer) highlight = {...flowGraphHighlight(display, highlight.answer), answer: highlight.answer};
    renderSummary(); applyFilter(); renderInspector(); renderSelection(); renderLineageButton();
    setState('ready');
    const wanted = intent;
    intent = null;
    if (first) { needsStart = cssW <= 1; start(); }
    else if (anchor && selected >= 0) keepOnScreen(selected, anchor);
    else if (selected >= 0 && !wanted) ensureVisible(selected); else requestDraw();
    if (!applyIntent(wanted)) notify(why);
    if (lineageOn) requestLineage();
  }
  /** A layout with more realms laid out by Triskel, for the fold on screen.
   * The selected card, else the one nearest the middle of the view, stays
   * where it is on screen. */
  function swapIn(id, nextLayout) {
    if (id !== shownFold || !display || nextLayout.x.length !== display.nodes.length) return;
    const anchorIndex = lineageOn ? -1 : selected >= 0 && onScreen(selected) ? selected : middleCard();
    const anchor = anchorIndex >= 0 ? screenOf(anchorIndex) : null;
    sessionLayout = nextLayout;
    if (!lineageOn) {
      layout = sessionLayout; labelSides = null; invalidateGeometry();
      if (anchor) keepOnScreen(anchorIndex, anchor); else requestDraw();
    }
    renderEngine();
    if (detailsOpen && selected < 0) renderInspector();
  }

  /** Applies `wanted`, the intent a layout found: the first kind that is in
   * this graph, reported with its own cause. Says whether one applied. */
  function applyIntent(wanted) {
    if (wanted?.key && indexOfKey(wanted.key.key) >= 0) {
      as(wanted.key.cause, () => selectKey(wanted.key.key, wanted.key.reveal));
      return true;
    }
    if (wanted?.request && requestKey) {
      as(wanted.request.cause, () => lightRequest(requestKey, {reveal: wanted.request.reveal}));
      return true;
    }
    const index = wanted?.card ? indexOfKey(wanted.card.key) : -1;
    if (index < 0) return false;
    const row = wanted.card.row < card(index).rows.length ? wanted.card.row : -1;
    as(wanted.card.cause, () => selectCard(index, {reveal: false, row}));
    return true;
  }

  function renderSummary() {
    const doc = model?.doc;
    if (!doc) { stats.textContent = ''; stats.title = ''; evidence.textContent = ''; summary.textContent = ''; limits.textContent = ''; return; }
    let functions = 0;
    for (const node of doc.nodes) if (!FLOW_GRAPH_SINKS.has(node.kind)) functions += 1;
    const sinks = doc.nodes.length - functions, distinct = doc.stacks.distinct;
    const parts = [`${distinct.toLocaleString()} distinct ${distinct === 1 ? 'stack' : 'stacks'}`, `${functions.toLocaleString()} ${functions === 1 ? 'function' : 'functions'}`,
      `${sinks.toLocaleString()} ${sinks === 1 ? 'sink' : 'sinks'}`, `${model.contexts.length.toLocaleString()} ${model.contexts.length === 1 ? 'realm' : 'realms'}`];
    if (display?.groups) parts.push(`${display.groups.toLocaleString()} ${display.groups === 1 ? 'chain' : 'chains'} folded`);
    // The heading names the count that matters; the rest is in its tooltip
    // and the key.
    stats.textContent = `${distinct.toLocaleString()} ${distinct === 1 ? 'stack' : 'stacks'}`;
    stats.title = parts.join(' · ');
    const {frame, language, dynamic} = flowGraphCrossings(display);
    const crossings = [[frame, 'frame'], [language, 'JS ↔ Wasm'], [dynamic, 'into eval']].filter(([count]) => count).map(([count, label]) => `${count.toLocaleString()} ${label}`);
    summary.textContent = `${countText(doc.stacks?.occurrences ?? 0, 'stack record')} · ${crossings.length ? `crossings: ${crossings.join(', ')}` : 'no crossings'}`;
    const notes = [];
    if (doc.coverage?.malformed_records) notes.push(`${doc.coverage.malformed_records.toLocaleString()} malformed ${doc.coverage.malformed_records === 1 ? 'record was' : 'records were'} not folded.`);
    if (doc.coverage?.index_damage) notes.push(`${doc.coverage.index_damage}. Nothing from there is in this graph.`);
    if (model.dropped) notes.push(`${countText(model.dropped, 'malformed edge is', 'malformed edges are')} not drawn.`);
    renderEngine();
    // The note names only what this graph is missing; what no graph shows is
    // in the key.
    limits.textContent = notes.join(' ');
    evidence.textContent = 'observed';
    evidence.dataset.partial = String(notes.length > 0);
    evidence.title = notes.join(' ') || 'Every record and artifact of the session was folded.';
    syncToolsWidth();
    keyLimits.textContent = `${parts.join(' · ')}. ${FLOW_GRAPH_LIMITS}${doc.not_shown?.length ? ` Stacks cannot show ${doc.not_shown.join('; ')}.` : ''}`;
  }

  /** Which engine laid out the realms, and why a realm kept the layered one. */
  function renderEngine() {
    const engine = layout?.engine, realms = sessionLayout?.engine?.realms ?? [];
    renderTriskel();
    if (!engine) { engineLabel.textContent = ''; engineLabel.title = ''; return; }
    if (lineageOn && lineage) {
      engineLabel.textContent = 'Lineage · layered'; engineLabel.dataset.engine = 'layered';
      engineLabel.title = 'Only the cards the lit stack walks, laid out left to right with the layered layout. Lineage (V) returns to the session.';
      return;
    }
    const sized = realms.filter(item => item.reason?.code !== 'one_card'), triskel = sized.filter(item => item.engine === 'triskel').length;
    const waiting = sized.filter(item => item.reason?.code === 'pending').length, failure = sessionLayout.engine.failure;
    // Triskel's elapsed seconds beside the label say it is still running;
    // the hover counts the realms it has left, so the selection keeps its room.
    engineLabel.textContent = triskel ? `Triskel layout${triskel < sized.length ? ` · ${triskel.toLocaleString()} of ${countText(sized.length, 'realm')}` : ''}` : failure ? 'Layered layout · Triskel unavailable' : 'Layered layout';
    engineLabel.dataset.engine = triskel ? 'triskel' : 'layered';
    engineLabel.title = [waiting ? `${waiting.toLocaleString()} ${waiting === 1 ? 'realm' : 'realms'} waiting for Triskel.` : '', triskel || waiting ? `Triskel ${sessionLayout.engine.revision ? sessionLayout.engine.revision.slice(0, 7) : ''} lays out each realm of up to ${graphLayoutClient.AUTOMATIC.graphNodes.toLocaleString()} cards in the background, and larger ones when asked; a realm it would draw far wider than the stacked layered layout keeps that one.`.replace('  ', ' ') : 'Laid out in the app with the layered layout.',
      // Realms of one origin are told apart by their realm, the detail's first part.
      ...realms.filter(item => flowGraphLayoutReason(item.reason)).map(item => {
        const label = model?.contexts[item.key]?.label;
        return `${[label?.title ?? 'Realm', label?.detail?.split(' · ')[0]].filter(Boolean).join(', ')}: layered, ${flowGraphLayoutReason(item.reason)}.`;
      }), failure ?? ''].filter(Boolean).join('\n');
  }

  // The Fit button hands out `fit` while the view is being made, before the
  // parts below exist, so it stays here; it runs only when pressed.
  function fit() {
    if (!layout || cssW <= 1) return;
    view = fitted(1.2); requestDraw();
  }

  // The rest of the view is in parts, each a function of `panel`, made in
  // this order: createFlowGraphViewport (flow_graph_viewport.js),
  // createFlowGraphDrawing (flow_graph_draw.js), createFlowGraphSelection
  // (flow_graph_select.js), createFlowGraphDetails (flow_graph_details.js)
  // and createFlowGraphInput (flow_graph_input.js). `panel` reads, and where
  // a part assigns one writes, this closure's variables, and holds the
  // constants and functions the parts call. Each part adds the functions
  // that later parts call. They are all made before the view is returned, so
  // nothing runs before every part exists.
  const panel = {
    get tokens() { return tokens; },
    get measure() { return measure; },
    get model() { return model; },
    get display() { return display; },
    get cards() { return cards; }, set cards(value) { cards = value; },
    get layout() { return layout; }, set layout(value) { layout = value; },
    get sessionLayout() { return sessionLayout; },
    get lineage() { return lineage; }, set lineage(value) { lineage = value; },
    get lineageOn() { return lineageOn; }, set lineageOn(value) { lineageOn = value; },
    get expanded() { return expanded; },
    get selected() { return selected; }, set selected(value) { selected = value; },
    get selectedRow() { return selectedRow; }, set selectedRow(value) { selectedRow = value; },
    get highlight() { return highlight; }, set highlight(value) { highlight = value; },
    get highlightLabel() { return highlightLabel; }, set highlightLabel(value) { highlightLabel = value; },
    get matches() { return matches; }, set matches(value) { matches = value; },
    get matchSet() { return matchSet; }, set matchSet(value) { matchSet = value; },
    get matchIndex() { return matchIndex; }, set matchIndex(value) { matchIndex = value; },
    get requestKey() { return requestKey; }, set requestKey(value) { requestKey = value; },
    get requestUnrecorded() { return requestUnrecorded; }, set requestUnrecorded(value) { requestUnrecorded = value; },
    get visible() { return visible; },
    get mark() { return mark; }, set mark(value) { mark = value; },
    get markTarget() { return markTarget; }, set markTarget(value) { markTarget = value; },
    get reported() { return reported; }, set reported(value) { reported = value; },
    get keyIndex() { return keyIndex; }, set keyIndex(value) { keyIndex = value; },
    get labelSides() { return labelSides; }, set labelSides(value) { labelSides = value; },
    get cause() { return cause; },
    get intent() { return intent; },
    get jobs() { return jobs; }, set jobs(value) { jobs = value; },
    get shownFold() { return shownFold; },
    get lineageJob() { return lineageJob; }, set lineageJob(value) { lineageJob = value; },
    get findJob() { return findJob; }, set findJob(value) { findJob = value; },
    get layingOut() { return layingOut; },
    get highlightFromRequest() { return highlightFromRequest; }, set highlightFromRequest(value) { highlightFromRequest = value; },
    get detailsOpen() { return detailsOpen; },
    get minimapPref() { return minimapPref; }, set minimapPref(value) { minimapPref = value; },
    get stacksPending() { return stacksPending; }, set stacksPending(value) { stacksPending = value; },
    get lineageFor() { return lineageFor; }, set lineageFor(value) { lineageFor = value; },
    get stackToken() { return stackToken; }, set stackToken(value) { stackToken = value; },
    get hover() { return hover; }, set hover(value) { hover = value; },
    get edgeBounds() { return edgeBounds; }, set edgeBounds(value) { edgeBounds = value; },
    get edgeFlat() { return edgeFlat; }, set edgeFlat(value) { edgeFlat = value; },
    get overview() { return overview; }, set overview(value) { overview = value; },
    get view() { return view; }, set view(value) { view = value; },
    get cssW() { return cssW; },
    get cssH() { return cssH; },
    get dpr() { return dpr; },
    get frame() { return frame; }, set frame(value) { frame = value; },
    get needsStart() { return needsStart; }, set needsStart(value) { needsStart = value; },
    get miniKey() { return miniKey; }, set miniKey(value) { miniKey = value; },
    get miniBase() { return miniBase; }, set miniBase(value) { miniBase = value; },
    get miniHighlightKey() { return miniHighlightKey; }, set miniHighlightKey(value) { miniHighlightKey = value; },
    get miniLit() { return miniLit; }, set miniLit(value) { miniLit = value; },
    get miniFit() { return miniFit; }, set miniFit(value) { miniFit = value; },
    host, open, onSelect, onFollow, hostKeys, make, button, canvas, heading, tools, filter, matchLabel, find, zoomLabel, lineageButton, minimap,
    tooltip, menu, inspector, status, setSelectionText, requestAgain, setKey, nameHost, ctx, miniCtx, setPillFont, clearLetterSpacing, pipeline, as,
    expect, pages, stackAnswers, history, noHover, ROUTE, requestDraw, drawerWidth, flash, setDetails, load, rebuild, renderEngine, fit
  };
  const viewport = createFlowGraphViewport(panel);
  Object.assign(panel, viewport);
  const {fitted, freeArea, start, zoomAt, ensureVisible} = viewport;
  const drawing = createFlowGraphDrawing(panel);
  Object.assign(panel, drawing);
  const {nodeBox, screenOf, onScreen, keepOnScreen, middleCard, invalidateGeometry, draw, card, releaseDrawing} = drawing;
  const selection = createFlowGraphSelection(panel);
  Object.assign(panel, selection);
  const {renderSelection, selectCard, setLineage, renderLineageButton, requestLineage, landLineage, cardKey, currentInfo, notify, modelIndexOfKey,
    indexOfKey, selectKey, findMark, showRequest, hostLightRequest, setMark, lightRequest, applyFilter, landFind, stepMatch} = selection;
  const details = createFlowGraphDetails(panel);
  Object.assign(panel, details);
  const {renderInspector, hideTooltip, closeMenu} = details;
  createFlowGraphInput(panel);

  return {
    /** Shows the view for one session; loads it the first time or when the
     * session changes. `unrecorded` names a chosen request that no renderer
     * recorded, so it has no stack to read. */
    show({session: next, request = null, unrecorded = '', stacks = null}) {
      const wasVisible = visible;
      visible = true; host.hidden = false;
      // Tokens change only with the theme, which the observers above follow.
      if (!tokensRead) readTokens();
      const changed = String(next ?? '') !== String(session ?? ''), first = session === null;
      session = next ?? null;
      if (changed) {
        // What was read for the last session is not this one's.
        pipeline.send({op: 'abort'});
        triskelAll = false; stopTriskelWait();
        loadJob = foldJob = shownFold = ++jobs; incoming = null; packedFold = null; reading = false; requested = null; layingOut = false; foldedDuringLoad = false;
        model = null; display = null; cards = null; layout = null; sessionLayout = null; lineage = null; lineageOn = false; lineageFor = null; overview = null;
        selected = -1; selectedRow = -1; highlight = null; highlightFromRequest = false; keyIndex = null; markTarget = null;
        stackAnswers.clear(); stackToken += 1; stacksPending = false; pages.clear(); history.length = 0;
        host.toggleAttribute('data-lineage', false); renderLineageButton(); setBanner(null); refresh.disabled = false;
        // The previous session's function is no longer selected: F2 must not
        // rename it.
        globalThis.RebWasmFunctionNames?.unmark(host);
        status_ = 'idle';
        // A key asked for before the first session waits for it; what was
        // asked for in another session does not carry over, and this
        // session's request is lit afresh.
        if (!first) intent = null;
        shownRequest = ''; requestKey = null; requestUnrecorded = false;
        as('host', notify);
      }
      // Evidence polls re-render Flow; only a newly chosen request moves
      // the highlight, so a card the researcher picked stays lit.
      const requestText = request ? `${request.process}:${request.request}` : unrecorded ? `unrecorded ${unrecorded}` : '';
      const newRequest = requestText !== shownRequest;
      shownRequest = requestText;
      // A poll names the same request in a new object; the one whose stack is
      // being read stays, or its answer would be dropped as another request's.
      if (newRequest) requestKey = request;
      // The stage's size is the ResizeObserver's, except as the view appears.
      if (!wasVisible) resize();
      // Polls call show() often. An empty or failed graph asks again only
      // when the view reopens or the host has seen more stacks (Refresh and
      // Retry ask at once), and a read already running is left to finish.
      hostStacks = stacks;
      const settled = status_ === 'empty' || status_ === 'error';
      const more = stacks !== null && loadedStacks !== null && stacks > loadedStacks;
      if (settled && (!wasVisible || more)) load(true);
      else if (!model && !settled) load();
      if (newRequest) as('host', () => showRequest(request, Boolean(unrecorded)));
    },
    /** Hides the view. A read or layout in flight runs on in the pipeline
     * and lands while hidden, so showing the view again draws at once. */
    hide() {
      visible = false; host.hidden = true;
      hideTooltip(); closeMenu(false);
      releaseDrawing();
    },
    focus() { canvas.focus({preventScroll: true}); },
    // The setters act for the host: a change they make is never a pick. By
    // default they are silent, and their return value is the answer.
    /** Selects (and by default centres) the card that holds `key`, a
     * flowGraphNodeKey(); returns its info, or null when it is not in the
     * graph or the graph is not drawn yet. */
    select: (key, {reveal = true, silent = true} = {}) => as(silent ? 'silent' : 'host', () => selectKey(key, reveal)),
    /** Lights the stack of a renderer request {process, request}; resolves
     * to the info of the card that made it, or null. */
    highlightRequest: (request, {reveal = true, silent = true} = {}) => as(silent ? 'silent' : 'host', () => hostLightRequest(request, reveal)),
    /** Marks the Wasm card (and row) a timeline sample points to, apart from
     * the selection; null clears it. Says whether a card took the mark. */
    setMark: next => as('silent', () => setMark(next)),
    /** The selection as onSelect last described it, or null. */
    selection: currentInfo,
    /** Re-measures the stage after the host resized it. */
    resize: () => resize()
  };
}
