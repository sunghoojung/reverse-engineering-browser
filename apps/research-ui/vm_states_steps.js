/* Every step of a guest VM: what ran, everything the VM held then, what is new
 * since another step, and where one value came from. */
const RebVmStatesSteps = (() => {
  const {el, button, choice, LongList} = RebVmStatesDraw;
  const model = RebVmStatesModel;
  const {stepWidth} = RebVmStatesDraw;
  const ROW = 22, TRACE = 60, VALUE = 256;
  const ENDS = {constant: 'a number of the program', start: 'there before the first step', unknown: 'what this instruction does was not worked out', call: 'a call or its return put it there', not_followed: 'not followed further'};
  const LISTS = ['registers', 'variables', 'stack', 'memory', 'output', 'program'];

  function mount(root, actions) {
    root.classList.add('vs-steps');
    let machine = null, step = 0, cell = null, cellName = '', compare = 'before', pin = null, wants = null, serial = 0, state = null, direction = 'back', all = new Set(), readingCell = null, cellFor = '';

    // The step, and ways to another one.
    const bar = el('div', 'vs-bar'), input = el('input', 'vs-step-input'), total = el('span', 'vs-quiet');
    input.inputMode = 'numeric'; input.autocomplete = 'off'; input.setAttribute('aria-label', 'Step'); input.type = 'text';
    const small = (text, label, action) => { const one = button(text, 'secondary-button vs-icon', action); one.setAttribute('aria-label', label); one.title = label; return one; };
    const back = small('‹', 'The step before (←)', () => go(step - 1)), on = small('›', 'The next step (→)', () => go(step + 1));
    const changeBack = small('‹', 'The change of the value before this one', () => void toChange(-1)), changeOn = small('›', 'The next change of the value', () => void toChange(1));
    const hereBack = small('‹', 'The last step at this place of the program', () => { if (state?.last_here !== null) go(state.last_here); }), hereOn = small('›', 'The next step at this place of the program', () => void toHere());
    const against = choice('Compare with', [['before', 'Step before'], ['here', 'Last time here'], ['pin', 'Pinned step']], key => { compare = key; void show(); });
    const pinButton = button('Pin', 'secondary-button', () => { pin = step; compare = 'pin'; void show(); }), copy = button('Copy state', 'secondary-button', () => void copyState());
    const group = (name, ...nodes) => { const one = el('div', 'vs-bar-group'); if (name) one.append(el('span', 'vs-bar-name', name)); one.append(...nodes); return one; };
    bar.append(group('Step', back, input, on, total), group('Change', changeBack, changeOn), group('Same place', hereBack, hereOn), group('Compare with', against.root, pinButton), copy);
    against.root.parentElement.classList.add('vs-bar-compare'); pinButton.title = 'Keep this step to compare others with';
    input.addEventListener('keydown', event => { if (event.key === 'Enter') { event.preventDefault(); const to = Number(input.value.replace(/[^\d]/g, '')); if (input.value.trim() && Number.isSafeInteger(to)) go(to); else input.value = model.number(step); } });
    input.addEventListener('blur', () => { input.value = model.number(step); });

    const now = el('div', 'vs-now'); now.setAttribute('role', 'status'); now.setAttribute('aria-live', 'polite');
    const strip = el('section'); strip.setAttribute('aria-label', 'Values over time');
    const time = RebVmStatesTime.mount(strip, {go: to => go(to), select: (id, name) => select(id, name)});

    const panes = el('div', 'vs-panes');
    const pane = (name, label) => { const one = el('section', `vs-pane ${name}`), head = el('header', 'vs-pane-head'), body = el('div', 'vs-pane-body'); one.setAttribute('aria-label', label); one.append(head, body); panes.append(one); return {one, head, body}; };
    const steps = pane('vs-pane-steps', 'Steps that ran'), held = pane('vs-pane-state', 'What the VM held'), selected = pane('vs-pane-value', 'The chosen value');
    steps.head.append(el('h3', '', 'What ran'), el('span', 'vs-quiet', 'place, instruction, what changed'));
    steps.body.tabIndex = 0; steps.body.setAttribute('role', 'listbox'); steps.body.setAttribute('aria-label', 'Steps that ran');
    held.body.tabIndex = 0;
    const list = new LongList(steps.body, {row: ROW, make, need: (from, to) => { const of = machine; void of.have(from, to).then(read => { if (read && of === machine) list.ask(); }).catch(failed); }});
    const foot = el('footer', 'vs-foot');
    for (const [name, text] of [['now', 'this step, and what changed'], ['chosen', 'the chosen value'], ['against', 'the step compared with']]) { const one = el('span', '', text), mark = el('i'); mark.dataset.mark = name; one.prepend(mark); foot.append(one); }
    foot.append(el('span', 'vs-keys', '← → step · ⇧← ⇧→ change of the chosen value · ↑ ↓ in the lists'));
    root.append(bar, now, strip, panes, foot);

    const failed = error => { if (error.name !== 'AbortError') actions.failed(error); };
    /** The step that what is shown is compared with: what the backend says, once it did. */
    const compared = () => step === 0 && compare !== 'pin' ? null : state?.step === step ? state.compared_with : compare === 'pin' ? pin : compare === 'here' ? null : step - 1;

    /** On how many runs what a step does was found right, or that it is not certain. */
    const checked = row => row.does === null ? [] : row.understood ? row.checks ? [`checked on ${countText(row.checks, 'run')}`] : [] : ['not all of it is understood'];
    function make(index) {
      const row = machine.step(index), node = el('div', 'vs-step');
      node.setAttribute('role', 'option'); node.id = `vs-step-${index}`;
      node.setAttribute('aria-selected', String(index === step));
      if (index === compared() && index !== step) node.dataset.against = 'true';
      node.append(el('span', 'vs-num vs-quiet', model.number(index)));
      if (!row) return node;
      const does = el('span', row.does ? 'vs-does' : 'vs-does vs-quiet', row.does ?? 'changed nothing that is known');
      if (row.depth) does.style.paddingInlineStart = `${Math.min(8, row.depth) * 8}px`;
      // The instruction names what it sets, so of a single change the value is enough.
      // What an instruction only took off a stack goes without saying beside another.
      const there = row.wrote.filter(({value}) => value !== 'gone'), wrote = there.length ? there : row.wrote;
      const changes = wrote.length === 1 && !row.wrote_more ? wrote[0].value : wrote.slice(0, 3).map(({name, value}) => `${name} = ${value}`).join(', ');
      node.append(el('span', 'vs-num vs-place', row.at === null ? '' : machine.several ? `${row.code}:${row.at}` : row.at), does, el('span', 'vs-step-new', row.jumped === false ? 'did not jump' : changes || (row.went_to !== null ? `→ ${row.went_to}` : '')));
      node.title = [`Step ${model.number(index)}${row.at === null ? '' : ` at ${machine.placeWords(row)}`}: ${row.does ?? 'changed nothing that is known'}`, ...checked(row), ...row.reads.map(({name, value}) => `read ${name} = ${value}`), ...row.wrote.map(({name, value}) => `changed ${name} to ${value}`), ...(row.wrote_more ? [`and ${row.wrote_more} more`] : []), ...(row.interpreter_changes ? [`and ${countText(row.interpreter_changes, 'value')} that the interpreter keeps for itself`] : [])].join('\n');
      node.addEventListener('click', () => go(index));
      return node;
    }

    function go(to) {
      if (!machine) return;
      step = Math.max(0, Math.min(machine.last, to));
      void show();
    }
    /** Reads and shows the step. A newer one ends the reads of the one before. */
    async function show() {
      const asked = ++serial, of = machine;
      input.value = model.number(step); back.disabled = step === 0; on.disabled = step >= machine.last;
      against.set(compare); against.buttons.get('pin').disabled = pin === null;
      against.buttons.get('pin').textContent = pin === null ? 'Pinned step' : `Step ${model.number(pin)}`;
      list.show(step); steps.body.setAttribute('aria-activedescendant', `vs-step-${step}`);
      time.show({step, cell, against: compared()});
      wants?.abort(); wants = new AbortController();
      const {signal} = wants;
      try {
        const many = all.size ? model.MOST_ITEMS : model.ITEMS;
        let next = await of.state(step, compare === 'pin' ? pin : null, many, signal);
        if (compare === 'here' && next.last_here !== null) next = await of.state(step, next.last_here, many, signal);
        if (asked !== serial) return;
        state = next; showState();
        time.show({step, cell, against: compared()}); list.ask();
        void showCell();
      } catch (error) { if (asked === serial) failed(error); }
    }

    /** The instruction that made this state, and the one that runs on it. */
    function showNow() {
      const line = (name, row, news) => {
        const nodes = [el('span', 'vs-bar-name', name)];
        if (row.at !== null) nodes.push(button(`at ${machine.placeWords(row)}`, 'vs-link', () => actions.openProgram(row.at, row.code)));
        if (row.op !== null) nodes.push(el('span', 'vs-op', row.op));
        nodes.push(el('span', 'vs-does', row.does ?? 'changes nothing that is known'));
        if (row.jumped !== null) nodes.push(el('span', 'vs-quiet', row.jumped ? 'jumps' : 'does not jump'));
        const chips = news ? row.wrote : row.reads, shown = chips.slice(0, 2), more = chips.length - shown.length + (news ? row.wrote_more : 0);
        for (const one of shown) nodes.push(pickable(one.cell, one.name, RebVmStatesValues.chip(one.name, one.value, {was: news ? null : undefined, own: one.cell === cell})));
        if (more) nodes.push(el('span', 'vs-quiet', `and ${model.number(more)} more`));
        nodes.push(...checked(row).map(text => { const one = el('span', 'vs-quiet vs-checked', text); one.dataset.sure = String(row.understood); return one; }));
        const node = el('div', 'vs-now-line'); node.append(...nodes); return node;
      };
      now.replaceChildren(...(state.before ? [line('Just ran', state.before, true)] : [line('Just ran', {at: null, op: null, does: 'nothing yet: this is the first step', understood: true, checks: 0, jumped: null, wrote: [], reads: [], wrote_more: 0}, true)]), line('Runs now', state.instruction, false));
    }
    const pickable = (id, name, node) => { node.classList.add('vs-pickable'); node.addEventListener('click', () => select(id, name)); return node; };

    function showState() {
      total.textContent = `of ${model.number(machine.last)}`;
      showNow();
      const values = [], lists = [];
      for (const row of state.rows) (row.items || row.bytes !== undefined ? lists : values).push(row);
      lists.sort((a, b) => (LISTS.indexOf(a.role) + 9) % 9 - (LISTS.indexOf(b.role) + 9) % 9);
      const place = held.body.scrollTop, sections = [];
      const first = row => LISTS.indexOf(row.role) >= 0 && LISTS.indexOf(row.role) < 3;
      sections.push(...lists.filter(first).map(listSection));
      if (values.length) sections.push(section('Single values', null, table(values.map(row => [row, model.roleName(row.role)]))));
      sections.push(...lists.filter(row => !first(row)).map(listSection));
      const other = compared();
      held.head.replaceChildren(el('h3', '', 'What the VM held'), el('span', 'vs-quiet', other === null ? 'at the first step' : `${compare === 'here' && state.last_here === null ? 'it was not here before; ' : ''}new since step ${model.number(other)} is marked`));
      held.head.lastChild.title = held.head.lastChild.textContent;
      if (state.call) held.head.lastChild.prepend('in the call of ', button(`step ${model.number(Math.max(0, state.call.from - 1))}`, 'vs-link', () => go(state.call.from - 1)), '; ');
      held.body.replaceChildren(...sections); held.body.scrollTop = place;
      hereBack.disabled = state.last_here === null; hereOn.disabled = state.instruction.at === null || step >= machine.last;
      showChange();
    }
    function section(name, note, ...nodes) {
      const one = el('section', 'vs-held'), head = el('header', 'vs-held-head');
      head.append(el('h4', '', name)); if (note) head.append(...[note].flat());
      one.append(head, ...nodes);
      return one;
    }
    function listSection(row) {
      const notes = [el('span', 'vs-quiet', `${model.roleName(row.role)}${row.length === undefined ? '' : `, ${countText(row.length, 'item')}`}`)];
      if (row.bytes !== undefined) return section(row.name, notes, hexOf(row));
      const items = row.role === 'stack' ? [...row.items].reverse() : row.items;
      if (row.items_left || all.has(row.id)) {
        const more = button(all.has(row.id) ? 'Show fewer' : `${model.number(row.items_left)} not shown`, 'vs-link', () => { if (all.has(row.id)) all.delete(row.id); else all.add(row.id); void show(); });
        more.title = all.has(row.id) ? 'Show only those that changed last' : `Those that changed last are here. Click for up to ${model.MOST_ITEMS}; “the whole value” reads all of them.`;
        notes.push(more, button('The whole value', 'vs-link', () => select(row.id, row.name)));
      }
      const rows = items.map((item, index) => [item, row.role === 'stack' && index === 0 ? 'top' : '']);
      return section(row.name, notes, items.length ? table(rows, row.name) : el('p', 'vs-pane-note vs-quiet', 'Empty at this step.'));
    }
    /** Rows of values. Below a heading that names their list, each is named by its place
     * alone, which is what tells them apart where there is little room. */
    function table(rows, list = null) {
      const body = el('div', 'vs-held-rows');
      for (const [row, note] of rows) {
        const short = list && row.name.startsWith(`${list}[`) ? row.name.slice(list.length) : row.name;
        const node = el('div', 'vs-cell'), name = button(short, 'vs-cell-name', () => select(row.id, row.name));
        node.dataset.id = row.id; if (row.changed) node.dataset.changed = 'true'; if (row.id === cell) node.dataset.chosen = 'true';
        if (note) name.append(el('small', '', note));
        name.title = row.name; if (short !== row.name) name.setAttribute('aria-label', note ? `${row.name}, ${note}` : row.name);
        const value = el('span', 'vs-cell-value', row.value), was = el('span', 'vs-cell-was', row.changed && row.was !== null ? row.was : '');
        value.title = row.value; if (was.textContent) was.title = `It held ${row.was}`;
        const set = row.set_by === null ? el('span', 'vs-cell-set vs-quiet', 'start') : button(model.number(row.set_by), 'vs-link vs-cell-set', event => { event.stopPropagation(); go(row.set_by); });
        set.title = row.set_by === null ? 'It was there before the first step' : `Set by step ${model.number(row.set_by)}${row.next_change === null ? ', and not again' : `; set next by step ${model.number(row.next_change)}`}`;
        node.append(name, was, value, set);
        node.addEventListener('click', event => { if (!event.target.closest('button')) select(row.id, row.name); });
        body.append(node);
      }
      return body;
    }
    function hexOf(row) {
      const body = el('div', 'vs-hex'), pairs = row.bytes.match(/../g) ?? [];
      for (let at = 0; at < pairs.length; at += 16) { const line = el('div', ''), part = pairs.slice(at, at + 16); line.append(el('span', 'vs-quiet', String(row.from + at)), el('span', '', part.join(' ')), el('span', 'vs-quiet', part.map(pair => { const code = parseInt(pair, 16); return code >= 32 && code < 127 ? String.fromCharCode(code) : '·'; }).join(''))); body.append(line); }
      return body;
    }

    /** The changes of the chosen value before and after this step, when the state names them. */
    const chosenRow = () => { for (const row of state?.rows ?? []) { if (row.id === cell && !row.items) return row; const item = row.items?.find(one => one.id === cell); if (item) return item; } return null; };
    function showChange() {
      const row = chosenRow(), name = cellName || 'the chosen value';
      changeBack.disabled = !cell || row?.set_by === null || step === 0;
      changeOn.disabled = !cell || row?.next_change === null || step >= machine.last;
      changeBack.title = `The change of ${name} before this one (⇧←)`; changeOn.title = `The next change of ${name} (⇧→)`;
    }
    /** The step whose instruction set the chosen value as it was at `at`, or null. */
    async function setBefore(at) {
      const found = itemIn(await machine.state(at, null, all.size ? model.MOST_ITEMS : model.ITEMS), cell);
      if (found) return found.set_by;
      return (await machine.read('/trace', {cell, step: at, limit: 1})).rows[0]?.step ?? null;
    }
    // A step shows the state before its instruction. What an instruction changed is
    // new at the step after it, and that is where these go.
    async function toChange(way) {
      if (!cell || !machine) return;
      const of = machine, row = chosenRow();
      try {
        if (way > 0) {
          const next = row ? row.next_change : (await of.find({writes: cell}, step))?.step ?? null;
          if (of !== machine) return;
          if (next !== null) go(next + 1); else changeOn.disabled = true;
          return;
        }
        let set = row ? row.set_by : await setBefore(step);
        if (set !== null && set + 1 >= step) set = set === 0 ? null : await setBefore(set);
        if (of !== machine) return;
        if (set !== null) go(set + 1); else changeBack.disabled = true;
      } catch (error) { failed(error); }
    }
    const itemIn = (from, id) => { for (const row of from.rows) { if (row.id === id) return row; const item = row.items?.find(one => one.id === id); if (item) return item; } return null; };
    async function toHere() {
      const at = state?.instruction.at, of = machine;
      if (at === null || at === undefined) return;
      try { const next = await of.find({at, code: of.several ? state.instruction.code : null}, step + 1); if (of !== machine) return; if (next) go(next.step); else hereOn.disabled = true; } catch (error) { failed(error); }
    }

    function select(id, name) {
      cell = id; cellName = name ?? id;
      if (!state) { void showCell(); return; }
      for (const node of held.body.querySelectorAll('.vs-cell')) { if (node.dataset.id === id) node.dataset.chosen = 'true'; else delete node.dataset.chosen; }
      time.show({step, cell, against: compared()}); showNow(); showChange(); void showCell();
    }
    async function showCell() {
      const of = machine, id = cell, key = `${id}@${step}:${direction}`;
      if (!id) { selected.head.replaceChildren(el('h3', '', 'One value')); selected.body.replaceChildren(el('p', 'vs-pane-note vs-quiet', 'Choose a value to read all of it and to see where it came from.')); return; }
      if (cellFor === key) return;
      cellFor = key;
      readingCell?.abort(); readingCell = new AbortController();
      const {signal} = readingCell;
      try {
        const value = await of.read('/value', {cell: id, step, limit: VALUE}, signal);
        // A slot in a memory has a number of its own, before the bytes from there on.
        const slot = value.kind === 'bytes' && value.value !== undefined, single = value.kind === 'value' || value.kind === 'text' || slot;
        let trace = null, why = null;
        if (single) try { trace = await of.read('/trace', {cell: id, step, direction, limit: TRACE}, signal); } catch (error) { if (error.name === 'AbortError') throw error; why = error.message; }
        if (cellFor !== key) return;
        // Registers that move with every call of the guest give a place another name.
        cellName = value.name ?? cellName; showChange();
        selected.head.replaceChildren(el('h3', '', cellName), el('span', 'vs-quiet', `at step ${model.number(step)}`));
        const before = /^(.+)\[-(\d+)\]$/.exec(cellName);
        const nodes = slot ? [wholeOf({kind: 'value', value: value.value}, id)] : [wholeOf(value, id)];
        if (value.stands_at) { const {cell: there, name} = value.stands_at, same = el('p', 'vs-quiet', 'The same as '); same.append(button(name, 'vs-link', () => select(there, name)), '.'); nodes[0].prepend(same); }
        if (single) nodes.push(way(trace, why));
        if (before) nodes[0].append(el('p', 'vs-quiet', `${countText(before[2], 'place')} before ${before[1]}[0] of this step.`));
        if (slot) nodes.push(section('The memory from there', null, wholeOf(value, id)));
        selected.body.replaceChildren(...nodes); selected.body.scrollTop = 0;
      } catch (error) { if (error.name !== 'AbortError' && cellFor === key) { cellFor = ''; selected.head.replaceChildren(el('h3', '', cellName)); selected.body.replaceChildren(el('p', 'vs-pane-note vs-quiet', error.message)); } }
    }
    function wholeOf(first, id) {
      const box = el('section', 'vs-whole'), of = machine, asked = step;
      const text = first.text ?? (first.bytes === undefined && !first.items ? first.value : null);
      let end = null;
      const add = value => {
        if (value.items) for (const item of value.items) {
          const row = button('', 'vs-whole-item', () => select(item.cell, item.name)); row.append(el('span', 'vs-cell-name', item.name), el('span', 'vs-cell-value', item.value)); row.title = `${item.name} = ${item.value}`; box.insertBefore(row, end);
        } else if (value.bytes !== undefined) box.insertBefore(hexOf(value), end);
        else if (value.text !== undefined) box.insertBefore(el('span', 'vs-whole-text', value.text), end);
      };
      if (text !== null && first.text === undefined) {
        box.append(el('p', 'vs-whole-value', text));
        // Above 2^53 the digits of a number are rounded, and so are the bits they give.
        if (/^\d{2,16}$/.test(text) && Number.isSafeInteger(Number(text))) box.append(el('p', 'vs-quiet', `0x${Number(text).toString(16)}`));
      } else {
        box.append(el('p', 'vs-quiet', `${first.is ?? {text: 'Text', bytes: 'Memory', object: 'Object'}[first.kind] ?? 'List'}, ${first.total === undefined ? '' : countText(first.total, first.kind === 'text' ? 'character' : first.kind === 'bytes' ? 'byte' : 'item')}`));
        const more = next => { end?.remove(); end = null; if (next === null || next === undefined) return; end = button('Show more', 'vs-more', async () => { try { const page = await of.read('/value', {cell: id, step: asked, offset: next, limit: VALUE * 4}); if (!box.isConnected) return; add(page); more(page.next); } catch (error) { failed(error); } }); box.append(end); };
        add(first); more(first.next);
      }
      return box;
    }
    function way(trace, why) {
      const box = el('section', 'vs-way'), turn = choice('Follow the value', [['back', 'Where it came from'], ['forward', 'Where it goes']], key => { direction = key; cellFor = ''; void showCell(); });
      turn.set(direction); box.append(turn.root);
      if (!trace) { box.append(el('p', 'vs-pane-note vs-quiet', why ?? 'It cannot be followed.')); return box; }
      const rows = el('ol', 'vs-way-rows');
      for (const row of trace.rows) {
        const entry = el('li'), node = button('', 'vs-way-row', () => { if (row.step === null) return; if (row.cell) { cell = row.cell; cellName = row.name; } go(row.step); });
        node.style.setProperty('--depth', String(Math.min(10, direction === 'back' ? row.depth : 0)));
        node.disabled = row.step === null;
        node.append(el('span', 'vs-num vs-quiet', row.step === null ? 'start' : model.number(row.step)));
        if (direction === 'back') node.append(el('span', 'vs-does', row.end === 'start' || !row.does ? row.name : row.does), el('span', 'vs-way-value', row.value));
        else node.append(el('span', 'vs-does', row.does ?? 'read it'), el('span', 'vs-way-value', row.wrote.map(({name, value}) => `${name} = ${value}`).join(', ')));
        if (row.end) entry.append(node, el('span', 'vs-way-end', ENDS[row.end] ?? row.end)); else entry.append(node);
        node.title = row.name ? `${row.name} = ${row.value}` : row.does ?? '';
        rows.append(entry);
      }
      box.append(rows);
      const last = direction === 'forward' ? trace.written_over_by === null || trace.written_over_by === undefined ? '' : `Written over by step ${model.number(trace.written_over_by)}.` : trace.unfinished ? `${countText(trace.unfinished, 'value')} not followed further.` : '';
      if (!trace.rows.length) box.append(el('p', 'vs-pane-note vs-quiet', direction === 'forward' ? 'No instruction whose rule is known reads it.' : 'It was there before the first step.'));
      if (last) box.append(el('p', 'vs-pane-note vs-quiet', last));
      if (trace.steps_unread) {
        const more = el('p', 'vs-pane-note vs-quiet', `${countText(trace.steps_unread, 'step')} on the way ${countWord(trace.steps_unread, 'is', 'are')} not understood and may use it too, the first at `);
        more.append(button(model.number(trace.first_unread), 'vs-link', () => go(trace.first_unread)), '.'); box.append(more);
      }
      return box;
    }

    async function copyState() {
      try {
        const full = await machine.state(step, compared(), model.MOST_ITEMS), values = {};
        for (const row of full.rows) values[row.name] = row.items ? {role: row.role, length: row.length, ...(row.items_left ? {items_left_out: row.items_left} : {}), items: Object.fromEntries(row.items.map(item => [item.name, item.value]))} : {role: row.role, ...(row.bytes === undefined ? {value: row.value} : {from: row.from, bytes: row.bytes})};
        await navigator.clipboard.writeText(JSON.stringify({replay: machine.replay, site: machine.site, step, ...(machine.several ? {program: full.instruction.code} : {}), at: full.instruction.at, operation: full.instruction.op, does: full.instruction.does, values}, null, 2));
        copy.textContent = 'Copied'; setTimeout(() => { copy.textContent = 'Copy state'; }, 1500);
      } catch (error) { failed(error); }
    }

    root.addEventListener('keydown', event => {
      if (!machine || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.target.closest?.('input, select, textarea')) return;
      const way = {ArrowLeft: -1, ArrowRight: 1}[event.key];
      if (way) { event.preventDefault(); if (event.shiftKey) void toChange(way); else go(step + way); return; }
      if (steps.body === event.target) {
        const room = list.room - 2, to = {ArrowDown: step + 1, ArrowUp: step - 1, PageDown: step + room, PageUp: step - room, Home: 0, End: machine.last}[event.key];
        if (to !== undefined) { event.preventDefault(); go(to); }
      } else if (held.one.contains(event.target) && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
        const rows = [...held.body.querySelectorAll('.vs-cell')], at = rows.findIndex(row => row.dataset.id === cell), next = rows[at < 0 ? 0 : at + (event.key === 'ArrowDown' ? 1 : -1)];
        if (next) { event.preventDefault(); select(next.dataset.id, next.querySelector('.vs-cell-name').title); next.scrollIntoView({block: 'nearest'}); }
      }
    });

    return {
      open(next) {
        machine = next; step = 0; pin = null; compare = 'before'; state = null; cell = null; cellName = ''; cellFor = ''; all = new Set(); direction = 'back'; serial++;
        held.body.replaceChildren(); selected.body.replaceChildren(); now.replaceChildren();
        root.style.setProperty('--step-width', stepWidth(machine.steps));
        list.set(machine.steps); time.open(machine);
        // What the program sets first is as good a value as any to start with.
        const of = machine;
        void of.have(0, 0).then(() => { for (let at = 0; of === machine && !cell && of.step(at); at++) { const [first] = of.step(at).wrote; if (first) select(first.cell, first.name); } }).catch(failed);
        void show();
      },
      go(to, id, name) { if (id) { cell = id; cellName = name ?? machine.role(id)?.name ?? id; } go(to); },
      get step() { return step; }, ask: () => { list.ask(); time.ask(); },
    };
  }
  return {mount};
})();
