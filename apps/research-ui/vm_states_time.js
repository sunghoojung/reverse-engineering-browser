/* The time strip of the steps view: where in the whole run the step is, and each
 * value that changes nearby as a lane of blocks, one block for each value it held. */
const RebVmStatesTime = (() => {
  const {el, button, surface, picture, under, whenShown} = RebVmStatesDraw;
  const model = RebVmStatesModel;
  const LANE = 20, RULER = 18, MOST_LANES = 200, WIDTHS = [1, 2, 4, 8, 16, 32, 64];

  /** The lanes of some steps: each value that one of them wrote, by name, with what it
   * was set to and when. `left` counts writes that the rows do not list. */
  function lanesOf(rows) {
    const lanes = new Map();
    let left = 0;
    for (const row of rows) {
      if (!row) continue;
      left += row.wrote_more;
      for (const {cell, name, value} of row.wrote) {
        if (!lanes.has(cell)) lanes.set(cell, {cell, name, writes: []});
        lanes.get(cell).writes.push({step: row.step, value});
      }
    }
    const order = (a, b) => a.name.localeCompare(b.name, 'en', {numeric: true});
    const memory = lane => lane.name.startsWith('memory') ? 1 : 0;
    return {lanes: [...lanes.values()].sort((a, b) => memory(a) - memory(b) || order(a, b)), left};
  }

  function mount(root, {go, select}) {
    root.classList.add('vs-timeline');
    const over = el('canvas', 'vs-over'), ruler = el('canvas', 'vs-ruler'), names = el('div', 'vs-lane-names'), canvas = el('canvas', 'vs-lanes');
    const wholeRow = el('div', 'vs-time-row'), rulerRow = el('div', 'vs-time-row'), scroll = el('div', 'vs-lane-scroll'), zoom = el('div', 'vs-zoom'), note = el('p', 'vs-lane-note vs-quiet');
    const wider = button('+', 'vs-zoom-button', () => scale(1)), smaller = button('−', 'vs-zoom-button', () => scale(-1));
    wider.setAttribute('aria-label', 'Show fewer steps, wider'); smaller.setAttribute('aria-label', 'Show more steps, narrower');
    zoom.append(el('span', 'vs-time-name', 'Steps nearby'), smaller, wider);
    wholeRow.append(el('span', 'vs-time-name', 'Whole run'), over); rulerRow.append(zoom, ruler); scroll.append(names, canvas, note);
    over.setAttribute('role', 'img'); over.setAttribute('aria-label', 'The position over the whole run'); ruler.setAttribute('aria-hidden', 'true'); canvas.setAttribute('aria-hidden', 'true');
    names.setAttribute('role', 'group'); names.setAttribute('aria-label', 'Values that change nearby');
    root.append(wholeRow, rulerRow, scroll);
    let machine = null, whole = null, width = 3, from = 0, view = {step: 0, cell: null, against: null}, lanes = [], laneKey = '', wholeFor = null;
    const ask = whenShown([over, canvas, ruler], () => { void readWhole(); place(); void fill(); });

    const each = () => WIDTHS[width];
    const count = () => Math.max(1, Math.floor((ruler.clientWidth || 600) / each()));
    function scale(by) { width = Math.max(0, Math.min(WIDTHS.length - 1, width + by)); wider.disabled = width === WIDTHS.length - 1; smaller.disabled = width === 0; from = Math.max(0, view.step - Math.floor(count() / 2)); place(); void fill(); }
    /** Keeps the step in the part that is shown, with some room on both sides. */
    function place() {
      if (!machine) return;
      const many = count(), edge = Math.min(8, Math.floor(many / 6)), end = Math.max(0, machine.steps - many);
      if (view.step < from + edge || view.step > from + many - 1 - edge) from = view.step < from + edge && view.step > from - many / 2 ? view.step - Math.floor(many * .75) : view.step - Math.floor(many * .25);
      from = Math.max(0, Math.min(end, from));
    }
    async function fill() {
      if (!machine) return;
      const now = machine, first = from, to = Math.min(machine.last, from + count() - 1);
      draw();
      try { await now.have(first, to); } catch (error) { if (error.name !== 'AbortError') { note.textContent = error.message; note.hidden = false; } return; }
      if (now !== machine || first !== from) return;
      const rows = [];
      for (let step = first; step <= to; step++) rows.push(now.step(step));
      const found = lanesOf(rows);
      lanes = found.lanes.slice(0, MOST_LANES);
      const more = found.lanes.length - lanes.length;
      note.textContent = [more ? `${countText(more, 'more value')} changed here and ${more === 1 ? 'has' : 'have'} no lane.` : '', found.left ? `${countText(found.left, 'more write')} of these steps ${found.left === 1 ? 'has' : 'have'} no block here; the state of a step has all of them.` : ''].filter(Boolean).join(' ');
      note.hidden = !note.textContent;
      const key = lanes.map(lane => lane.cell).join('\n');
      if (key !== laneKey) {
        laneKey = key;
        names.replaceChildren(...lanes.map(lane => { const one = button(lane.name, 'vs-lane-name', () => select(lane.cell, lane.name)); one.title = lane.name; one.dataset.cell = lane.cell; return one; }));
        canvas.style.height = `${Math.max(1, lanes.length) * LANE}px`;
      }
      for (const one of names.children) one.setAttribute('aria-pressed', String(one.dataset.cell === view.cell));
      draw();
    }
    async function readWhole() {
      const wide = Math.max(60, Math.min(2000, over.clientWidth)), id = machine?.info.position, now = machine;
      const key = `${machine?.replay}:${machine?.site}:${id}:${wide}`;
      if (!machine || !over.clientWidth || wholeFor === key) return;
      wholeFor = key;
      try { const got = id === null ? null : (await now.pictures([id], wide)).get(id); if (now === machine) { whole = got ?? {kind: 'line', low: [], high: [], width: 1, from: 0, to: now.last}; draw(); } } catch (error) { if (error.name !== 'AbortError') wholeFor = null; }
    }

    function draw() {
      if (!machine) return;
      if (whole) {
        picture(over, whole, {ink: '--muted', mark: view.step});
        const g = over.getContext?.('2d'), edge = 2, wide = over.clientWidth - 2 * edge, x = step => edge + step / Math.max(1, machine.steps) * wide;
        if (g) { g.globalAlpha = .22; g.fillStyle = getComputedStyle(over).getPropertyValue('--accent'); g.fillRect(x(from), 0, Math.max(3, x(from + count()) - x(from)), over.clientHeight); g.globalAlpha = 1; }
      }
      drawRuler(); drawLanes();
    }
    const at = step => (step - from) * each();
    function drawRuler() {
      const on = surface(ruler);
      if (!on) return;
      const {context: g, width: wide, height, color, font} = on;
      g.font = `10px ${font('--mono')}`; g.textBaseline = 'middle';
      const spacing = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].find(step => step * each() >= 64) ?? 1000;
      for (let step = Math.ceil(from / spacing) * spacing; at(step) < wide && step <= machine.last; step += spacing) {
        g.fillStyle = color('--line'); g.fillRect(at(step), height - 5, 1, 5);
        const text = model.number(step), room = g.measureText(text).width;
        if (at(step) + 4 + room < wide) { g.fillStyle = color('--faint'); g.fillText(text, at(step) + 4, height / 2); }
      }
    }
    function drawLanes() {
      const on = surface(canvas);
      if (!on) return;
      const {context: g, width: wide, height, color, font} = on, end = Math.min(wide, at(machine.steps));
      g.font = `10px ${font('--mono')}`; g.textBaseline = 'middle';
      const letter = g.measureText('0').width;
      const column = (step, ink, solid) => { if (step === null || step < from || at(step) >= wide) return; g.globalAlpha = solid; g.fillStyle = color(ink); g.fillRect(at(step), 0, Math.max(1.5, each() - 1), height); g.globalAlpha = 1; };
      lanes.forEach((lane, nth) => {
        const top = nth * LANE + 2, tall = LANE - 4, own = lane.cell === view.cell;
        lane.writes.forEach(({step, value}, index) => {
          // The state of a step is the one before its instruction, so what this one
          // wrote is there from the next step on.
          const x = at(step + 1), to = Math.min(end, index + 1 < lane.writes.length ? at(lane.writes[index + 1].step + 1) : end);
          if (value === 'gone' || to <= x) return;
          g.fillStyle = color(own ? '--accent-soft' : '--panel-3'); g.fillRect(x, top, Math.max(1, to - x - 1), tall);
          g.fillStyle = color(own ? '--accent' : '--rp-foam-fill'); g.fillRect(x, top, Math.min(2, to - x), tall);
          const letters = Math.floor((to - x - 10) / letter);
          if (letters < 1 || value.length > letters && letters < 4) return;
          g.fillStyle = color(own ? '--accent' : '--text');
          g.fillText(value.length > letters ? `${value.slice(0, letters - 1)}…` : value, x + 6, top + tall / 2 + .5);
        });
      });
      column(view.against, '--rp-pine-fill', .3); column(view.step, '--rp-gold-fill', .32);
    }
    function pointed(event) { const box = canvas.getBoundingClientRect(); return {step: Math.max(0, Math.min(machine.last, from + Math.floor((event.clientX - box.left) / each()))), lane: lanes[Math.floor((event.clientY - box.top) / LANE)]}; }
    canvas.addEventListener('click', event => { if (!machine) return; const {step, lane} = pointed(event); go(step); if (lane) select(lane.cell, lane.name); });
    canvas.addEventListener('pointermove', event => {
      if (!machine) return;
      const {step, lane} = pointed(event), write = lane?.writes.filter(one => one.step < step).at(-1);
      canvas.title = `Step ${model.number(step)}${write ? ` · ${lane.name} = ${write.value}, set at ${model.number(write.step)}` : ''}`;
    });
    const drag = event => { if (machine && whole) go(under(over, {kind: 'line', from: 0, to: machine.last}, event.clientX)); };
    over.addEventListener('pointerdown', event => { if (event.button) return; over.setPointerCapture?.(event.pointerId); drag(event); });
    over.addEventListener('pointermove', event => { if (over.hasPointerCapture?.(event.pointerId)) drag(event); });

    return {
      open(next) { machine = next; whole = null; wholeFor = null; from = 0; lanes = []; laneKey = ''; names.replaceChildren(); note.hidden = true; void readWhole(); },
      show(next) { view = next; place(); void fill(); }, ask,
    };
  }
  return {mount, lanesOf};
})();
