/* The debugger sidebar's DOM building blocks, a part of the Sources debugger
 * sidebar (debugger_sidebar.js): nodes and buttons, notes and flags, a
 * replacement that keeps focus between polls, the unread and sequence-gap
 * notes, and the virtual listbox Threads and Observations share. Every
 * captured value is set as text. */

function debuggerNode(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}

function debuggerButton(text, className, onClick) {
  const button = debuggerNode('button', className, text);
  button.type = 'button';
  button.addEventListener('click', onClick);
  return button;
}

/* A fixed-row listbox that mounts only the rows in view. Items are
 * {key, height, header?, ...}; headers are not options. The list keeps focus
 * itself and names the active row with aria-activedescendant, so a row
 * scrolled away never takes focus with it. Its frame shades the edge that
 * has more rows past it. It stops on a whole row, not wherever its CSS cap
 * lands: the row edge nearest the cap, or its end, so no row shows sliced and
 * a list the cap would cut by a few pixels shows whole. A group heading is
 * never its last row. */
function createDebuggerList({id, label, onActive = null, onChoose, render}) {
  const box = debuggerNode('div', 'debugger-list-frame');
  const element = debuggerNode('div', 'debugger-list');
  box.append(element);
  element.id = id;
  element.tabIndex = 0;
  element.setAttribute('role', 'listbox');
  element.setAttribute('aria-label', label);
  const space = debuggerNode('div', 'debugger-list-space');
  element.append(space);
  let items = [], tops = [0], options = [], active = null, selected = null, signature = '', frame = 0, unfit = true;
  const rowId = key => `${id}-row-${String(key).replace(/[^A-Za-z0-9_-]/g, '-')}`;
  const indexOf = key => items.findIndex(item => item.key === key);

  function fit() {
    unfit = false;
    element.style.maxHeight = '';
    const cap = typeof getComputedStyle === 'function' ? Number.parseFloat(getComputedStyle(element).maxHeight) : Number.NaN;
    const total = tops.at(-1);
    if (!Number.isFinite(cap) || total <= cap) return;
    let stop = total;
    items.forEach((item, index) => {
      if (!item.header && Math.abs(tops[index + 1] - cap) < Math.abs(stop - cap)) stop = tops[index + 1];
    });
    element.style.maxHeight = `${stop}px`;
  }
  // The cap follows the window's height.
  const refit = () => { unfit = true; schedule(); };
  if (typeof addEventListener === 'function') addEventListener('resize', refit);

  function paint() {
    frame = 0;
    if (unfit && element.isConnected) fit();
    const height = element.clientHeight || DEBUGGER_SIDEBAR.listHeight;
    const top = element.scrollTop;
    let first = 0;
    while (first < items.length && tops[first + 1] <= top) first += 1;
    let last = first;
    while (last < items.length && tops[last] < top + height) last += 1;
    const start = Math.max(0, first - DEBUGGER_SIDEBAR.overscan), end = Math.min(items.length, last + DEBUGGER_SIDEBAR.overscan);
    const wanted = new Set();
    for (let index = start; index < end; index += 1) wanted.add(index);
    // The active row stays mounted so aria-activedescendant always names a node.
    const activeIndex = active === null ? -1 : indexOf(active);
    if (activeIndex >= 0) wanted.add(activeIndex);
    const rows = [...wanted].sort((left, right) => left - right).map(index => {
      const item = items[index];
      const row = debuggerNode('div', item.header ? 'debugger-list-group' : 'debugger-list-row');
      row.style.top = `${tops[index]}px`;
      row.style.height = `${item.height}px`;
      if (item.header) {
        row.setAttribute('role', 'presentation');
      } else {
        row.id = rowId(item.key);
        row.setAttribute('role', 'option');
        row.setAttribute('aria-selected', String(item.key === selected));
        row.setAttribute('aria-posinset', String(options.indexOf(item) + 1));
        row.setAttribute('aria-setsize', String(options.length));
        row.dataset.key = item.key;
        if (item.key === active) row.dataset.active = 'true';
      }
      render(row, item);
      return row;
    });
    space.replaceChildren(...rows);
    const above = top > 0.5, below = tops.at(-1) - top - height > 0.5;
    box.dataset.more = above && below ? 'both' : above ? 'above' : below ? 'below' : 'none';
    if (active !== null && activeIndex >= 0) element.setAttribute('aria-activedescendant', rowId(active));
    else element.removeAttribute('aria-activedescendant');
  }
  const schedule = () => {
    if (frame) return;
    frame = typeof requestAnimationFrame === 'function' ? requestAnimationFrame(paint) || -1 : -1;
    if (frame === -1) paint();
  };

  function reveal(key) {
    const index = indexOf(key);
    if (index < 0) return;
    const height = element.clientHeight || DEBUGGER_SIDEBAR.listHeight;
    if (tops[index] < element.scrollTop) element.scrollTop = tops[index];
    else if (tops[index + 1] > element.scrollTop + height) element.scrollTop = tops[index + 1] - height;
  }
  function move(next) {
    if (!options.length) return;
    const item = options[Math.max(0, Math.min(options.length - 1, next))];
    active = item.key;
    reveal(item.key);
    paint();
    onActive?.(item);
  }
  element.addEventListener('keydown', event => {
    if (event.altKey || event.metaKey || event.ctrlKey) return;
    const at = options.findIndex(item => item.key === active);
    const page = Math.max(1, Math.floor((element.clientHeight || DEBUGGER_SIDEBAR.listHeight) * items.length / Math.max(1, tops.at(-1))));
    const moves = {ArrowDown: at + 1, ArrowUp: at < 0 ? 0 : at - 1, Home: 0, End: options.length - 1, PageDown: at + page, PageUp: at - page};
    if (Object.hasOwn(moves, event.key)) { event.preventDefault(); move(moves[event.key]); return; }
    if ((event.key === 'Enter' || event.key === ' ') && at >= 0) { event.preventDefault(); onChoose(options[at], event.key); }
  });
  element.addEventListener('click', event => {
    const row = event.target.closest?.('.debugger-list-row');
    // The second click of a double-click is the dblclick's, not a new choice.
    if (!row || event.detail > 1) return;
    const item = options.find(option => option.key === row.dataset.key);
    if (!item) return;
    active = item.key;
    paint();
    element.focus({preventScroll: true});
    onActive?.(item);
    onChoose(item, 'click');
  });
  element.addEventListener('dblclick', event => {
    const row = event.target.closest?.('.debugger-list-row');
    const item = row && options.find(option => option.key === row.dataset.key);
    if (item) onChoose(item, 'dblclick');
  });
  element.addEventListener('scroll', schedule, {passive: true});

  return {
    element,
    box,
    // Same keys in the same order repaint only the selection marks.
    set(next, {selectedKey = selected, anchor = true} = {}) {
      const nextSignature = next.map(item => `${item.key}/${item.version ?? ''}`).join('|');
      const changed = nextSignature !== signature;
      // Rows that arrive above the view do not move it, and with a row
      // selected they do not push the view down either.
      const height = element.clientHeight || DEBUGGER_SIDEBAR.listHeight;
      let kept = null;
      if (changed && anchor && (element.scrollTop > 0 || selectedKey !== null) && items.length) {
        let first = 0;
        while (first < items.length - 1 && tops[first + 1] <= element.scrollTop) first += 1;
        kept = {key: items[first].key, offset: element.scrollTop - tops[first]};
      }
      selected = selectedKey;
      if (changed) {
        items = next;
        signature = nextSignature;
        options = items.filter(item => !item.header);
        tops = [0];
        for (const item of items) tops.push(tops.at(-1) + item.height);
        space.style.height = `${tops.at(-1)}px`;
        unfit = true;
        if (active !== null && indexOf(active) < 0) active = null;
        if (kept) {
          const at = indexOf(kept.key);
          if (at >= 0) element.scrollTop = Math.min(tops[at] + kept.offset, Math.max(0, tops.at(-1) - height));
        }
      }
      if (active === null && selected !== null && indexOf(selected) >= 0) active = selected;
      paint();
    },
    focus() { element.focus({preventScroll: true}); },
    scrollTo(key) { reveal(key); paint(); },
    // The painted row of `key`, or null while it is outside the window.
    row(key) { return [...space.children].find(row => row.dataset.key === key) ?? null; },
    release() {
      if (frame > 0 && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(frame);
      if (typeof removeEventListener === 'function') removeEventListener('resize', refit);
      frame = 0; space.replaceChildren(); items = []; options = []; tops = [0]; signature = ''; active = null;
    }
  };
}

function debuggerNote(text, kind = '') {
  const note = debuggerNode('p', 'debugger-note', text);
  if (kind) note.dataset.kind = kind;
  return note;
}

// A short flag for a state the researcher must see (malformed records, gaps,
// a partial read): its words say what happened, `detail` says the rest in
// the tooltip, and an assistive reader hears both.
function debuggerFlag(text, detail = '', kind = 'warning') {
  const flag = debuggerNode('span', 'debugger-flag', text);
  flag.dataset.kind = kind;
  if (detail) {
    flag.title = detail;
    flag.append(debuggerNode('span', 'debugger-visually-hidden', `. ${detail}`));
  }
  return flag;
}

// Replaces a container's children only when what they say changed, so a
// poll never moves a focused control.
function debuggerReplace(container, nodes) {
  const signature = nodes.map(node => `${node.tagName}:${node.dataset?.kind ?? ''}:${node.textContent}`).join('\n');
  if (container.dataset.signature === signature) return;
  container.dataset.signature = signature;
  container.replaceChildren(...nodes);
}

// Shown in place of a section's content until a document has been read.
function debuggerUnread(view) {
  if (view.document) return null;
  return debuggerNote({loading: 'Reading…', unavailable: 'Not available in this window.',
    disconnected: 'Not read: the backend did not answer.', malformed: 'Not read: the answer was malformed.'}[view.status] ?? 'Reading…',
  view.status === 'loading' ? '' : 'warning');
}

function debuggerGapFlag(view) {
  const gaps = view.hooks.sequenceGaps?.();
  return typeof gaps === 'bigint' && gaps > 0n
    ? debuggerFlag(`${debuggerCount(gaps)} sequence ${gaps === 1n ? 'gap' : 'gaps'}`,
      `${debuggerCount(gaps)} sequence-gap IDs in the retained window: records may be missing, so a missing row is unknown rather than absent.`, 'gap')
    : null;
}
