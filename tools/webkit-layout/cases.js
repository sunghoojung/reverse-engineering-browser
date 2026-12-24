// The cases of check-webkit-layout.mjs. They run inside the UI, in the view of
// host.swift, after ../origin-trace-rendered-ui/probes.js, and judge the layout
// by the same probes as the rendered tests. Each case answers the faults it
// found, in words, and what it looked at.
const layoutHost = webkit.messageHandlers.layout;
const probe = window.__rebUiProbe;
const all = (selector, root = document) => [...root.querySelectorAll(selector)];
const one = selector => document.querySelector(selector);
const pause = ms => new Promise(done => setTimeout(done, ms));
const frame = () => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));

const until = async (condition, what, ms = 30000) => {
  for (const end = performance.now() + ms; ;) {
    const value = condition();
    if (value) return value;
    if (performance.now() > end) throw Error(`Timed out: ${what}`);
    await pause(50);
  }
};
const resize = async (width, height) => { await layoutHost.postMessage({size: [width, height]}); await until(() => innerWidth === width && innerHeight === height, 'resize'); await frame(); };

// Until the page has kept the same boxes and nothing on it is busy.
const settle = async () => {
  let last = '', kept = 0;
  await until(() => {
    const shown = all('#workspace .screen:not([hidden]) *');
    const now = shown.length + shown.slice(0, 400).map(node => { const box = node.getBoundingClientRect(); return `${box.top},${box.height}`; }).join();
    const busy = shown.some(node => node.getAttribute('aria-busy') === 'true');
    kept = now === last && !busy ? kept + 1 : 0; last = now;
    return kept >= 4;
  }, 'the page to settle', 20000).catch(() => null);
  await frame();
};
const show = async name => { showScreen(name); await settle(); };
const screens = () => all('.nav-button[data-screen]').map(button => button.dataset.screen);
const press = (node, key, shiftKey = false) => node.dispatchEvent(new KeyboardEvent('keydown', {key, shiftKey, bubbles: true, cancelable: true}));

// The tools and the notice of the Flow graph lie over its canvas by design.
const flaws = root => [...probe.layoutIssues(root).issues, ...probe.clippedText(root)].filter(flaw => !flaw.includes('canvas "Flow graph of every recorded stack"'));

// What changes the width of a screen without changing the window.
const dockSteps = () => {
  const divider = one('#pane-divider-xrefs'), toggle = one('#xrefs-toggle');
  return [['with the Cross-references dock', () => toggle.click()],
    ['beside the widest dock', () => { for (let step = 0; step < 12; step += 1) press(divider, 'ArrowLeft', true); }],
    ['beside the dock at its own width', () => press(divider, 'Home')], ['with the dock closed', () => toggle.click()]];
};

const SIZES = [[760, 560], [1180, 679], [1600, 1000]];

