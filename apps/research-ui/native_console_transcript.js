// The native Console's transcript, a part of the Console (native_console.js
// makes it with createNativeConsoleTranscript where its block stood): the
// windowed list of every entry, its scroll extent, compressed past what
// WebKit can lay out, following the end, and the keys that put it at either
// edge. `ctx` is the Console's shared state (see native_console.js). This
// file loads before native_console.js, which makes the part as it loads.

// Every entry stays, whole, until Clear, and only the entries around the
// viewport are in the document: a page that logs for hours would otherwise
// grow the DOM until layout, scrolling and search stall. An entry built from
// a record (a page message, a document-start record, a boundary) is rebuilt
// when it scrolls back in. One that holds live state, a command or a result
// with expandable values, keeps its node while it is detached.
function createNativeConsoleTranscript(ctx) {
  const {root, controls, updateOutputState, atBottom} = ctx;
  // WebKit lays out in 1/64 px steps of a 32-bit integer, so no element can be
  // taller than about 33.5 million px. A transcript taller than this is drawn
  // compressed into it rather than past it, where its newest rows would be
  // out of reach.
  const transcriptExtent = 1 << 24;
  const entries = [];
  let owners = new WeakMap();
  // shown is the filtered order. tops[i] is where shown[i] starts and
  // tops[shown.length] is the transcript's height; an entry that was never
  // rendered counts as the median rendered height until it is, so one very
  // tall entry does not stretch every other.
  let shown = [], tops = [0], stale = false, from = 0, to = 0, follow = true, scheduled = false;
  const heights = new Map();
  let measured = 0, typical = 24, typicalStale = false;
  // position is the transcript offset at the top of the viewport. While the
  // transcript fits, it is the scroll offset. Once it is compressed, a
  // wheel, key or touch scroll moves it by exactly its own distance and a
  // scrollbar drag maps proportionally onto the whole transcript; shift is
  // the scroll offset it was last placed at.
  let position = 0, shift = 0, compressed = false, jump = null;
  // A scroll the layout did not make is the reader's. While one goes on,
  // the layout never moves the scroll offset, since that would stop a
  // keyboard scroll animation or momentum part way, and keeps the extent
  // it laid out, laid, so the scroll keeps the destination it was aimed
  // at: a row measured on the way moves the space around the drawn rows
  // instead, and the scroll offset and extent take that up once the scroll
  // settles. placed is the offset the layout last left; pull asks to
  // follow the end because entries arrived or Latest was chosen.
  let placed = 0, laid = 0, scrolling = false, pull = false;
  // held is the edge Home or End last put the transcript at, -1 for the
  // start and 1 for the end, while it holds it there, and 0 otherwise.
  let held = 0, heldSince = 0;
  // Drawn beyond each edge of the viewport, so a scroll step rarely reaches
  // an edge that is not drawn yet.
  const overscan = 800;
  function count(height, step) {
    const key = Math.round(height), next = (heights.get(key) || 0) + step;
    if (next) heights.set(key, next); else heights.delete(key);
    measured += step; typicalStale = true;
  }
  function estimate() {
    if (typicalStale) {
      typicalStale = false; typical = 24;
      let seen = 0;
      for (const key of [...heights.keys()].sort((a, b) => a - b)) { seen += heights.get(key); if (seen * 2 > measured) { typical = key; break; } }
    }
    return typical;
  }
  // A disclosure, a loaded property page or a narrower panel changes a
  // rendered row's height after it was measured.
  const resized = new ResizeObserver(changes => {
    if (changes.some(change => { const entry = owners.get(change.target); return entry?.node === change.target && entry.height !== change.target.getBoundingClientRect().height; })) schedule();
  });
  const text = entry => entry.build ? entry.text : entry.node.textContent + (entry.command ?? '');
  const level = entry => entry.build ? entry.level : entry.node.dataset.level;
  function matches(entry) {
    const query = controls.filter.value.toLocaleLowerCase(), wanted = controls.level.value;
    return (!query || text(entry).toLocaleLowerCase().includes(query)) && (wanted === 'all' || level(entry) === wanted);
  }
  function node(entry) {
    if (!entry.node) { entry.node = entry.build(); owners.set(entry.node, entry); }
    resized.observe(entry.node);
    return entry.node;
  }
  function offsets() {
    if (!stale) return;
    const size = estimate();
    tops = new Array(shown.length + 1); tops[0] = 0;
    for (let index = 0; index < shown.length; ++index) tops[index + 1] = tops[index] + (shown[index].height ?? size);
    stale = false;
  }
  // The shown entry at transcript offset y.
  function at(y) {
    let low = 0, high = shown.length - 1;
    while (low < high) { const middle = (low + high + 1) >> 1; if (tops[middle] <= y) low = middle; else high = middle - 1; }
    return Math.max(0, low);
  }
  function detach(start, end) {
    for (let index = start; index < end; ++index) {
      const entry = shown[index], row = entry.node;
      if (!row) continue;
      // Focus would fall to the document with the row; keep it in the transcript.
      if (row.contains(document.activeElement)) controls.scroll.focus({preventScroll: true});
      resized.unobserve?.(row); row.remove();
      // A record row is rebuilt when it returns, unless a disclosure in it is open.
      if (entry.build && !row.querySelector('details[open]')) entry.node = null;
    }
  }
  // Keeps shown[start, end) in the document, moving only the rows that
  // enter or leave it.
  function render(start, end) {
    if (end <= from || start >= to) { detach(from, to); from = to = start; }
    else {
      if (start > from) { detach(from, start); from = start; }
      if (end < to) { detach(end, to); to = end; }
    }
    if (start < from) { const head = []; for (let index = start; index < from; ++index) head.push(node(shown[index])); controls.output.prepend(...head); from = start; }
    if (end > to) { const tail = []; for (let index = to; index < end; ++index) tail.push(node(shown[index])); controls.output.append(...tail); to = end; }
  }
  function measure() {
    let changed = false;
    for (let index = from; index < to; ++index) {
      const entry = shown[index], height = entry.node.getBoundingClientRect().height;
      if (height === entry.height) continue;
      if (entry.height != null) count(entry.height, -1);
      count(height, 1); entry.height = height; changed = true;
    }
    if (changed) stale = true;
    return changed;
  }
  // Draws the rows around position until their measured heights settle.
  // Anchored, the first visible entry stays where the reader sees it while
  // the entries above it are measured. With below, the bottom of the
  // viewport stays that far above the end of the transcript instead.
  function fill(viewport, below, anchored) {
    for (let pass = 0; pass < 8; ++pass) {
      if (below != null) position = tops[shown.length] - viewport - below;
      position = Math.max(0, Math.min(position, tops[shown.length] - viewport));
      const anchor = at(position), offset = tops[anchor] - position;
      render(shown.length ? at(position - overscan) : 0, shown.length ? Math.min(shown.length, at(position + viewport + overscan) + 1) : 0);
      const changed = measure();
      offsets();
      if (changed && shown.length && anchored) position = tops[anchor] - offset;
      if (!changed) break;
    }
    position = Math.max(0, Math.min(position, tops[shown.length] - viewport));
  }
  function layout() {
    scheduled = false;
    const viewport = controls.scroll.clientHeight;
    // A hidden panel measures nothing; it is laid out when it is shown.
    if (root.hidden || !viewport) return;
    const base = controls.output.getBoundingClientRect().top - controls.scroll.getBoundingClientRect().top + controls.scroll.scrollTop;
    const scrolled = controls.scroll.scrollTop - base, jumped = jump != null;
    offsets();
    const squeezed = tops[shown.length] > transcriptExtent, moved = scrolled - shift;
    // Across a change between fitting and compressed, the position stays
    // and the scroll offset moves to it, as it does for a jump.
    const forced = jumped || squeezed !== compressed, writable = forced || !scrolling, end = follow && pull && writable;
    // Where the reader is: the scroll offset moves the position by exactly
    // its own distance, except that a long move of a compressed
    // transcript, a scrollbar drag, maps onto the whole of it.
    if (jumped) position = jump;
    else if (squeezed === compressed) {
      position = squeezed && Math.abs(moved) > 2 * viewport
        ? scrolled / (transcriptExtent - viewport) * (tops[shown.length] - viewport) : position + moved;
    }
    jump = null;
    fill(viewport, end ? 0 : null, true);
    let height = tops[shown.length], drawn = tops[to] - tops[from];
    compressed = height > transcriptExtent;
    let extent = compressed ? transcriptExtent : writable ? height : laid;
    const range = extent - viewport, last = height - viewport;
    // The drawn rows sit wherever the reader is scrolled, so any measured
    // difference above them moves the space before them, not the reader.
    let target = scrolled, before = target - (position - tops[from]);
    const placeable = before >= 0 && before + drawn <= extent;
    if (compressed) {
      // Unless that would put them past either end of the extent, or the
      // scroll offset is at an end the reader has not reached: then the
      // scroll offset moves to where the position maps.
      if (forced || end || !placeable || target <= 0 && position > 0 || target >= range && position < last) {
        target = position / last * range; before = target - (position - tops[from]);
      }
    } else if (writable) { target = position; before = tops[from]; }
    else if (!placeable) {
      // A reader scrolling to either end of the extent reaches that end of
      // the transcript, and whatever was measured on the way moves the rows.
      if (before < 0) { position = scrolled; fill(viewport, null, false); }
      else fill(viewport, extent - scrolled - viewport, false);
      height = tops[shown.length]; drawn = tops[to] - tops[from]; before = scrolled - (position - tops[from]);
      // Rows that no longer fit the extent at all are laid out at their height.
      if (before < 0 || before + drawn > extent) {
        position = scrolled; fill(viewport, null, false);
        extent = height = tops[shown.length]; drawn = tops[to] - tops[from]; before = tops[from]; target = position;
      }
    }
    controls.output.style.paddingTop = `${before}px`;
    controls.output.style.paddingBottom = `${extent - before - drawn}px`;
    // Scroll offsets are whole pixels, so a fractional end would leave the
    // newest row a pixel short; the browser clamps this one to the true end.
    if (end) controls.scroll.scrollTop = controls.scroll.scrollHeight;
    else if (Math.abs(scrolled - target) >= 1) controls.scroll.scrollTop = base + target;
    if (writable) pull = false;
    placed = controls.scroll.scrollTop; shift = placed - base; laid = extent;
    updateOutputState();
  }
  function schedule() {
    if (scheduled) return;
    scheduled = true; Promise.resolve().then(layout);
  }
  // A new filter is a new transcript, laid out at its own extent.
  function refilter() {
    detach(from, to); from = to = 0;
    shown = entries.filter(matches); stale = true; scrolling = false; held = 0; schedule();
  }
  // Only the reader's own scrolls start or stop following the end. One the
  // layout made can arrive after more entries did, when it no longer looks
  // like the end, so it leaves following as it was.
  // A reader's scroll is over once it has stood still: three frames after
  // a scrollend, or 300 ms where none comes. A scrollend alone does not say
  // so, since WebKit fires one after each step of its keyboard scroll, one
  // for an animation that a newer scroll cancels, such as a PageDown that
  // PageUp interrupts, and one for the layout's own write, after the newer
  // scroll has begun. Frames count the stillness,
  // not a timer: a frame dispatches the scrolls that arrived before it runs
  // its callbacks, so a page that was busy never settles under a scroll
  // that is still moving.
  // A scroll down that ends within reach of the end lands on it, since rows
  // measured on the way can grow the transcript past where it was aimed.
  // A scroll up is never pulled back.
  let descending = false, ended = false, still = 0, since = 0, watching = false;
  function watch() {
    if (watching) return;
    watching = true;
    requestAnimationFrame(function frame(now) {
      if (!scrolling) { watching = false; return; }
      if (!still++) since = now;
      if (ended ? still < 3 : now - since < 300) { requestAnimationFrame(frame); return; }
      watching = scrolling = false;
      if (follow && descending) pull = true;
      layout();
    });
  }
  // Choosing Latest ends any scroll the reader was making.
  function latest() { follow = pull = true; ctx.unread = 0; scrolling = false; held = 0; layout(); updateOutputState(); }
  // Home, End, Command-Up and Command-Down put the transcript at that edge
  // in one write, as a jump does, and end any scroll still under way; End
  // follows new entries again, as Latest does. A write does not stop
  // WebKit's keyboard scroll at once: it takes one more step on its own
  // path. So the edge is held: a scroll that no key, wheel, pointer or
  // touch on the transcript began goes back to it, until the reader does
  // one of those or the edge has held for 300 ms. A scroll animated to the
  // edge would not reliably arrive: WebKit before bug 330293 aims Home and
  // End by a distance from a position an animation may have left, it can
  // drop a smooth scroll asked for while its keyboard scroll still moves,
  // and as it fires scrollend after each step, the layout settles a smooth
  // scroll that pauses for three frames and its write stops it short.
  function toEdge(toward) {
    const holding = held;
    if (toward > 0) latest(); else { follow = scrolling = false; jump = 0; layout(); updateOutputState(); }
    if (!holding) requestAnimationFrame(function hold(now) {
      if (!held) return;
      heldSince ||= now;
      if (now - heldSince < 300) requestAnimationFrame(hold); else held = 0;
    });
    held = toward; heldSince = 0;
  }
  function edge(event) {
    if (event.altKey || event.ctrlKey || event.shiftKey) return 0;
    if (event.metaKey) return event.key === 'ArrowUp' ? -1 : event.key === 'ArrowDown' ? 1 : 0;
    return event.key === 'Home' ? -1 : event.key === 'End' ? 1 : 0;
  }
  controls.scroll.addEventListener('keydown', event => {
    held = 0;
    const toward = edge(event);
    if (!toward || event.defaultPrevented || event.target.closest('input, textarea, select, [contenteditable]')) return;
    event.preventDefault(); toEdge(toward);
  });
  for (const type of ['wheel', 'pointerdown', 'touchstart']) controls.scroll.addEventListener(type, () => { held = 0; }, {passive: true});
  controls.scroll.addEventListener('scroll', () => {
    if (held && controls.scroll.scrollTop !== placed) { toEdge(held); return; }
    if (controls.scroll.scrollTop !== placed) {
      follow = atBottom(); if (follow) ctx.unread = 0;
      descending = controls.scroll.scrollTop > placed; scrolling = true; ended = false; still = 0;
      watch();
    }
    layout(); updateOutputState();
  });
  controls.scroll.addEventListener('scrollend', () => { if (scrolling) ended = true; });
  new ResizeObserver(schedule).observe(controls.scroll);
  return {
    size: () => entries.length,
    visible: () => shown.length,
    layout, schedule, refilter,
    // A record entry is {build, text, level}; a live one is {node, command}.
    add(entry) {
      entries.push(entry);
      if (entry.node) owners.set(entry.node, entry);
      if (matches(entry)) { shown.push(entry); if (!stale) tops.push(tops[tops.length - 1] + estimate()); }
      if (!follow) ++ctx.unread;
      pull = true;
      schedule();
      return entry.node;
    },
    // A live row changed: it may now be taller, or start or stop matching.
    changed(row) {
      const entry = row && owners.get(row);
      if (!entry) return;
      if ((controls.filter.value || controls.level.value !== 'all') && shown.includes(entry) !== matches(entry)) refilter();
      else schedule();
    },
    clear() {
      detach(from, to); from = to = 0;
      entries.length = 0; owners = new WeakMap(); shown = []; tops = [0]; stale = false; heights.clear(); measured = 0; typical = 24; typicalStale = false;
      follow = true; ctx.unread = 0; position = shift = laid = 0; compressed = false; jump = null;
      pull = scrolling = false; held = 0;
      controls.output.style.paddingTop = controls.output.style.paddingBottom = '0px';
    },
    latest,
    // Whether a live row is one of the transcript's, rendered or not.
    holds: row => owners.has(row),
    // Live rows that match, rendered or not.
    find: predicate => entries.filter(entry => !entry.build && predicate(entry.node)),
    // Scrolls one entry to the middle of the viewport and returns its row.
    reveal(entry) {
      if (!shown.includes(entry)) { controls.filter.value = ''; controls.level.value = 'all'; refilter(); }
      offsets();
      const index = shown.indexOf(entry);
      follow = false; held = 0; jump = tops[index] - (controls.scroll.clientHeight - (entry.height ?? estimate())) / 2;
      layout();
      return entry.node;
    }
  };
}
