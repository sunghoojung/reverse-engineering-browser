/* The program of a guest VM as it ran: its instructions in their order with what
 * each does, the jumps between them, and every time one of them ran. */
const RebVmStatesProgram = (() => {
  const {el, button, surface, LongList, whenShown, stepWidth} = RebVmStatesDraw;
  const model = RebVmStatesModel;
  const ROW = 22, LANES = 6, LANE = 7, PAGE = 1000, TIMES = 100;

  /** Puts each jump in a lane beside the rows, the shortest next to them. What finds
   * no free lane is not drawn; the row still names where it goes. */
  function jumpsOf(rows) {
    const where = new Map(rows.map((row, index) => [row.at, index])), jumps = [];
    rows.forEach((row, index) => { for (const to of row.next) { const target = where.get(to); if (target !== undefined && target !== index + 1) jumps.push({from: index, to: target, low: Math.min(index, target), high: Math.max(index, target), lane: -1}); } });
    jumps.sort((a, b) => a.high - a.low - (b.high - b.low));
    const lanes = Array.from({length: LANES}, () => []);
    for (const jump of jumps.slice(0, 5000)) {
      // Jumps to one place share a lane, as their lines end in the same arrow.
      jump.lane = lanes.findIndex(lane => lane.every(other => other.high < jump.low || other.low > jump.high || other.to === jump.to));
      if (jump.lane >= 0) lanes[jump.lane].push(jump);
    }
    return jumps.filter(jump => jump.lane >= 0);
  }

  function mount(root, actions) {
    root.classList.add('vs-program');
    const listing = el('div', 'vs-listing'), head = el('div', 'vs-listing-head'), scroller = el('div', 'vs-listing-rows'), jumpCanvas = el('canvas', 'vs-jumps');
    const aside = el('div', 'vs-program-side'), kinds = el('section', 'vs-kinds'), times = el('section', 'vs-times');
    for (const [name, text] of [['', ''], ['vs-right', 'Ran'], ['vs-right', 'Place'], ['', 'Op'], ['', 'What it does'], ['vs-right', 'Goes to']]) head.append(el('span', name, text));
    scroller.tabIndex = 0; scroller.setAttribute('role', 'listbox'); scroller.setAttribute('aria-label', 'Instructions of the program');
    // An interpreter can run more than one program. Each has a listing of its own.
    const which = el('div', 'vs-codes'), picker = el('select', 'vs-picker'); picker.setAttribute('aria-label', 'Program'); which.append(picker);
    picker.addEventListener('change', () => { chosen = -1; void turnTo(Number(picker.value)).then(showTimes); });
    const body = el('div', 'vs-listing-body'); body.append(scroller, jumpCanvas); jumpCanvas.setAttribute('aria-hidden', 'true');
    listing.append(which, head, body); aside.append(times, kinds); root.append(listing, aside);
    let machine = null, rows = [], jumps = [], total = 0, nextAt = null, loading = null, most = 1, chosen = -1, op = null, serial = 0, sorted = false, code = 0;
    const list = new LongList(scroller, {row: ROW, make, need: (from, to) => { if (to >= rows.length - 1) void more(); drawJumps(); }});
    whenShown([jumpCanvas], () => drawJumps());

    function make(index) {
      const row = rows[index], node = el('div', 'vs-instruction');
      node.setAttribute('role', 'option');
      if (!row) return node;
      node.id = `vs-instruction-${index}`;
      node.setAttribute('aria-selected', String(index === chosen));
      if (op !== null) node.dataset.dim = String(row.op !== op);
      const heat = el('span', 'vs-heat'); heat.style.setProperty('--share', String(Math.log(row.runs + 1) / Math.log(most + 1)));
      const goes = el('span', 'vs-goes'), next = rows[index + 1]?.at;
      const far = row.next.filter(to => to !== next);
      for (const to of far) goes.append(button(String(to), 'vs-link', event => { event.stopPropagation(); void show(to); }));
      if (far.length && far.length < row.next.length) goes.append(el('span', 'vs-quiet', 'or on'));
      if (row.more_next) goes.append(el('span', 'vs-quiet', 'and more'));
      node.append(heat, el('span', 'vs-num', model.number(row.runs)), el('span', 'vs-num vs-place', row.at), el('span', 'vs-op', row.op ?? ''), el('span', row.does ? 'vs-does' : 'vs-does vs-quiet', row.does ?? 'not worked out'), goes);
      node.title = `${row.does ?? 'What it does was not worked out'}\nRan ${countText(row.runs, 'time')}, first at step ${model.number(row.first_step)}`;
      node.addEventListener('click', () => pick(index));
      return node;
    }
    /** Reads the next page of the program, unless all of it is here. */
    function more() {
      if (loading || !machine || nextAt === null && rows.length) return loading ?? Promise.resolve();
      const now = machine, of = code;
      loading = now.read('/program', {code: of || null, from: nextAt, limit: PAGE}).then(body => {
        if (now !== machine || of !== code) return;
        rows.push(...body.rows); total = body.total; nextAt = body.next_at; sorted = false;
        for (const row of body.rows) most = Math.max(most, row.runs);
        loading = null; list.set(total); drawJumps();
      }).catch(error => { if (of === code) loading = null; if (error.name !== 'AbortError' && now === machine) actions.failed(error); });
      return loading;
    }
    /** Shows another program from its start. */
    async function turnTo(next) {
      code = next; picker.value = String(code); rows = []; jumps = []; total = 0; nextAt = null; loading = null; most = 1; chosen = -1; sorted = false;
      scroller.scrollTop = 0; list.set(0);
      await more();
    }
    /** Goes to a place of a program: of the one that is shown, when none is named. */
    async function show(at, wanted = code) {
      const now = machine;
      if (wanted !== code) await turnTo(wanted);
      if (now !== machine) return;
      let index = rows.findIndex(row => row.at === at);
      while (index < 0 && nextAt !== null && now === machine) { const before = rows.length; await more(); if (rows.length === before) break; index = rows.findIndex(row => row.at === at); }
      if (index >= 0 && now === machine) pick(index);
    }
    function pick(index) {
      if (!rows[index]) return;
      chosen = index; list.show(index); scroller.setAttribute('aria-activedescendant', `vs-instruction-${index}`); list.ask(); drawJumps(); void showTimes();
    }
    scroller.addEventListener('keydown', event => {
      const room = list.room - 2, to = {ArrowDown: chosen + 1, ArrowUp: chosen - 1, PageDown: chosen + room, PageUp: chosen - room, Home: 0, End: rows.length - 1}[event.key];
      if (event.key === 'Enter' && rows[chosen] && event.target === scroller) { event.preventDefault(); actions.openSteps(rows[chosen].first_step); return; }
      if (to === undefined || event.target !== scroller || event.metaKey || event.ctrlKey || event.altKey) return;
      event.preventDefault(); pick(Math.max(0, Math.min(rows.length - 1, to)));
    });

    function drawJumps() {
      const on = surface(jumpCanvas);
      if (!on) return;
      if (!sorted) { jumps = jumpsOf(rows); sorted = true; }
      const {context: g, width, height, color} = on, top = scroller.scrollTop / ROW + list.base, end = top + height / ROW;
      const y = index => (index - top + .5) * ROW;
      const draw = jump => {
        const own = jump.from === chosen || jump.to === chosen;
        const x = width - 7 - (jump.lane + 1) * LANE, back = jump.to < jump.from;
        g.strokeStyle = g.fillStyle = own ? color('--rp-gold-fill') : color(back ? '--rp-foam-fill' : '--faint'); g.globalAlpha = own ? 1 : .65; g.lineWidth = own ? 1.5 : 1;
        g.beginPath(); g.moveTo(width - 3, y(jump.from) - 3); g.lineTo(x, y(jump.from) - 3); g.lineTo(x, y(jump.to) + 3); g.lineTo(width - 5, y(jump.to) + 3); g.stroke();
        g.beginPath(); g.moveTo(width - 1, y(jump.to) + 3); g.lineTo(width - 6, y(jump.to)); g.lineTo(width - 6, y(jump.to) + 6); g.fill();
      };
      const seen = jumps.filter(jump => jump.high >= top - 1 && jump.low <= end);
      seen.filter(jump => jump.from !== chosen && jump.to !== chosen).forEach(draw);
      seen.filter(jump => jump.from === chosen || jump.to === chosen).forEach(draw);
      g.globalAlpha = 1;
    }

    function showKinds() {
      const {operations} = machine.info, table = el('div', 'vs-table vs-kinds-table'), title = el('header', 'vs-pane-head');
      title.append(el('h3', '', 'Kinds of instruction'), el('span', 'vs-quiet', `${operations.known} of ${operations.total} worked out`));
      for (const row of operations.rows) {
        const node = button('', 'vs-kind', () => { op = op === row.op ? null : row.op; for (const one of table.children) one.setAttribute('aria-pressed', String(one === node && op !== null)); list.ask(); if (op !== null) void first(row.op); });
        node.setAttribute('aria-pressed', 'false');
        node.append(el('span', 'vs-op', row.op), el('span', row.does ? 'vs-does' : 'vs-does vs-quiet', row.does ?? 'not worked out'), el('span', 'vs-num', model.number(row.runs)));
        node.title = `${row.does ?? 'What it does was not worked out'}\nRan ${countText(row.runs, 'time')} at ${countText(row.places, 'place')}`;
        table.append(node);
      }
      kinds.replaceChildren(title, table);
      if (operations.rows.length < operations.total) kinds.append(el('p', 'vs-quiet vs-pane-note', `The ${operations.rows.length} that ran most are here.`));
    }
    async function first(wanted) {
      const from = Math.max(0, chosen);
      const index = rows.findIndex((row, at) => at > from && row.op === wanted), found = index >= 0 ? index : rows.findIndex(row => row.op === wanted);
      if (found >= 0) { pick(found); return; }
      // It stands in a part, or in a program, that is not here yet.
      const now = machine, step = now.info.operations.rows.find(row => row.op === wanted)?.first_step;
      if (step === undefined) return;
      try { await now.have(step, step); const row = now.step(step); if (now === machine && row && row.at !== null) await show(row.at, row.code); } catch (error) { if (error.name !== 'AbortError') actions.failed(error); }
    }

    async function showTimes() {
      const row = rows[chosen], asked = ++serial, now = machine, of = code;
      if (!row) { times.replaceChildren(el('p', 'vs-pane-note vs-quiet', 'Choose an instruction to see each time it ran.')); return; }
      const title = el('header', 'vs-pane-head'), table = el('div', 'vs-table');
      title.append(el('h3', '', `Place ${row.at}`), el('span', 'vs-quiet', `ran ${countText(row.runs, 'time')}`));
      times.replaceChildren(title, el('p', 'vs-times-does', row.does ?? 'What it does was not worked out.'), table);
      let from = row.first_step;
      const page = async () => {
        const body = await now.read('/steps', {at: row.at, code: now.several ? of : null, step: from, limit: TIMES});
        if (asked !== serial) return;
        for (const one of body.rows) {
          const node = button('', 'vs-ran', () => actions.openSteps(one.step));
          const did = [...one.wrote.map(({name, value}) => `${name} = ${value}`)];
          if (one.jumped !== null) did.push(one.jumped ? 'jumped' : 'did not jump');
          node.append(el('span', 'vs-num', model.number(one.step)), el('span', 'vs-does', did.join(', ') || 'changed nothing that is known'), el('span', 'vs-ran-read', one.reads.length ? `from ${one.reads.map(({value}) => value).join(', ')}` : ''));
          node.title = [`Step ${model.number(one.step)}`, ...one.reads.map(({name, value}) => `read ${name} = ${value}`), ...one.wrote.map(({name, value}) => `changed ${name} to ${value}`)].join('\n');
          table.append(node);
        }
        if (body.rows.some(one => one.reads.length)) table.dataset.reads = 'true';
        from = body.next_step;
        times.querySelector('.vs-more')?.remove();
        if (from !== null) times.append(button('Show later ones', 'vs-more', () => void page().catch(failed)));
      };
      const failed = error => { if (error.name !== 'AbortError' && asked === serial) times.append(el('p', 'vs-pane-note vs-quiet', error.message)); };
      await page().catch(failed);
    }

    function showCodes() {
      which.hidden = !machine.several;
      const rows = machine.several ? machine.info.codes : [];
      picker.replaceChildren(...rows.map(one => { const node = el('option', '', `Program ${one.code}: ${countText(one.places, 'place')}, ran for ${countText(one.steps, 'step')}`); node.value = String(one.code); return node; }));
      which.replaceChildren(picker, el('span', 'vs-quiet', `${countText(rows.length, 'program')}, numbered as they came`));
    }

    async function open(next) {
      machine = next; rows = []; chosen = -1; op = null; serial++;
      root.style.setProperty('--step-width', stepWidth(machine.steps));
      showKinds(); void showTimes(); showCodes();
      await turnTo(0);
    }
    return {open, show, ask: () => { list.ask(); drawJumps(); }};
  }
  return {mount, jumpsOf};
})();
