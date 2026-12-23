/* A list of any number of rows of one height, of which only those near the view
 * are read and in the document: the messages of a WebSocket (traffic_messages.js).
 * It scrolls on compressed once it is taller than an engine can lay out. */

const TRAFFIC_MESSAGE_ROW = 24;
const TRAFFIC_MESSAGE_BLOCK = 500;
// WebKit and Blink lay out in 1/64 px steps of a 32-bit integer, so nothing can
// be taller than about 33.5 million px. A taller list is drawn inside this.
const TRAFFIC_MESSAGE_EXTENT = 30000000;

// `read(from, count, signal)` resolves to the items of positions `from` on, one
// per position; `fill(row, item, index)` writes one; `onSelect(item, index)`
// hears the row the reader chose. `keyOf(item)` is what stays when positions change.
function createTrafficMessageList({label, read, fill, keyOf, onSelect, onError = () => {}, extent = TRAFFIC_MESSAGE_EXTENT}) {
  const box = trafficNode('div', 'traffic-message-rows');
  const canvas = trafficNode('div', 'traffic-message-canvas'), holder = trafficNode('div', 'traffic-message-holder');
  box.setAttribute('role', 'listbox');
  box.setAttribute('aria-label', label);
  box.tabIndex = 0;
  holder.setAttribute('role', 'presentation');
  canvas.setAttribute('role', 'presentation');
  canvas.append(holder);
  box.append(canvas);
  const id = `traffic-message-${Math.random().toString(36).slice(2, 8)}`;

  let total = 0, generation = 0, blocks = new Map(), rows = new Map();
  // position is the list offset at the top of the view. While the list fits it
  // is the scroll offset; compressed, a wheel or key moves it by exactly its own
  // distance and a scrollbar drag maps proportionally, and `placed` is the
  // scroll offset it was last given.
  let position = 0, placed = 0, settle = 0, frame = 0;
  let selectedIndex = -1, selectedKey = null, wanted = -1;
  let height = 0; // Of the view when the list was last drawn.

  const view = () => box.clientHeight || 400;
  const full = () => total * TRAFFIC_MESSAGE_ROW;
  const compressed = () => full() > extent;
  const farthest = () => Math.max(0, full() - view());
  const scale = () => compressed() ? farthest() / Math.max(1, extent - view()) : 1;
  const itemAt = index => blocks.get(Math.floor(index / TRAFFIC_MESSAGE_BLOCK))?.items?.[index % TRAFFIC_MESSAGE_BLOCK];
  const atEnd = () => position >= farthest() - 1;

  // Reads the blocks under the view and drops those farthest from it.
  function want(first, last) {
    const needed = new Set();
    for (let block = Math.floor(first / TRAFFIC_MESSAGE_BLOCK); block <= Math.floor(Math.max(first, last - 1) / TRAFFIC_MESSAGE_BLOCK); block += 1) needed.add(block);
    for (const [block, entry] of blocks) {
      // A read the reader scrolled past is not waited for.
      if (entry.status === 'reading' && !needed.has(block)) { entry.controller.abort(); if (entry.items) entry.status = 'stale'; else blocks.delete(block); }
    }
    for (const block of needed) {
      const entry = blocks.get(block);
      if (entry && ['ready', 'reading', 'failed'].includes(entry.status)) continue;
      void load(block, entry?.items);
    }
    const middle = (first + last) / 2 / TRAFFIC_MESSAGE_BLOCK;
    const spare = [...blocks.keys()].filter(block => !needed.has(block)).sort((a, b) => Math.abs(b - middle) - Math.abs(a - middle));
    while (blocks.size > 12 && spare.length) blocks.delete(spare.shift());
  }

  async function load(block, items) {
    const entry = {status: 'reading', items, controller: new AbortController()}, at = generation;
    blocks.set(block, entry);
    const from = block * TRAFFIC_MESSAGE_BLOCK;
    try {
      const found = await read(from, Math.min(TRAFFIC_MESSAGE_BLOCK, total - from), entry.controller.signal);
      if (blocks.get(block) !== entry || at !== generation) return;
      Object.assign(entry, {status: 'ready', items: found});
      if (selectedKey !== null && selectedIndex < 0) {
        const place = found.findIndex(item => item && keyOf(item) === selectedKey);
        if (place >= 0) selectedIndex = from + place;
      }
      if (wanted >= from && wanted < from + found.length && found[wanted - from]) choose(wanted);
    } catch (error) {
      if (entry.controller.signal.aborted || blocks.get(block) !== entry) return;
      entry.status = 'failed';
      onError(error);
    }
    draw();
  }

  function row(index) {
    let node = rows.get(index);
    if (!node) {
      node = trafficNode('div', 'traffic-message-row');
      node.setAttribute('role', 'option');
      node.id = `${id}-${index}`;
      node.dataset.index = String(index);
      rows.set(index, node);
    }
    const item = itemAt(index);
    if (node.item !== item || !node.childNodes.length) {
      node.item = item;
      node.replaceChildren();
      node.removeAttribute('title');
      node.removeAttribute('aria-label');
      if (item) fill(node, item, index); else node.append(trafficNode('span', 'traffic-message-loading', blocks.get(Math.floor(index / TRAFFIC_MESSAGE_BLOCK))?.status === 'failed' ? 'Not read' : 'Loading…'));
    }
    node.setAttribute('aria-selected', String(index === selectedIndex));
    node.setAttribute('aria-posinset', String(index + 1));
    node.setAttribute('aria-setsize', String(total));
    node.classList.toggle('is-striped', index % 2 === 1);
    return node;
  }

  function draw() {
    cancelAnimationFrame(frame);
    frame = 0;
    height = box.clientHeight;
    canvas.style.height = `${Math.min(full(), extent)}px`;
    const first = Math.max(0, Math.floor(position / TRAFFIC_MESSAGE_ROW) - 8);
    const last = Math.min(total, Math.ceil((position + view()) / TRAFFIC_MESSAGE_ROW) + 8);
    if (last > first) want(first, last);
    for (const [index, node] of rows) if (index < first || index >= last) { node.remove(); rows.delete(index); }
    holder.style.transform = `translateY(${placed + first * TRAFFIC_MESSAGE_ROW - position}px)`;
    // A row that stays is never moved: WebKit drops a click whose pressed row was.
    let before = holder.firstChild;
    for (let index = first; index < last; index += 1) {
      const node = row(index);
      if (node === before) before = before.nextSibling; else holder.insertBefore(node, before);
    }
    if (selectedIndex >= first && selectedIndex < last) box.setAttribute('aria-activedescendant', `${id}-${selectedIndex}`);
    else box.removeAttribute('aria-activedescendant');
  }

  function place(next) {
    position = Math.max(0, Math.min(next, farthest()));
    canvas.style.height = `${Math.min(full(), extent)}px`;
    const top = position / scale();
    if (Math.abs(box.scrollTop - top) >= 1) box.scrollTop = top;
    placed = box.scrollTop || 0;
    if (!compressed()) position = placed;
  }

  box.addEventListener('scroll', () => {
    const top = box.scrollTop, moved = top - placed;
    if (!moved) return;
    if (!compressed()) position = top;
    else {
      position = Math.max(0, Math.min(farthest(), Math.abs(moved) <= view() ? position + moved : top * scale()));
      // The scrollbar takes up the exact place once the scroll has settled.
      clearTimeout(settle);
      settle = setTimeout(() => { place(position); draw(); }, 160);
    }
    placed = top;
    frame ||= requestAnimationFrame(draw);
  }, {passive: true});

  function choose(index) {
    const item = itemAt(index);
    if (!item) { wanted = index; return; }
    wanted = -1;
    selectedIndex = index;
    selectedKey = keyOf(item);
    onSelect(item, index);
    // The message it opens under the list takes the room of the last rows.
    reveal(index);
  }

  function reveal(index) {
    const top = index * TRAFFIC_MESSAGE_ROW;
    if (top < position) place(top);
    else if (top + TRAFFIC_MESSAGE_ROW > position + view()) place(top + TRAFFIC_MESSAGE_ROW - view());
  }

  function select(index) {
    if (!total) return;
    index = Math.max(0, Math.min(total - 1, index));
    reveal(index);
    choose(index);
    draw();
  }

  box.addEventListener('keydown', event => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const page = Math.max(1, Math.floor(view() / TRAFFIC_MESSAGE_ROW) - 1);
    const from = wanted >= 0 ? wanted : selectedIndex >= 0 ? selectedIndex : Math.floor(position / TRAFFIC_MESSAGE_ROW) - 1;
    const next = {ArrowDown: from + 1, ArrowUp: from - 1, PageDown: from + page, PageUp: from - page, Home: 0, End: total - 1}[event.key];
    if (next === undefined) return;
    event.preventDefault();
    select(next);
  });
  box.addEventListener('click', event => {
    const node = event.target.closest?.('[data-index]');
    if (node && box.contains(node)) select(Number(node.dataset.index));
  });
  // A chosen row that was in view stays in it when the view gets lower.
  const observer = typeof ResizeObserver === 'function' ? new ResizeObserver(() => {
    if (!box.clientHeight) return;
    const top = selectedIndex * TRAFFIC_MESSAGE_ROW;
    const seen = selectedIndex >= 0 && top + TRAFFIC_MESSAGE_ROW > position && top < position + height;
    place(position);
    if (seen) reveal(selectedIndex);
    draw();
  }) : null;
  observer?.observe(box);

  return {box, select, selected: () => selectedIndex,
    // A list that changed as a whole: another connection or another filter.
    reset(count, {key = null} = {}) {
      generation += 1;
      for (const entry of blocks.values()) entry.controller?.abort();
      for (const node of rows.values()) node.remove();
      blocks = new Map();
      rows = new Map();
      total = count;
      selectedIndex = wanted = -1;
      selectedKey = key;
      place(0);
      draw();
    },
    // Rows were added at the end, or some of those held may read differently now.
    grow(count, {again = false} = {}) {
      const follow = total > 0 && atEnd() && farthest() > 0;
      const last = Math.floor(Math.max(0, total - 1) / TRAFFIC_MESSAGE_BLOCK);
      total = count;
      for (const [block, entry] of blocks) if (entry.status === 'failed' || again || block >= last) { entry.controller?.abort(); entry.status = 'stale'; }
      place(follow ? farthest() : position);
      draw();
    },
    // The keyed row is chosen as soon as it is drawn; none is without a key.
    keep(key) { selectedKey = key; selectedIndex = -1; draw(); },
    draw,
    dispose() {
      observer?.disconnect();
      clearTimeout(settle);
      cancelAnimationFrame(frame);
      for (const entry of blocks.values()) entry.controller?.abort();
    }};
}