const layoutCases = {
  // Every screen and the views within it: nothing covered, cut off or clipped.
  async screens() {
    const faults = [];
    let looks = 0;
    for (const theme of ['dark', 'light']) for (const [width, height] of SIZES) {
      globalThis.RebAppearance.set(theme);
      await resize(width, height);
      const look = async name => {
        await settle(); looks += 1;
        faults.push(...flaws('#workspace > .main').map(flaw => `${width}x${height} ${theme} ${name}: ${flaw}`));
      };
      const each = async (name, buttons) => {
        for (const button of buttons.filter(button => button.getClientRects().length && !button.disabled)) {
          button.click(); await look(`${name}, ${button.textContent.replace(/\s+/g, ' ').trim().slice(0, 40)}`);
        }
      };
      for (const name of screens()) {
        await show(name); await look(name);
        if (name === 'vm') await each(name, [...all('.vm-workspace-switch button'), one('#vm-show-findings')]);
        if (name === 'tools') await each(name, all('#screen-tools .tools-tab'));
        if (name === 'backend') await each(name, all('.backend-map-tabs [role="tab"]'));
        if (name === 'sources') await each(name, all('#source-tree [role="treeitem"][data-artifact-id]').filter((_row, index) => index % 6 === 0).slice(0, 8));
        if (name === 'traffic') {
          all('.request-row')[2]?.click(); await settle();
          await each(name, all('#screen-traffic .inspector-tab'));
        }
      }
    }
    return {faults, looked: `${looks} views`};
  },

  // A screen measures the same after its width changed as when it is laid out
  // afresh at that width. WebKit keeps the old height of a stretched `auto` grid
  // row when its content wraps differently; a `max-content` row does not.
  async widths() {
    const faults = [];
    let changes = 0;
    const boxes = root => all('*', root).filter(node => node.getClientRects().length).map(node => {
      const box = node.getBoundingClientRect();
      return [node, box.top, box.height];
    });
    const steps = dockSteps();
    const judge = async (where, root) => {
      const found = new Set();
      for (let turn = 0; turn < 3; turn += 1) for (const [change, act] of steps) {
        act(); await frame(); await frame(); changes += 1;
        const kept = boxes(root), display = root.style.display;
        root.style.display = 'none'; root.getBoundingClientRect(); root.style.display = display;
        const fresh = new Map(boxes(root).map(box => [box[0], box]));
        const off = kept.find(([node, top, tall]) => fresh.has(node) && (Math.abs(fresh.get(node)[1] - top) > 1.5 || Math.abs(fresh.get(node)[2] - tall) > 1.5));
        if (off) {
          const [, top, tall] = fresh.get(off[0]);
          found.add(`${where} ${change}: ${probe.describe(off[0])} is ${Math.round(off[2])} px high at ${Math.round(off[1])}, and ${Math.round(tall)} px at ${Math.round(top)} when laid out afresh`);
        }
        await frame();
      }
      faults.push(...found);
    };
    for (const [width, height] of SIZES.slice(1)) {
      await resize(width, height);
      for (const name of screens()) {
        await show(name);
        // The views of these two screens have grids of their own.
        const views = name === 'tools' ? all('#screen-tools .tools-tab') : name === 'vm' ? all('.vm-workspace-switch button').reverse() : [null];
        for (const view of views) {
          if (view) { view.click(); await settle(); }
          await judge(`${width}x${height} ${name}${view ? `, ${view.textContent.trim()},` : ''}`, one(`#screen-${name}`));
        }
      }
    }
    return {faults, looked: `${changes} width changes`};
  },

  // The state panel of VM Live fixture is as high as its tables, with the
  // scrollbar each of them has in a column narrower than it, at once after the
  // width changed and as the view is shown.
  async 'vm-live'() {
    const faults = new Set();
    let looks = 0;
    const root = one('#screen-vm');
    const judge = where => {
      looks += 1;
      const panel = all('.owned-vm-debugger-state-panel').find(node => node.getClientRects().length);
      const foot = panel.getBoundingClientRect().bottom, end = Math.max(...[...panel.children].map(node => node.getBoundingClientRect().bottom));
      if (Math.abs(foot - end) > 1.5) faults.add(`${where}: the state panel ends ${Math.round(Math.abs(foot - end))} px ${foot < end ? 'above' : 'below'} the end of its tables`);
    };
    for (const [width, height] of SIZES) {
      await resize(width, height);
      await show('vm'); one('#vm-show-owned').click(); await frame();
      judge(`${width}x${height} as it is shown`);
      await settle();
      for (let turn = 0; turn < 2; turn += 1) for (const [change, act] of dockSteps()) {
        act(); await frame(); await frame();
        judge(`${width}x${height} ${change}`);
        const display = root.style.display;
        root.style.display = 'none'; root.getBoundingClientRect(); root.style.display = display;
        judge(`${width}x${height} ${change}, laid out afresh`);
        await frame();
      }
    }
    return {faults: [...faults], looked: `${looks} layouts`};
  },

  // The last Traffic rows, chosen in a list scrolled to its end: the inspector
  // opens and the status line can wrap, and the chosen row stays whole.
  async 'traffic-end'() {
    const faults = [];
    let looks = 0;
    await show('traffic');
    const list = one('#request-rows'), close = one('#request-detail-close');
    for (const [width, height] of [...SIZES, [1280, 720], [1440, 900]]) {
      await resize(width, height);
      for (const back of [1, 2, 3]) {
        if (close.getClientRects().length) { close.click(); await settle(); }
        for (let turn = 0; turn < 3; turn += 1) { list.scrollTop = list.scrollHeight; await settle(); }
        const id = all('.request-row', list).at(-back).dataset.requestId, was = list.clientHeight;
        all('.request-row', list).at(-back).click();
        await settle(); looks += 1;
        const row = all('.request-row', list).find(node => node.dataset.requestId === id);
        const top = list.getBoundingClientRect().top + list.clientTop, foot = top + list.clientHeight;
        const shown = row ? Math.min(foot, row.getBoundingClientRect().bottom) - Math.max(top, row.getBoundingClientRect().top) : 0;
        if (!row || shown < row.offsetHeight - 1) faults.push(`${width}x${height}: ${Math.max(0, Math.round(shown))} of ${row?.offsetHeight ?? 28} px of the row ${back} from the end show once it is chosen (the list went from ${was} to ${list.clientHeight} px)`);
      }
    }
    return {faults, looked: `${looks} rows chosen`};
  },

  // Every screen in the least height the Console leaves it.
  async console() {
    const faults = [];
    let looks = 0;
    const main = one('#workspace > .main'), divider = one('#pane-divider-native-console');
    one('#native-console-toggle').click();
    await until(() => !one('#native-console-panel').hidden, 'the Console to open');
    for (const [width, height] of SIZES) {
      await resize(width, height);
      for (let step = 0; step < 40 && main.getBoundingClientRect().height > 247; step += 1) { press(divider, 'ArrowUp', true); await frame(); }
      const left = Math.round(main.getBoundingClientRect().height);
      if (left !== 246) faults.push(`${width}x${height}: the tallest Console leaves the workspace ${left} px, not 246`);
      for (const name of screens()) {
        await show(name); looks += 1;
        faults.push(...flaws('#workspace > .main').map(flaw => `${width}x${height} beside the tallest Console, ${name}: ${flaw}`));
      }
    }
    return {faults, looked: `${looks} views`};
  },

  // A long list of WebSocket messages: the message chosen by key is in view
  // though the pane it opens takes room from the list, and wherever the message
  // has the whole tab the list under it is not drawn.
  async messages() {
    const faults = [];
    let looks = 0;
    await show('traffic');
    one('#screen-traffic .type-filter[data-filter="socket"]').click();
    for (const [width, height] of SIZES) {
      await resize(width, height);
      for (const name of ['chat', 'disk', 'beacon', 'ticks']) {
        (await until(() => all('#screen-traffic .request-row').find(row => row.innerText.includes(name)), `the ${name} connection`)).click();
        await settle();
        one('#inspector-tab-messages').click();
        await settle(); looks += 1;
        faults.push(...flaws('#screen-traffic .detail-pane').map(flaw => `${width}x${height} ${name}: ${flaw}`));
      }
      const list = await until(() => one('.traffic-message-rows [data-direction]')?.closest('.traffic-message-rows'), 'the messages');
      const judge = where => {
        const row = one('.traffic-message-rows [aria-selected="true"]'), view = list.getBoundingClientRect(), box = row?.getBoundingClientRect();
        looks += 1;
        if (!row) faults.push(`${where}: the chosen row is not drawn`);
        else if (box.top < view.top - 1 || box.bottom > view.bottom + 1) faults.push(`${where}: the chosen row ${row.dataset.index} is not in view`);
        faults.push(...flaws('#screen-traffic .detail-pane').map(flaw => `${where}: ${flaw}`));
        return row?.dataset.index;
      };
      for (const [key, index] of [['End', '499'], ['Home', '0'], ['PageDown'], ['End', '499']]) {
        const where = `${width}x${height} ticks after ${key}`;
        press(list, key);
        await until(() => one('.traffic-message .traffic-response-code'), 'the message');
        await settle();
        const chosen = judge(where);
        if (index && chosen !== index) faults.push(`${where}: row ${chosen} is chosen`);
        if (key !== 'PageDown') { press(list, 'Escape'); await settle(); }
      }
      press(list, 'End');
      await settle();
      for (const lower of [60, 0]) { await resize(width, height - lower); await settle(); judge(`${width}x${height} ticks, ${lower} px lower`); }
      press(list, 'Escape');
    }
    return {faults, looked: `${looks} views`};
  },

  // The VM findings with one, two and many strong rows, at every window height:
  // no row's middle is under something else, the folded list ends on a whole
  // row, and the selected row is in view after the fold changes.
  async 'vm-fold'() {
    const faults = new Set();
    let looks = 0;
    await show('vm');
    await until(() => one('.vm-weak-toggle'), 'the weak findings line');
    await settle();
    const found = vmVisibleFindings(state), groups = vmFindingGroups(found, state.vmOpcodeWorkspace);
    const box = node => node.getBoundingClientRect();
    const scrollers = row => [row.parentElement, elements.vmList].filter(node => /(auto|scroll|hidden)/.test(getComputedStyle(node).overflowY));
    // The part of a row its lists let through.
    const shownPart = row => scrollers(row).reduce(([top, bottom], node) => {
      const edge = box(node).top + node.clientTop;
      return [Math.max(top, edge), Math.min(bottom, edge + node.clientHeight)];
    }, [box(row).top, box(row).bottom]);
    const whole = row => { const [top, bottom] = shownPart(row); return bottom - top >= box(row).height - 1; };
    const look = where => {
      looks += 1;
      const rows = all('#vm-list .vm-row'), toggle = one('.vm-weak-toggle');
      for (const node of [...rows, toggle]) {
        const [top, bottom] = shownPart(node), middle = (top + bottom) / 2;
        if (bottom - top < 2) continue; // Nearly scrolled out, as in probes.js.
        const hit = document.elementFromPoint((box(node).left + box(node).right) / 2, middle);
        if (!node.contains(hit)) faults.add(`${where}: ${probe.describe(node)} shows ${Math.round((bottom - top) * 10) / 10} px whose middle is under ${probe.describe(hit)}`);
      }
      for (const flaw of flaws('#vm-analysis-tree')) faults.add(`${where}: ${flaw}`);
      return {rows, toggle, selected: rows.find(row => row.getAttribute('aria-selected') === 'true')};
    };
    const folded = where => {
      const {rows, toggle, selected} = look(where);
      // A compact pane holds two rows, and the line scrolls with them.
      if (!compact.matches && !whole(toggle)) faults.add(`${where}: the weak findings line is not in view`);
      if (!selected || !whole(selected)) faults.add(`${where}: the selected row is not in view`);
      for (const row of rows) {
        const [top, bottom] = shownPart(row);
        if (bottom - top >= 0.5 && box(row).bottom > bottom + 1) faults.add(`${where}: the list ends inside ${probe.describe(row)}, ${Math.round(bottom - top)} of ${Math.round(box(row).height)} px`);
      }
    };
    const refresh = vmVisibleFindings, compact = matchMedia('(max-width: 900px), (max-height: 650px)');
    try {
      for (const count of [1, 2, groups.strong.length]) {
        const kept = [...groups.strong.slice(0, count), ...groups.weak].flatMap(group => group.findings);
        vmVisibleFindings = () => kept;
        for (const [width, low, high, step] of [[760, 560, 790, 23], [1180, 560, 800, 3], [1600, 900, 1000, 7]]) {
          state.vmFindings = kept; state.selectedVmFindingId = null; state.vmWeakShown = null; renderVmLab();
          for (let height = low; height <= high; height += step) {
            await resize(width, height);
            const where = `${width}x${height}, ${count} strong`;
            folded(where);
            if ((height - low) % (step * 6)) continue;
            // Wherever the strong rows are scrolled to, the line covers none.
            const list = one('#vm-list .vm-list-rows');
            for (let at = 0; at < 80; at += 7) { list.scrollTop = at; await frame(); look(`${where}, scrolled by ${at}`); }
            // The last strong rows are the ones the fold can leave out of view.
            for (const pick of new Set([0, count >> 1, count - 1])) {
              all('#vm-list .vm-row')[pick].click(); await frame();
              const chosen = state.selectedVmFindingId;
              if (!whole(look(`${where}, row ${pick + 1} chosen`).selected)) faults.add(`${where}: row ${pick + 1} is not in view after it was chosen`);
              one('.vm-weak-toggle').click(); await frame();
              const open = look(`${where}, row ${pick + 1}, fold open`), weak = open.rows[count];
              if (!whole(document.activeElement)) faults.add(`${where}: opening the fold leaves the keyboard out of view`);
              if (!whole(open.toggle)) faults.add(`${where}: opening the fold leaves its line out of view`);
              if (!whole(weak)) faults.add(`${where}: opening the fold shows no whole weak row`);
              const room = box(weak).bottom - box(open.selected).top <= elements.vmList.clientHeight + 1;
              if (room && !whole(open.selected)) faults.add(`${where}: opening the fold hides the selected row ${pick + 1}, though it fits`);
              // Folding from the end of the weak rows, and with one of them open.
              all('#vm-list .vm-row').at(-1).scrollIntoView({block: 'nearest'}); await frame();
              if (pick) { all('#vm-list .vm-row').at(-1).click(); await frame(); look(`${where}, last weak row chosen`); }
              one('.vm-weak-toggle').click(); await frame();
              const closed = look(`${where}, row ${pick + 1}, fold closed`);
              if (!closed.selected || !whole(closed.selected)) faults.add(`${where}: the selected row is not in view after folding from ${pick ? 'a chosen weak row' : `row ${pick + 1}`}`);
              if (!elements.vmList.contains(document.activeElement) || !whole(document.activeElement)) faults.add(`${where}: folding leaves the keyboard out of view`);
              if (!pick && state.selectedVmFindingId !== chosen) faults.add(`${where}: folding changed the chosen finding`);
              all('#vm-list .vm-row')[0].click(); await frame();
            }
          }
        }
      }
    } finally { vmVisibleFindings = refresh; }
    return {faults: [...faults], looked: `${looks} lists`};
  },

  // The states of a guest VM with slot numbers of three digits and long values, as
  // the backend would serve them: at every step each slot can be told from the next,
  // and both ways to follow a value are whole.
  async 'vm-states'() {
    const faults = [], asked = window.fetch, STEPS = 24000;
    let looks = 0;
    const slot = (list, nth, step) => ({id: `4@${4096 + nth * 8}`, name: `${list}[${nth}]`, value: String(3987654321 - nth * step), changed: nth % 3 === 0, was: String(1234567890 + nth), set_by: step ? step - 1 : null, next_change: step + 4});
    const row = step => ({step, code: 0, at: 1100 + step % 40 * 4, op: '17', does: `registers[161] = registers[162] + registers[${160 + step % 9}]`, understood: true, checks: 900, wrote: [{cell: '4@5384', name: 'registers[161]', value: '3987654321'}],
      wrote_more: 0, interpreter_changes: 2, reads: [{cell: '4@5392', name: 'registers[162]', value: '-2147483648'}], went_to: null, jumped: null, depth: 0, stream_word: step, stream_bits: 0});
    const role = (id, name, what, more) => ({id, name, role: what, sure: 'strong', why: 'The instruction names the slot that changes.', ...more});
    const ROLES = [role('2', 'pc', 'position', {holds: 'value'}), role('4', 'memory', 'program', {holds: 'bytes', from: 1024, length: 900}),
      role('slots0', 'registers', 'registers', {holds: 'slots', from: 4096, slot_bytes: 8, length: 200}), role('slots1', 'variables', 'variables', {holds: 'slots', from: 9000, slot_bytes: 8, length: 60})];
    const replay = {number: 3, recorded_stream: 1, derived: true, verdict: 'matched', agreed_to_word: 90210};
    const dispatcher = {form: 'br_table', executions: STEPS, handlers: 41, kind: 'wasm', function: 7, id: 2, module_sha256: 'ab', offset: 1204, source_position: null, source_range: null};
    const answers = {
      '': () => ({tools: {ready: true, missing: null, browser_global: true, worker_global: true, other_build: null}, recording: 'ready', job: null, replays: [{replay, states_bytes: 9000, sites: [{site: 0, language: 'webassembly', found: true, offset: 1204, steps: STEPS, followed: STEPS, left_out: 0, most_steps: null, problem: null, dispatcher, verdict: 'vm', sure: 'strong', note: '', sha256: 'ab'}]}]}),
      '/machine': () => ({language: 'webassembly', steps: STEPS, dispatcher: {sha256: 'ab', paused_at: 1204}, whole: true, left_out: 0, verdict: 'vm', sure: 'strong', note: null, looked_at: {from: 0, steps: 4096}, sealed: false, position: '2', operation_offset: 0, other_offset: null, passed_over: null, codes: [],
        roles: ROLES, constants: [], operations: {total: 41, known: 39, places: 40, steps_unread: 12, rows: [{op: '17', does: row(0).does, runs: 9000, places: 12, first_step: 0}]}}),
      '/steps': q => { const from = Number(q.get('step') ?? 0), to = Math.min(STEPS, from + Number(q.get('limit') ?? 100)); return {total_steps: STEPS, rows: Array.from({length: to - from}, (_, nth) => row(from + nth)), next_step: to < STEPS ? to : null}; },
      '/program': () => ({code: 0, codes: 1, total: 1, next_at: null, rows: [{at: 1100, op: '17', does: row(0).does, runs: 9000, first_step: 0, next: [1104], more_next: false}]}),
      '/at': q => { const step = Number(q.get('step')); return {step, steps: STEPS, compared_with: Math.max(0, step - 1), instruction: row(step), before: step ? row(step - 1) : null, last_here: step >= 40 ? step - 40 : null, call: null,
        rows: [{...slot('pc', 0, step), id: '2', name: 'pc', role: 'position'}, ...[['slots0', 'registers', 'registers', 200, 157], ['slots1', 'variables', 'variables', 60, -28]].map(([id, name, what, length, first]) => ({id, name, role: what, length, items_left: length - 12, top: null, items: Array.from({length: 12}, (_, nth) => slot(name, first + nth, step))}))]}; },
      '/value': q => ({cell: q.get('cell'), step: Number(q.get('step')), kind: 'bytes', name: 'registers[161]', value: '3987654321', bytes: '1a'.repeat(64), from: 5384, total: 65536, next: 5448}),
      '/trace': q => ({of: {cell: q.get('cell'), step: 9, name: 'registers[161]', value: '3987654321'}, direction: 'back', unfinished: 0, rows: [{node: 0, depth: 0, step: 7, code: 0, at: 1100, cell: '4@5384', name: 'registers[161]', value: '3987654321', sure: true, does: row(0).does, from: [], end: null}]}),
      '/pictures': q => ({from: 0, to: STEPS - 1, columns: Number(q.get('columns')), rows: q.get('cells').split(',').map(id => ({id, name: id, kind: 'line', low: [], high: []}))}),
    };
    window.fetch = (url, more) => {
      const at = new URL(url, location.href), path = at.pathname.replace('/api/recording/states', '');
      if (path === at.pathname || !answers[path]) return asked(url, more);
      return Promise.resolve(new Response(JSON.stringify({schema: 'vm-states-v1', replay, site: 0, ...answers[path](at.searchParams)}), {headers: {'content-type': 'application/json'}}));
    };
    const root = one('#vm-states-workspace'), button = name => all('button', root).find(node => node.getClientRects().length && node.textContent.trim() === name);
    try {
      await show('vm'); one('#vm-show-states').click();
      await until(() => button('Steps') && !button('Steps').disabled, 'the VM');
      for (const theme of ['dark', 'light']) for (const [width, height] of [...SIZES, [1180, 790], [900, 640]]) {
        globalThis.RebAppearance.set(theme); await resize(width, height);
        for (const view of ['Values', 'Program', 'Steps']) {
          button(view).click(); await settle(); looks += 1;
          faults.push(...flaws('#vm-states-workspace').map(flaw => `${width}x${height} ${theme} ${view}: ${flaw}`));
        }
        const names = await until(() => { const found = all('.vs-cell-name', root).filter(node => node.getClientRects().length); return found.length > 12 && found; }, 'the slots');
        const cut = names.filter(node => node.scrollWidth > node.clientWidth);
        if (cut.length) faults.push(`${width}x${height} ${theme}: ${cut.length} names of slots are cut off, as "${cut[0].title}" to ${cut[0].clientWidth} of ${cut[0].scrollWidth} px`);
        const pane = one('.vs-pane-value .vs-pane-body').getBoundingClientRect(), ways = await until(() => { const found = all('.vs-way > .vs-choice button', root); return found.length === 2 && found; }, 'the ways to follow a value');
        for (const way of ways) if (way.getBoundingClientRect().right > pane.right || way.scrollWidth > way.clientWidth) faults.push(`${width}x${height} ${theme}: "${way.textContent}" is cut off`);
      }
    } finally { window.fetch = asked; }
    return {faults, looked: `${looks} views`};
  }
};

await until(() => typeof showScreen === 'function' && all('.request-row').length > 0, 'Traffic to list requests', 60000);
