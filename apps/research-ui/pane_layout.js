// Shared pane geometry is a local UI preference, independent of captured evidence.
function initializePaneLayout() {
  const storageKey = 'origin-trace.layout.v1';
  // The workspace splits come first: they size the panes the others divide.
  // The workspace keeps what every screen lays out in: 246 px above the
  // Console, its height beside the default Console in the smallest window,
  // and 540 px beside a dock, where VM's handler listing still fits.
  const configurations = [
    { id: 'native-console', parent: '#workspace', panes: ['.main', '#native-console-panel'], axis: 'y', minimum: [246, 240], label: 'workspace and console' },
    { id: 'xrefs', parent: '#workspace', panes: ['.main', '#xrefs-dock'], axis: 'x', minimum: [540, 260], label: 'workspace and cross-references', along: '#native-console-panel' },
    { id: 'agent', parent: '#workspace', panes: ['.main', '#agent-dock'], axis: 'x', minimum: [540, 300], label: 'workspace and agent', along: '#native-console-panel' },
    { id: 'traffic', parent: '.traffic-grid', panes: ['.request-pane', '.detail-pane'], axis: 'y', minimum: [220, 220], label: 'Traffic list and inspector' },
    { id: 'traffic-columns', parent: '.traffic-grid', panes: ['.request-pane', '.detail-pane'], axis: 'x', minimum: [380, 360], label: 'Traffic list and inspector' },
    { id: 'sources', parent: '#screen-sources', panes: ['.sources-navigator', '.sources-editor'], axis: 'x', minimum: [140, 320], label: 'Source navigator and editor' },
    { id: 'source-graph', parent: '#source-view-split', panes: ['#source-graph-host', '#source-code-wrap'], axis: 'y', minimum: [180, 72], label: 'block graph and linear view' },
    // Only once a trace is shown: an empty panel keeps its own small height.
    { id: 'value-flow', parent: '#source-view-split', panes: ['#source-code-wrap', '#value-flow:not([data-empty])'], axis: 'y', minimum: [72, 80], label: 'Inspect listing and Trace value' },
    { id: 'decoder', parent: '.decoder-grid', panes: ['.decoder-column:first-child', '.decoder-column:last-child'], axis: 'x', minimum: [340, 300], label: 'Decoder pipeline and output' }
  ];
  // How far each handle reaches into both panes. console_workbench.css owns
  // the length so the panes that keep it clear of controls use the same value.
  const reach = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--pane-divider-reach')) || 4;
  let saved = {};
  try {
    const value = JSON.parse(localStorage.getItem(storageKey));
    if (isPlainObject(value)) {
      for (const configuration of configurations) {
        const ratio = value[configuration.id];
        if (typeof ratio === 'number' && Number.isFinite(ratio) && ratio > 0 && ratio < 1) saved[configuration.id] = ratio;
      }
    }
  } catch { /* Preferences are optional, including in private native sessions. */ }
  const persist = () => {
    try { localStorage.setItem(storageKey, JSON.stringify(saved)); } catch { /* Keep the current layout. */ }
  };
  // Track actual scroll owners, not every descendant of all configured panes. Read
  // their current offsets at refresh time so selection-driven moves still win.
  const scrollOwners = new Set();
  const rememberScroll = node => {
    if (!node?.isConnected || typeof node.scrollTop !== 'number') return;
    scrollOwners.delete(node);
    if (node.scrollTop || node.scrollLeft) scrollOwners.add(node);
    if (scrollOwners.size > 64) scrollOwners.delete(scrollOwners.values().next().value);
  };
  const preserveScroll = update => {
    const positions = [];
    for (const node of scrollOwners) {
      if (!node.isConnected) { scrollOwners.delete(node); continue; }
      positions.push([node, node.scrollLeft, node.scrollTop]);
    }
    update();
    let moved = false;
    for (const [node, left, top] of positions) {
      if (!node.isConnected) { scrollOwners.delete(node); continue; }
      // The browser clamps to the final extent after a genuine resize. Only
      // the temporary default-track expansion must not erase reading position.
      if (node.scrollLeft !== left) { node.scrollLeft = left; moved = true; }
      if (node.scrollTop !== top) { node.scrollTop = top; moved = true; }
    }
    return moved;
  };
  let scheduled = false, dragging = null, layoutRequired = false;
  const schedule = (positionOnly = false) => {
    // A real resize/visibility change wins if it coalesces with scrolling.
    layoutRequired ||= positionOnly !== true;
    if (scheduled) return;
    scheduled = true;
    let frame, timeout;
    const refresh = () => {
      cancelAnimationFrame(frame);
      clearTimeout(timeout);
      scheduled = false;
      const positionOnly = !layoutRequired; layoutRequired = false;
      const update = () => layouts.forEach(layout => layout.refresh(positionOnly));
      if (positionOnly) { update(); return; }
      // Layouts can share one grid (the workspace's Console and docks): all
      // measure from the CSS defaults before any applies its split, and every
      // handle is placed again once the last split has moved its panes.
      preserveScroll(() => { layouts.forEach(layout => layout.restore()); update(); });
      layouts.forEach(layout => layout.refresh(true));
    };
    frame = requestAnimationFrame(refresh);
    // WebKit can suspend animation frames for an inactive native window while
    // continuing input and DOM updates. Hidden-screen dividers must still retire.
    timeout = setTimeout(refresh, 50);
  };
  const layouts = configurations.map(configuration => {
    const parent = document.querySelector(configuration.parent);
    const handle = document.createElement('div');
    handle.id = `pane-divider-${configuration.id}`;
    handle.className = 'pane-divider'; handle.dataset.axis = configuration.axis;
    handle.setAttribute('role', 'separator'); handle.tabIndex = 0;
    handle.setAttribute('aria-label', `Resize ${configuration.label}`);
    handle.setAttribute('aria-orientation', configuration.axis === 'x' ? 'vertical' : 'horizontal');
    handle.title = 'Drag to resize. Arrow keys: resize; Shift: larger step; Home or double-click: reset.';
    handle.hidden = true;
    // Overlay handles cannot become extra grid tracks or alter pane selectors.
    document.body.append(handle);
    const property = configuration.axis === 'x' ? 'grid-template-columns' : 'grid-template-rows';
    let geometry = null;
    // Two layouts can share a parent whose panes are never visible together
    // (the block graph above the listing, the Trace value panel below it);
    // each clears only the tracks it set, never the other's.
    let applied = false;
    const restore = () => { if (applied) { parent.style.removeProperty(property); applied = false; } };
    const measure = () => {
      const panes = configuration.panes.map(selector => parent.querySelector(selector));
      if (panes.some(pane => !pane || !pane.getClientRects().length)) return null;
      const style = getComputedStyle(parent);
      const tracks = style.getPropertyValue(property).trim().split(/\s+/);
      if (style.display !== 'grid' || tracks.length < 2 || tracks.length > 3 ||
          !tracks.every(track => /^\d+(?:\.\d+)?px$/.test(track))) return null;
      const [a, b] = panes.map(pane => pane.getBoundingClientRect());
      const horizontal = configuration.axis === 'x';
      // The workspace panels stand apart by the grid's gap
      // (control_system.css); panes that far apart still share the split, and
      // its handle sits in the gap.
      const gap = parseFloat(horizontal ? style.columnGap : style.rowGap) || 0;
      if (horizontal ? Math.abs(b.left - a.right - gap) > 2 || Math.abs(a.top - b.top) > 2
        : Math.abs(b.top - a.bottom - gap) > 2 || Math.abs(a.left - b.left) > 2) return null;
      const total = horizontal ? a.width + b.width : a.height + b.height;
      const minimum = [...configuration.minimum];
      if (configuration.id === 'traffic') {
        if (total > parent.getBoundingClientRect().height + 2) return null;
        // The list's controls are all it holds besides the table. A short
        // split folds them onto shared lines (traffic_ledger.css), where the folded
        // groups have no box of their own to measure.
        const controls = panes[0].scrollHeight - panes[0].querySelector('.request-table').getBoundingClientRect().height;
        const emptyHeight = panes[0].querySelector('.request-empty')?.getBoundingClientRect().height ?? 0;
        minimum[0] = Math.max(minimum[0], Math.ceil(controls + panes[0].querySelector('.request-head').getBoundingClientRect().height + Math.max(56, emptyHeight) + panes[0].querySelector('.request-window').getBoundingClientRect().height + 2));
      }
      // A split with no room to move, such as the Console's in the smallest
      // window, has no handle.
      if (total - minimum[0] - minimum[1] < 1) return null;
      // Clip to scrolling ancestors so a divider never floats over another screen.
      let clip = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
      for (let ancestor = parent; ancestor; ancestor = ancestor.parentElement) {
        const overflow = getComputedStyle(ancestor);
        const rect = ancestor.getBoundingClientRect();
        if (overflow.overflowX !== 'visible') { clip.left = Math.max(clip.left, rect.left); clip.right = Math.min(clip.right, rect.right); }
        if (overflow.overflowY !== 'visible') { clip.top = Math.max(clip.top, rect.top); clip.bottom = Math.min(clip.bottom, rect.bottom); }
      }
      const position = horizontal ? (a.right + b.left) / 2 : (a.bottom + b.top) / 2;
      // A dock's split also sizes the open Console below the workspace, so its
      // handle runs beside both.
      const along = configuration.along && parent.querySelector(configuration.along);
      const alongRect = along?.getClientRects().length ? along.getBoundingClientRect() : null;
      const bottom = alongRect && Math.abs(alongRect.right - a.right) <= 2 ? Math.max(a.bottom, alongRect.bottom) : a.bottom;
      const start = horizontal ? Math.max(a.top, b.top, clip.top) : Math.max(a.left, b.left, clip.left);
      const end = horizontal ? Math.min(bottom, b.bottom, clip.bottom) : Math.min(a.right, b.right, clip.right);
      if (end - start < 24 || position < (horizontal ? clip.left : clip.top) || position > (horizontal ? clip.right : clip.bottom)) return null;
      return { panes, tracks, total, minimum, size: horizontal ? a.width : a.height, position, start, end, gap };
    };
    // A divider that retires while it has focus (the window shrank below its
    // range, or its dock closed) would drop focus to <body> and restart Tab at
    // the top of the document. Focus goes to the first visible control of the
    // pane it resized, else of the other pane, else the pane itself, so the
    // next Tab continues from where the divider stood.
    const keepFocus = () => {
      const tabbable = 'a[href], button:not(:disabled), input:not(:disabled):not([type="hidden"]), select:not(:disabled), textarea:not(:disabled), summary, [tabindex]:not([tabindex="-1"])';
      const panes = configuration.panes.map(selector => parent.querySelector(selector))
        .filter(pane => pane && pane.getClientRects().length).reverse();
      for (const pane of panes) {
        const target = [...pane.querySelectorAll(tabbable)].find(control => control.getClientRects().length);
        if (target) { target.focus({ preventScroll: true }); return; }
      }
      if (panes.length) { panes[0].tabIndex = -1; panes[0].focus({ preventScroll: true }); }
    };
    const apply = ratio => {
      if (!geometry) return;
      const size = Math.max(geometry.minimum[0], Math.min(geometry.total - geometry.minimum[1], geometry.total * ratio));
      const tracks = [`${size}px`, 'minmax(0, 1fr)', ...geometry.tracks.slice(2)];
      parent.style.setProperty(property, tracks.join(' '));
      applied = true;
    };
    const refreshGeometry = (positionOnly = false) => {
      // Scrolling changes clipping, not the split. Temporarily restoring the
      // default tracks can expand a nested scrollport and clamp its position.
      // Responsive/structural changes still measure from their CSS defaults.
      if (!positionOnly) restore();
      geometry = measure();
      if (!positionOnly && geometry && (saved[configuration.id] !== undefined ||
          geometry.size < geometry.minimum[0] || geometry.size > geometry.total - geometry.minimum[1])) {
        apply(saved[configuration.id] ?? geometry.size / geometry.total); geometry = measure();
      }
      if (configuration.id === 'sources') {
        const toolbar = parent.querySelector('.source-editor-toolbar');
        if (toolbar.getClientRects().length) {
          parent.style.setProperty('--source-toolbar-bottom', `${Math.max(0,
            toolbar.getBoundingClientRect().bottom - parent.getBoundingClientRect().top)}px`);
        }
      }
      const hadFocus = document.activeElement === handle;
      handle.hidden = !geometry;
      if (!geometry && hadFocus) keepFocus();
      if (!geometry) {
        if (dragging?.layout === layout) finish(false);
        return;
      }
      geometry.panes.forEach((pane, index) => { if (!pane.id) pane.id = `pane-${configuration.id}-${index}`; });
      handle.setAttribute('aria-controls', geometry.panes[0].id);
      handle.setAttribute('aria-valuemin', String(geometry.minimum[0]));
      handle.setAttribute('aria-valuemax', String(Math.floor(geometry.total - geometry.minimum[1])));
      handle.setAttribute('aria-valuenow', String(Math.round(geometry.size)));
      handle.setAttribute('aria-valuetext', `${Math.round(geometry.size)} pixels`);
      if (geometry.gap > 0) handle.dataset.gap = ''; else delete handle.dataset.gap;
      const horizontal = configuration.axis === 'x';
      Object.assign(handle.style, {
        left: `${horizontal ? geometry.position - reach : geometry.start}px`,
        top: `${horizontal ? geometry.start : geometry.position - reach}px`,
        width: `${horizontal ? 2 * reach : geometry.end - geometry.start}px`,
        height: `${horizontal ? geometry.end - geometry.start : 2 * reach}px`
      });
    };
    const refresh = () => {
      if (preserveScroll(() => refreshGeometry())) refreshGeometry(true);
      // A moved split moves the panes beside it, such as the Console under a
      // resized dock, so the other handles follow it.
      for (const other of layouts) if (other !== layout) other.refresh(true);
    };
    const setSize = size => {
      if (!geometry) return;
      saved[configuration.id] = Math.max(geometry.minimum[0], Math.min(geometry.total - geometry.minimum[1], size)) / geometry.total;
      refresh();
    };
    const reset = () => { delete saved[configuration.id]; persist(); refresh(); };
    const finish = commit => {
      if (dragging?.layout !== layout) return;
      const previous = dragging.previous;
      const pointerId = dragging.pointerId;
      dragging = null;
      if (handle.hasPointerCapture(pointerId)) handle.releasePointerCapture(pointerId);
      document.body.classList.remove('resizing-panes-x', 'resizing-panes-y');
      if (commit) persist();
      else {
        if (previous === undefined) delete saved[configuration.id];
        else saved[configuration.id] = previous;
        refresh();
      }
    };
    const layout = { refresh: refreshGeometry, restore, finish };
    handle.addEventListener('pointerdown', event => {
      if (!geometry || event.button !== 0 || dragging) return;
      event.preventDefault(); handle.focus(); handle.setPointerCapture(event.pointerId);
      dragging = { layout, pointerId: event.pointerId, previous: saved[configuration.id],
        start: configuration.axis === 'x' ? event.clientX : event.clientY, size: geometry.size };
      document.body.classList.add(`resizing-panes-${configuration.axis}`);
    });
    handle.addEventListener('pointermove', event => {
      if (dragging?.layout !== layout || dragging.pointerId !== event.pointerId) return;
      setSize(dragging.size + (configuration.axis === 'x' ? event.clientX : event.clientY) - dragging.start);
    });
    handle.addEventListener('pointerup', event => { if (dragging?.pointerId === event.pointerId) finish(true); });
    handle.addEventListener('pointercancel', () => finish(false));
    handle.addEventListener('lostpointercapture', () => finish(false));
    handle.addEventListener('dblclick', reset);
    handle.addEventListener('keydown', event => {
      if (event.key === 'Escape' && dragging?.layout === layout) { event.preventDefault(); event.stopPropagation(); finish(false); return; }
      if (event.key === 'Home') { event.preventDefault(); reset(); return; }
      const arrows = configuration.axis === 'x' ? ['ArrowLeft', 'ArrowRight'] : ['ArrowUp', 'ArrowDown'];
      const direction = arrows.indexOf(event.key);
      if (direction === -1 || !geometry) return;
      event.preventDefault(); setSize(geometry.size + (direction ? 1 : -1) * (event.shiftKey ? 50 : 10)); persist();
    });
    const sizeObserver = new ResizeObserver(schedule);
    sizeObserver.observe(parent);
    if (configuration.id === 'sources') sizeObserver.observe(parent.querySelector('.source-editor-toolbar'));
    return layout;
  });
  const observer = new MutationObserver(schedule);
  observer.observe(document.querySelector('main'), { subtree: true, attributes: true,
    attributeFilter: ['hidden', 'data-empty', 'data-sidebar-open'] });
  observer.observe(document.querySelector('#exchange-inspector'), { childList: true });
  observer.observe(document.querySelector('#native-console-panel'), { attributes: true, attributeFilter: ['hidden'] });
  observer.observe(document.querySelector('#xrefs-dock'), { attributes: true, attributeFilter: ['hidden'] });
  observer.observe(document.querySelector('#agent-dock'), { attributes: true, attributeFilter: ['hidden'] });
  window.addEventListener('resize', schedule);
  document.addEventListener('scroll', event => { rememberScroll(event.target); schedule(true); }, true);
  window.addEventListener('blur', () => dragging?.layout.finish(false));
  schedule();
}
