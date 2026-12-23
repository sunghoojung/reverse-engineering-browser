/* The values of a guest VM and what each is for: how it behaves over the run,
 * why the search says so, and one step at a time where it changes. */
const RebVmStatesValues = (() => {
  const {el, button, picture, ends, under, whenShown} = RebVmStatesDraw;
  const model = RebVmStatesModel;
  // Roles that every step has a part in, so any step shows what they do.
  const EVERY_STEP = new Set(['position', 'program', 'instruction']);

  /** One value that a step read or changed, as text. */
  function chip(name, value, {was, own = false, open} = {}) {
    const node = open ? button('', 'vs-chip', open) : el('span', 'vs-chip');
    if (own) node.dataset.own = 'true';
    node.append(el('span', 'vs-chip-name', name));
    if (was !== undefined && was !== null) node.append(el('span', 'vs-chip-was', was), el('span', 'vs-chip-to', '→'));
    node.append(el('span', was === undefined ? 'vs-chip-value' : 'vs-chip-value vs-new', value));
    node.title = was !== undefined && was !== null ? `${name}: ${was} → ${value}` : `${name} = ${value}`;
    return node;
  }
  /** What each cell held before the instruction of `step` ran, from the state after it. */
  function wasOf(state) {
    const was = new Map();
    for (const row of state?.rows ?? []) {
      if (row.changed !== undefined) was.set(row.id, row.was ?? null);
      for (const item of row.items ?? []) if (item.changed) was.set(item.id, item.was ?? null);
    }
    return was;
  }

  function mount(root, actions) {
    root.classList.add('vs-values');
    const list = el('div', 'vs-list'), detail = el('div', 'vs-detail');
    list.setAttribute('aria-label', 'Values of the VM');
    detail.setAttribute('role', 'region'); detail.setAttribute('aria-label', 'The chosen value');
    root.append(list, detail);
    let machine = null, chosen = null, small = new Map(), items = [], constants = false, reading = null;
    let large = null, seen = [], at = -1, serial = 0;
    const canvas = el('canvas', 'vs-plot'), redraw = whenShown([canvas, list], () => { draw(); drawLarge(); });
    canvas.addEventListener('click', event => {
      if (!large || large.kind === 'cover' || !machine) return;
      void example(under(canvas, large, event.clientX), true);
    });

    const rowOf = id => machine?.role(id) ?? null;
    const constantOf = id => machine?.info.constants.find(one => one.id === id) ?? null;
    function draw() { for (const {canvas: one, id} of items) if (small.has(id)) picture(one, small.get(id)); }
    function drawLarge() { if (large) picture(canvas, large, {ink: '--rp-foam-fill', mark: large.kind === 'cover' ? null : seen[at] ?? null}); }

    function sureness(role) {
      if (role.role === 'unknown') return el('span');
      const own = machine.position === role.id && role.role === 'position' || machine.program === role.id && role.role === 'program';
      const sure = own ? 'you' : role.sure, node = el('span', 'vs-sure', model.SURE[sure]);
      node.dataset.sure = sure; node.title = `How sure this is: ${model.SURE[sure]}`; node.prepend(el('i'));
      return node;
    }
    function item(id, name, role, sure) {
      const node = el('div', 'vs-item'), small = el('canvas', 'vs-spark');
      node.setAttribute('role', 'option'); node.dataset.id = id; node.title = name;
      small.setAttribute('aria-hidden', 'true');
      node.append(el('span', 'vs-item-name', name), el('span', 'vs-item-role', role), small, sure ?? el('span'));
      node.addEventListener('click', () => { select(id); list.focus({preventScroll: true}); });
      items.push({id, node, canvas: small});
      return node;
    }
    function group(name) { const head = el('h3', 'vs-group', name); head.setAttribute('role', 'presentation'); return head; }
    function showList() {
      items = []; const nodes = [], {roles, constants: still} = machine.info;
      for (const [name, wanted] of model.GROUPS) {
        const rows = roles.filter(role => wanted.includes(role.role)).sort((a, b) => wanted.indexOf(a.role) - wanted.indexOf(b.role));
        if (!rows.length) continue;
        nodes.push(group(name));
        for (const role of rows) nodes.push(item(role.id, role.name, model.roleName(role.role) + (role.also_memory ? ' and memory' : ''), sureness(role)));
      }
      if (still.length) {
        const more = button(`${constants ? 'Hide' : 'Show'} ${countText(still.length, 'value')} that never changed`, 'vs-more', () => { constants = !constants; showList(); draw(); list.querySelector('.vs-more')?.focus({preventScroll: true}); });
        more.setAttribute('aria-expanded', String(constants)); nodes.push(more);
        if (constants) for (const one of still) nodes.push(item(one.id, one.name, one.length ? countText(one.length, 'item') : 'empty'));
      }
      list.replaceChildren(...nodes); list.setAttribute('role', 'listbox'); list.tabIndex = 0; mark();
    }
    function mark() {
      for (const {id, node} of items) { const on = id === chosen; node.setAttribute('aria-selected', String(on)); node.id = on ? 'vs-value-chosen' : ''; }
      list.setAttribute('aria-activedescendant', 'vs-value-chosen');
    }
    list.addEventListener('keydown', event => {
      if (event.target !== list) return;
      const now = items.findIndex(one => one.id === chosen), to = {ArrowDown: now + 1, ArrowUp: now - 1, Home: 0, End: items.length - 1}[event.key];
      if (to === undefined || !items[to]) return;
      event.preventDefault(); select(items[to].id); items[to].node.scrollIntoView({block: 'nearest'});
    });

    function select(id) {
      if (!machine || id === chosen && large?.id === id) return;
      chosen = id; large = null; seen = []; at = -1; mark(); showDetail();
    }
    const example_ = el('section', 'vs-example'), axis = el('p', 'vs-axis');
    example_.setAttribute('aria-label', 'A step where it changes'); example_.setAttribute('aria-live', 'polite');
    function showDetail() {
      const role = rowOf(chosen), constant = constantOf(chosen);
      if (!role && !constant) {
        list.replaceChildren(el('p', 'vs-pane-note vs-quiet', 'None of its values behaves like a part of a VM.')); axis.textContent = '';
        list.setAttribute('role', 'group'); list.removeAttribute('tabindex'); list.removeAttribute('aria-activedescendant');
        detail.replaceChildren(el('p', 'vs-say', 'The steps still show every value that changed.'), el('div', 'vs-actions')); detail.lastChild.append(button('Look at the steps', 'secondary-button', () => actions.openSteps(0)));
        return;
      }
      const kind = role?.role ?? 'constant', nodes = [];
      const head = el('header', 'vs-detail-head'), name = el('h2', '', (role ?? constant).name);
      head.append(name, el('p', 'vs-detail-role', `${model.roleName(kind)}${role?.also_memory ? ' and memory' : ''}${role && kind !== 'unknown' ? `, ${sureness(role).textContent}` : ''}`));
      nodes.push(head, el('p', 'vs-say', model.roleText(kind)));
      if (role?.why) nodes.push(el('p', 'vs-why', role.why));
      if (role?.same_as) nodes.push(el('p', 'vs-why', `It is the same value as ${rowOf(role.same_as)?.name ?? role.same_as}.`));
      const does = el('div', 'vs-actions');
      const holds = role?.holds ?? 'list', wasm = machine.info.language === 'webassembly';
      if (role && !constant) does.append(button('Follow it step by step', 'secondary-button', () => actions.openSteps(seen[at] ?? 0, chosen)));
      if (kind === 'program') does.append(button('Read the program', 'secondary-button', () => actions.openProgram()));
      if (holds === 'value' && kind !== 'position') does.append(button('This is the position', 'secondary-button', () => actions.choose({position: chosen})));
      if (holds === 'list' && !wasm && kind !== 'program') does.append(button('This is the program', 'secondary-button', () => actions.choose({program: chosen})));
      if (kind === 'program' && typeof machine.info.operation_offset === 'number') does.append(operationAt(machine.info.operation_offset));
      nodes.push(does, canvas, axis);
      canvas.dataset.click = 'false'; axis.textContent = '';
      example_.replaceChildren(); nodes.push(example_);
      detail.replaceChildren(...nodes); detail.scrollTop = 0;
      void readDetail(kind, ++serial);
    }
    /** Which number of an instruction is its operation, for whoever knows better. */
    function operationAt(offset) {
      const label = el('label', 'vs-offset', 'Operation'), choice = el('select', 'vs-picker'), all = [...new Set([-3, -2, -1, 0, 1, 2, 3, offset])].sort((a, b) => a - b);
      for (const one of all) { const node = el('option', '', model.offsetWords(one)); node.value = String(one); choice.append(node); }
      choice.value = String(offset); choice.addEventListener('change', () => actions.choose({offset: Number(choice.value)}));
      label.append(choice);
      return label;
    }
    async function readDetail(kind, asked) {
      reading?.abort(); reading = new AbortController();
      const {signal} = reading, id = chosen, now = machine;
      try {
        const got = await now.pictures([id], Math.max(60, Math.min(1200, canvas.clientWidth || 480)), undefined, undefined, signal);
        if (asked !== serial) return;
        large = got.get(id) ?? null;
        canvas.hidden = !large;
        if (large) { const [left, right] = ends(large); axis.replaceChildren(el('span', '', left), el('span', '', right)); canvas.dataset.click = String(large.kind !== 'cover'); drawLarge(); }
        if (kind === 'constant' || kind === 'handlers') return;
        const middle = Math.floor(now.last * .4);
        if (!await example(middle, true, asked)) await example(0, true, asked);
      } catch (error) { if (error.name !== 'AbortError' && asked === serial) example_.replaceChildren(el('p', 'vs-quiet', error.message)); }
    }
    /** Shows the first step from `from` on at which the chosen value changes. */
    async function example(from, fresh, asked = serial) {
      const kind = rowOf(chosen)?.role, every = EVERY_STEP.has(kind), now = machine;
      try {
        let row = null;
        if (every) { await now.have(from, from); row = now.step(from); } else row = await now.find({writes: chosen}, from, reading?.signal);
        if (asked !== serial || now !== machine) return true;
        if (!row) return false;
        if (fresh) { seen = [row.step]; at = 0; } else if (at < seen.length - 1) at++; else { seen.push(row.step); at = seen.length - 1; }
        await showExample(row, asked, every);
        return true;
      } catch (error) { if (error.name !== 'AbortError' && asked === serial) example_.replaceChildren(el('p', 'vs-quiet', error.message)); return true; }
    }
    async function showExample(row, asked, every) {
      const now = machine, after = row.step < now.last ? await now.state(row.step + 1, row.step) : null;
      let next = null;
      if (every && after) { await now.have(row.step + 1, row.step + 1); next = now.step(row.step + 1); }
      if (asked !== serial || now !== machine) return;
      const was = wasOf(after), whole = chosen, held = document.activeElement?.dataset?.example;
      const isOwn = cell => cell === whole || cell.startsWith(`${whole}[`) || (rowOf(whole)?.holds === 'slots' && after?.rows.find(one => one.id === whole)?.items?.some(item => item.id === cell));
      const head = el('header', 'vs-example-head'), back = button('‹', 'secondary-button vs-icon'), on = button('›', 'secondary-button vs-icon');
      back.dataset.example = 'back'; on.dataset.example = 'on';
      back.setAttribute('aria-label', 'The step shown before'); on.setAttribute('aria-label', every ? 'The next step' : 'The next step that changes it');
      back.disabled = at <= 0;
      back.addEventListener('click', async () => { at--; await now.have(seen[at], seen[at]); const row = now.step(seen[at]); if (row) await showExample(row, serial, every); });
      on.addEventListener('click', async () => { if (!await example(row.step + 1, false)) { on.disabled = true; on.title = 'It does not change again'; } });
      on.disabled = row.step >= now.last;
      head.append(el('h3', '', every ? 'One step of it' : 'A step that changes it'), button(`Step ${model.number(row.step)}`, 'vs-link', () => actions.openSteps(row.step, chosen)), back, on);
      const lines = [line('Instruction', instruction(row))];
      if (row.reads.length) lines.push(line('It read', row.reads.map(one => chip(one.name, one.value, {own: isOwn(one.cell)}))));
      if (row.wrote.length) lines.push(line('It changed', [...row.wrote.map(one => chip(one.name, one.value, {was: was.get(one.cell), own: isOwn(one.cell)})), ...(row.wrote_more ? [el('span', 'vs-quiet', `and ${model.number(row.wrote_more)} more`)] : [])]));
      if (every && next && row.at !== null && next.at !== null) lines.push(line('Next place', [chip('place', next.at, {was: row.at})]));
      example_.replaceChildren(head, ...lines);
      if (held) [on, back].find(one => one.dataset.example === held && !one.disabled)?.focus({preventScroll: true});
      drawLarge();
    }
    const line = (name, nodes) => { const node = el('div', 'vs-line'), values = el('div', 'vs-line-values'); values.append(...[nodes].flat()); node.append(el('span', 'vs-line-name', name), values); return node; };
    const instruction = row => {
      const nodes = [];
      if (row.at !== null) nodes.push(el('span', 'vs-place', `at ${machine.placeWords(row)}`));
      if (row.op !== null) nodes.push(el('span', 'vs-op', row.op));
      nodes.push(el('span', 'vs-does', row.does ?? 'It changed nothing that is known'));
      return nodes;
    };

    async function open(next) {
      machine = next; small = new Map(); large = null; seen = []; at = -1; serial++; constants = false;
      const {roles, constants: still} = machine.info;
      if (!roles.some(role => role.id === chosen) && !still.some(one => one.id === chosen)) chosen = null;
      chosen ??= (roles.find(role => role.role === 'registers') ?? roles.find(role => role.role === 'stack') ?? roles.find(role => role.role === 'variables') ?? roles[0] ?? still[0])?.id ?? null;
      showList(); showDetail();
      const now = machine, ids = roles.map(role => role.id);
      if (!ids.length) return;
      try { const got = await now.pictures(ids, 120); if (now === machine) { small = got; draw(); } } catch (error) { if (error.name !== 'AbortError') actions.failed(error); }
    }
    return {open, redraw, select};
  }
  return {mount, chip, wasOf};
})();
