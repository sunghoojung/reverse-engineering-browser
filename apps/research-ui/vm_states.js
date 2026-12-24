/* The States workspace of the VM screen: what a guest VM of the page held at every
 * step of its run (docs/product/vm-states-v1.md). It starts the job that finds the
 * VMs of an ended session and replays their steps, only on the click that says so,
 * and shows the values, the program and the steps of the one that is chosen. */
const RebVmStates = (() => {
  const {el, button, choice} = RebVmStatesDraw;
  const model = RebVmStatesModel;
  const VIEWS = [['values', 'Values'], ['program', 'Program'], ['steps', 'Steps']];

  function mount(root) {
    root.classList.add('vs-root');
    const top = el('header', 'vs-top'), picker = el('select', 'vs-picker'), facts = el('span', 'vs-facts'), blank = el('div', 'vs-blank');
    const views = choice('View', VIEWS, key => show(key)), again = button('Find again', 'secondary-button', () => { asking = 'find'; draw(); });
    const trust = el('span', 'vs-trust'), verdict = el('p', 'vs-verdict'), ended = el('div', 'vs-ended'), strip = el('div', 'vs-strip'), notice = el('p', 'vs-notice'), told = el('p', 'vs-told');
    picker.setAttribute('aria-label', 'Guest VM');
    verdict.setAttribute('role', 'status'); ended.setAttribute('role', 'status'); notice.setAttribute('role', 'alert'); notice.hidden = true; told.setAttribute('role', 'status');
    blank.setAttribute('role', 'region'); blank.setAttribute('aria-label', 'Finding the VMs');
    top.append(picker, facts, trust, views.root, again);
    const panels = Object.fromEntries(VIEWS.map(([key, name]) => { const one = el('div', 'vs-view'); one.setAttribute('role', 'region'); one.setAttribute('aria-label', name); one.hidden = true; return [key, one]; }));
    root.replaceChildren(top, ended, verdict, strip, notice, blank, ...Object.values(panels), told);

    let visible = false, states = null, machines = [], machine = null, view = 'values', asking = null, following = null, choosing = 0, loading = false, picked = null, hidden = null;
    // The VM that is being read, and the job whose end was shown last.
    let reading = null, shown = null, ran = false, lost = false;
    const failed = error => { notice.textContent = error?.message ?? String(error); notice.hidden = false; };
    const actions = {
      failed,
      // Another position or program has its operation elsewhere.
      choose: chosen => void open(machine.one, {position: chosen.position ?? machine.position, program: chosen.program ?? (chosen.position ? null : machine.program), offset: chosen.offset ?? null}),
      openSteps: (step, id) => { show('steps'); parts.steps.go(step, id, id ? machine.role(id)?.name : undefined); },
      openProgram: (at, code) => { show('program'); if (at !== undefined) void parts.program.show(at, code); },
    };
    const parts = {values: RebVmStatesValues.mount(panels.values, actions), program: RebVmStatesProgram.mount(panels.program, actions), steps: RebVmStatesSteps.mount(panels.steps, actions)};
    const opened = new Set();
    picker.addEventListener('change', () => { const one = machines.find(other => other.key === picker.value); if (one) { picked = one.key; void open(one); } });

    function show(next) {
      view = next; views.set(view);
      for (const [key, panel] of Object.entries(panels)) panel.hidden = !machine || asking !== null || key !== view;
      if (!machine || !visible || asking !== null) return;
      // A part reads nothing before it is looked at.
      if (!opened.has(view)) { opened.add(view); void parts[view].open(machine); } else (parts[view].ask ?? parts[view].redraw)();
    }

    /** Opens one VM, read as `chosen` says when the search named the wrong values. */
    async function open(one, chosen = {}) {
      const asked = ++choosing, next = new model.Machine(one.replay, one.site, chosen);
      next.one = one; notice.hidden = true;
      if (!machine || asking !== null) { reading = one; draw(); }
      try {
        await next.open();
        if (asked !== choosing) return;
        machine?.close(); machine = next; opened.clear(); asking = null; reading = null; draw();
      } catch (error) { if (asked === choosing && error.name !== 'AbortError') { failed(error); if (reading) { reading = null; draw(); } } }
    }

    /** Reads which replays there are and what the job does. */
    async function refresh() {
      const next = await model.list();
      states = next; machines = model.machinesOf(next);
      const running = next.job?.running === true;
      if (running) { void follow(); draw(); return; }
      // A job can end while another tab is looked at: what it found is new all the same.
      if (next.job && next.job.id !== shown) { shown = next.job.id; if (next.job.outcome === 'followed') picked = null; }
      const wanted = machines.find(other => other.key === picked) ?? model.firstOf(machines, next.job);
      if (machine && (!wanted || wanted.key !== machine.one.key)) { choosing++; machine.close(); machine = null; opened.clear(); }
      if (wanted && !machine) await open(wanted); else draw();
    }
    /** Follows the job until it ends. One at a time. A backend that does not answer is
     * asked again, less and less often, for the job goes on without this screen. */
    function follow() {
      following ??= (async () => {
        let tries = 0;
        while (visible && states?.job?.running) {
          await new Promise(resolve => setTimeout(resolve, Math.min(400 * 2 ** Math.max(0, tries - 3), 5000)));
          if (!visible) break;
          try { states = await model.list(); if (tries > 3) notice.hidden = true; tries = 0; drawJob(); }
          catch (error) { if (++tries === 4) failed(new Error(`How far it is cannot be read, and is asked for again: ${error?.message ?? error}`)); }
        }
      })().finally(() => { following = null; if (visible && states && !states.job?.running) { asking = null; void refresh().catch(failed); } });
      return following;
    }
    async function start(more) {
      notice.hidden = true; loading = true; draw();
      try { const answer = await model.start(more); states = {...states, job: answer.job}; if (machine) picked = machine.one.key; machine?.close(); machine = null; choosing++; opened.clear(); asking = null; }
      catch (error) { failed(error); }
      loading = false; draw();
      if (states?.job?.running) void follow();
    }

    function draw() {
      const running = states?.job?.running === true, there = machine !== null && !running && asking === null && !reading;
      const holder = document.activeElement ?? null, inside = () => Boolean(document.activeElement) && root.contains(document.activeElement);
      // The keyboard was here, and is nowhere else now.
      const focused = inside() || lost && (!holder || holder === document.body);
      top.hidden = !there;
      drawPicker();
      blank.hidden = there; if (!there) verdict.hidden = strip.hidden = ended.hidden = true;
      if (there) drawMachine(); else drawBlank();
      show(view);
      // The end of a job is read out, and the keyboard stays here when its button went.
      if (ran && !running && !reading) { ran = false; told.textContent = there ? `The states of ${machine.one.name} are here.` : blank.querySelector('h2')?.textContent ?? ''; }
      lost = focused && !inside() && Boolean(reading);
      if (focused && !reading && !inside()) (there ? picker : blank.querySelector('button:not([disabled])') ?? blank.querySelector('h2'))?.focus({preventScroll: true});
    }
    function drawPicker() {
      const nodes = [], real = machines.filter(one => one.vm), other = machines.filter(one => !one.vm), several = new Set(machines.map(one => one.replay)).size > 1;
      const option = one => { const node = el('option', '', `${one.name}${several ? `, replay ${one.replay}` : ''}`); node.value = one.key; return node; };
      nodes.push(...real.map(option));
      if (other.length) { const group = el('optgroup'); group.label = 'Looked at, no VM'; group.append(...other.map(option)); nodes.push(group); }
      picker.replaceChildren(...nodes); if (machine) picker.value = machine.one.key;
    }
    /** Follows every step of one place, whatever a search says of it. */
    const followPlace = (stream, d) => void start({...(stream === null ? {} : {stream}), dispatcher: {kind: d.kind, id: d.id, offset: d.offset, ...(d.function === null ? {} : {function: d.function})}});
    const keepAll = () => { const {stream, dispatcher} = machine.one; return dispatcher ? [button('Keep every step', 'vs-link', () => followPlace(stream, dispatcher))] : []; };
    /** How the last job ended, when that is not the VM that is shown. */
    function drawEnded() {
      const {job} = states, own = job?.replay === machine.one.replay;
      const said = job && job.id !== hidden ? model.outcomeOf(job, own) : null;
      ended.hidden = !said; if (!said) return false;
      const nodes = [el('p', '', [said, ...(own && job.outcome !== 'failed' ? [] : model.unsearched(job))].join(' '))];
      if (own) nodes.push(...keepAll()); else if (job.looked_at.length) nodes.push(button('What it looked at', 'vs-link', () => { asking = 'looked'; draw(); }));
      nodes.push(button('Hide', 'vs-link', () => { hidden = job.id; draw(); picker.focus({preventScroll: true}); }));
      ended.replaceChildren(...nodes);
      return own;
    }
    function drawMachine() {
      const said = drawEnded(), {one} = machine;
      const {info} = machine, of = model.verdictOf(info.replay);
      facts.replaceChildren(el('span', '', countText(info.steps, 'step')));
      if (info.verdict !== 'none') facts.append(el('span', 'vs-facts-more', `, ${model.number(info.operations.known)} of ${countText(info.operations.total, 'instruction')} worked out`));
      // What matches is said beside the VM; what does not takes a line of its own.
      const good = of.tone === 'ok';
      trust.hidden = !good; trust.textContent = of.title; trust.title = of.text;
      verdict.hidden = good; verdict.replaceChildren(el('strong', '', of.title), el('span', '', of.text));
      const notes = [];
      if (info.verdict === 'none') notes.push(el('span', '', `This does not look like a VM. ${info.note ?? ''}`));
      else if (info.note) {
        const note = el('span', '', info.note), other = info.other_offset ?? null;
        if (other !== null) note.append(' ', button('Read it the other way', 'vs-link', () => actions.choose({offset: other})));
        notes.push(note);
      }
      if (info.sealed) notes.push(el('span', '', 'The program cannot be read in the memory, so instructions are numbered by the handler that ran.'));
      if (one.cut) {
        if (!said) { const cut = el('span', '', `Only its first ${countText(info.steps, 'step')} are here.`); cut.append(' ', ...keepAll()); notes.push(cut); }
      } else if (!info.whole) notes.push(el('span', '', 'The replay was stopped before its end, so the last steps are missing.'));
      if (info.passed_over) notes.push(el('span', '', `${countText(info.passed_over.places, 'place')} of a kind this version does not know ${countWord(info.passed_over.places, 'was', 'were')} passed over, with ${countText(info.passed_over.changes, 'change')}.`));
      const search = searchOf(one);
      if (search?.outcome === 'followed') notes.push(...model.unsearched(search).map(text => el('span', '', text)));
      if (info.left_out) notes.push(el('span', '', `${countText(info.left_out, 'time')} something was too much to keep at one step.`));
      if (info.operations.steps_unread && info.verdict !== 'none') notes.push(el('span', '', `${countText(info.operations.steps_unread, 'step')} could not be read.`));
      if (machine.position || machine.program || machine.offset !== null) {
        const name = id => machine.role(id)?.name ?? info.constants.find(one => one.id === id)?.name ?? id;
        const parts = [machine.position && `${name(machine.position)} is the position`, machine.program && `${name(machine.program)} is the program`, machine.offset !== null && `the operation stands ${model.offsetWords(machine.offset)}`].filter(Boolean).join(' and ');
        const own = el('span', '', `You said that ${parts}. Everything else was worked out from that.`);
        own.append(' ', button('Undo', 'vs-link', () => void open(machine.one))); notes.push(own);
      }
      strip.replaceChildren(...notes); strip.hidden = !notes.length;
    }

    let jobTitle = null, jobBar = null, jobFacts = null;
    function drawBlank() {
      jobTitle = null;
      const nodes = [], job = states?.job ?? earlier(), running = job?.running === true;
      if (reading) nodes.push(el('h2', '', 'Reading the states'), el('p', 'vs-quiet', `${reading.name}, ${countText(reading.steps, 'step')}`));
      else if (!states) nodes.push(el('h2', '', loading ? 'Looking for the states of a VM' : 'The states could not be read'), ...(loading ? [] : [button('Try again', 'secondary-button', () => void enter())]));
      else if (running) {
        jobTitle = el('h2', '', job.doing); jobBar = el('progress', 'vs-progress'); jobFacts = el('p', 'vs-quiet');
        jobBar.setAttribute('aria-label', 'How far it is');
        nodes.push(jobTitle, jobBar, jobFacts, button('Stop', 'secondary-button', () => void model.stop().catch(failed)));
      } else if (job?.outcome === 'no_machine' && asking !== 'find') {
        nodes.push(el('h2', '', 'No guest VM was found'), el('p', '', 'These places choose between many handlers, but what they work with does not behave like the registers, the stack or the program of a VM.'), lookedAt(job), findAgain(), ...goBack());
      } else if (job?.outcome === 'looked' && asking !== 'find') {
        const of = model.verdictOf(states.replays.at(-1).replay);
        nodes.push(el('h2', '', 'No VM was found at these places'), el('p', '', 'An earlier replay followed them. It does not say what else was looked at, so a VM can still be at another place.'),
          ...(of.tone === 'ok' ? [] : [el('p', 'vs-problem', `${of.title}. ${of.text}`)]), lookedAt(job), findAgain(), ...goBack());
      } else if (job?.outcome === 'failed' && job.looked_at.length && asking !== 'find') {
        nodes.push(el('h2', '', 'The search did not get to its end'), ...problems(job), el('p', '', 'What it looked at before is not a VM:'), lookedAt(job), findAgain(), ...goBack());
      } else if (job?.outcome === 'not_reached' && asking !== 'find') {
        const before = earlier(), why = job.error ?? 'The replay did not come to this place.';
        nodes.push(el('h2', '', 'This place could not be followed'), el('p', 'vs-problem', why), ...(before ? [lookedAt(before)] : []), findAgain());
      } else if (job?.outcome === 'no_dispatcher' && asking !== 'find') {
        nodes.push(el('h2', '', 'No guest VM was found'), el('p', '', 'No place of the recorded code chooses between many handlers, which every VM has to do at each step.'), findAgain(), ...goBack());
      } else if (states.recording === 'none') {
        nodes.push(el('h2', '', 'This session has no recording'), el('p', '', 'To see what a VM held at each step, start a session with Light recording, use the page, and end the session. The page stays close to its own speed; the steps are worked out afterwards.'));
      } else if (states.recording === 'unfinished') {
        nodes.push(el('h2', '', 'End the session first'), el('p', '', 'This session is still being recorded. The VMs are found in the whole recording, after its end.'));
      } else {
        const ready = states.tools.ready;
        nodes.push(el('h2', '', 'See what the VMs of this page held at every step'),
          el('p', '', 'This runs the recorded code of the page again on this computer, offline and shut in, to find the interpreters in it and to keep every value they work with. Nothing is sent and the page is not opened. Only for a page you own or may test.'));
        if (job) nodes.push(...problems(job));
        const go = button('Find the VMs', 'primary-button', () => void start()); go.disabled = !ready || loading; nodes.push(go);
        if (!ready) nodes.push(el('p', 'vs-problem', states.tools.missing));
        // A job that failed for it has said so.
        else if (states.tools.other_build && job?.outcome !== 'failed') nodes.push(el('p', 'vs-problem', states.tools.other_build));
        else if (!states.tools.browser_global) nodes.push(el('p', 'vs-problem', 'The dump of the browser’s global, window.json, is not beside the replay program. The recording of a page cannot be played without it (docs/product/vm-states-v1.md, Setting it up).'));
        nodes.push(...goBack());
      }
      nodes[0].tabIndex = -1; blank.replaceChildren(...nodes); if (running) drawJob();
    }
    /** Why a job came to nothing, a line for each reason. */
    const problems = job => (job.outcome === 'failed' ? (job.error ?? 'The job failed.').split('\n') : job.outcome === 'stopped' ? ['It was stopped.'] : []).map(text => el('p', 'vs-problem', text));
    /** What an earlier search came to, as the replay it left says it, when it found no
     * VM. A replay that says nothing of a search only shows the places it followed. */
    function earlier() {
      const last = states?.replays.at(-1);
      if (!last?.sites.length || machines.some(one => one.vm)) return null;
      const {search} = last, says = ['no_machine', 'failed'].includes(search?.outcome);
      return {error: null, threads: [], not_looked_at: 0, ...search, outcome: says ? search.outcome : 'looked', replay: last.replay.number, stream: last.replay.recorded_stream,
        looked_at: last.sites.map(({site, dispatcher, verdict, note, problem}) => ({site, dispatcher, note: verdict ? note ?? '' : `Nothing is known of this place${problem ? `: ${problem}` : ''}.`}))};
    }
    /** What the search came to that left the replay with the VM that is shown. */
    const searchOf = one => states.job?.replay === one.replay ? states.job : states.replays.find(({replay}) => replay.number === one.replay)?.search;
    /** The way back to what was shown before the question. */
    const goBack = () => asking ? [button('Back', 'secondary-button', () => { asking = null; draw(); })] : [];
    const findAgain = () => button('Look again', 'secondary-button', () => { asking = 'find'; draw(); });
    function drawJob() {
      const {job} = states;
      if (!job?.running || !jobTitle) return;
      // Its phases are read out, and not each number in them.
      const phase = job.doing.replace(/ \(\d+ of \d+\)$/, '');
      ran = true; if (told.textContent !== phase) told.textContent = phase;
      jobTitle.textContent = job.doing;
      if (job.done === null) jobBar.removeAttribute('value'); else jobBar.value = job.done;
      jobFacts.textContent = [`${job.seconds.toFixed(1)} s`, job.states_bytes ? `${model.bytes(job.states_bytes)} of states` : '', job.threads.length ? `${countText(job.threads.length, 'thread')} done` : ''].filter(Boolean).join(' · ');
    }
    function lookedAt(job) {
      const list = el('ul', 'vs-looked');
      for (const one of job.looked_at) {
        const row = el('li'), text = el('div');
        text.append(el('strong', '', `${one.dispatcher?.kind === 'wasm' ? 'WebAssembly' : 'JavaScript'} · ${model.placeOf({language: one.dispatcher?.kind === 'wasm' ? 'webassembly' : 'javascript', dispatcher: one.dispatcher})}`),
          el('span', 'vs-quiet', `${countText(one.dispatcher?.handlers ?? 0, 'handler')}, ran ${countText(one.dispatcher?.executions ?? 0, 'time')}`), el('p', '', one.note));
        row.append(text);
        const kept = machines.find(other => other.replay === job.replay && other.site === one.site), d = one.dispatcher;
        if (kept) row.append(button('Look at its values', 'secondary-button', () => { picked = kept.key; void open(kept); }));
        else if (d) row.append(button('Follow it anyway', 'secondary-button', () => followPlace(job.stream, d)));
        list.append(row);
      }
      if (job.not_looked_at) list.append(el('li', 'vs-quiet', `${countText(job.not_looked_at, 'less likely place')} ${job.not_looked_at === 1 ? 'was' : 'were'} not looked at.`));
      return list;
    }

    async function enter() {
      if (loading) return;
      loading = states === null; notice.hidden = true;
      if (loading) draw();
      try { await refresh(); } catch (error) { failed(error); }
      loading = false; if (!machine || !states) draw();
    }
    blank.hidden = false; for (const one of [top, ended, verdict, strip]) one.hidden = true;
    return {setVisible(next) { if (visible === next) return; visible = next; if (visible) void enter(); }};
  }
  return {mount};
})();
