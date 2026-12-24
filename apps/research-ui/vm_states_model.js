/* The states of a guest VM, as the backend serves them
 * (docs/product/vm-states-v1.md): the reads, the pages kept of them and the
 * words the screen uses. Nothing here touches the page. */
const RebVmStatesModel = (() => {
  const ROOT = '/api/recording/states';
  // Steps in one kept page, and how many pages stay: 20,000 steps.
  const PAGE = 200, PAGES = 100;
  // Items of each list that a state is read with.
  const ITEMS = 64, MOST_ITEMS = 256;

  // What each role is called, and what a value with it does.
  const ROLES = {
    position: ['Position', 'Where the VM is in its program.'],
    program: ['Program', 'What the VM runs.'],
    instruction: ['Instruction', 'What was read from the program for this step.'],
    registers: ['Registers', 'Numbered slots that the instructions work on.'],
    variables: ['Variables', 'Slots for the variables of the program.'],
    register: ['Register', 'One value that the instructions work on.'],
    stack: ['Stack', 'Values that the instructions put on top and take off again.'],
    stack_pointer: ['Stack pointer', 'Says where the top of the stack is.'],
    memory: ['Memory', 'A register or a pointer says which place of it changes.'],
    pointer: ['Pointer', 'Points at a place in another value.'],
    output: ['Output', 'Only grows: what the program makes.'],
    scratch: ['Helper', 'Every instruction writes over it.'],
    counter: ['Counter', 'Counts.'],
    flag: ['Flag', 'Takes two values.'],
    handlers: ['Handlers', 'The code for each instruction.'],
    alias: ['Second name', 'The same value under another name.'],
    unknown: ['Not known', 'What it is for was not found out.'],
    constant: ['Never changes', 'It held the same from the first step to the last.'],
  };
  const GROUPS = [
    ['Where it is', ['position', 'program', 'instruction']],
    ['What the program works with', ['registers', 'variables', 'register', 'stack', 'stack_pointer', 'memory', 'pointer', 'output']],
    ['The interpreter’s own', ['scratch', 'counter', 'flag', 'handlers', 'alias']],
    ['Not known', ['unknown']],
  ];
  const SURE = {strong: 'sure', likely: 'likely', unsure: 'a guess', you: 'chosen by you'};
  const number = value => Number(value).toLocaleString('en-US');
  const roleName = role => ROLES[role]?.[0] ?? role;
  const roleText = role => ROLES[role]?.[1] ?? '';

  // Beside the verdict of a replay: what it means for what is shown.
  function verdictOf(replay) {
    if (replay?.verdict === 'matched') return {tone: 'ok', title: 'Matches the recording', text: 'The replay took the same way as the page did, from the first record to the last, so these are the values the page had.'};
    if (replay?.verdict === 'matched_incomplete') return {tone: 'ok', title: 'Matches the recording, which has gaps', text: 'The replay took the same way as the page did. The recording itself says that something is missing from it, so a difference there would not show.'};
    if (replay?.verdict === 'left') return {tone: 'warn', title: 'The replay left the recording', text: `It took another way at word ${number(replay.agreed_to_word ?? 0)} of the recording. The steps after that belong to another run than the page’s, and it is not known here which those are.`};
    return {tone: 'warn', title: 'This replay has no verdict', text: 'It was ended before it could be compared with the recording.'};
  }

  class ReadError extends Error {
    constructor(message, status) { super(message); this.name = 'ReadError'; this.status = status; }
  }
  async function answer(response) {
    let body = null;
    try { body = await response.json(); } catch { /* The status says what there is to say. */ }
    if (!response.ok) throw new ReadError(typeof body?.error === 'string' ? body.error : `The backend answered ${response.status}.`, response.status);
    if (!body || typeof body !== 'object') throw new ReadError('The backend answered something that cannot be read.', response.status);
    return body;
  }
  async function read(path, query = {}, signal) {
    const search = new URLSearchParams();
    for (const [name, value] of Object.entries(query)) if (value !== undefined && value !== null) search.set(name, String(value));
    const words = search.toString();
    return answer(await fetch(`${ROOT}${path}${words ? `?${words}` : ''}`, {cache: 'no-store', signal}));
  }
  const list = (wait, signal) => read('', wait ? {wait_ms: wait} : {}, signal);
  const act = async body => answer(await fetch(`${ROOT}/actions`, {method: 'POST', cache: 'no-store',
    headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)}));
  // The click on a button beside the words that say what it does is the
  // confirmation that the backend asks for.
  const start = (more = {}) => act({action: 'start', confirm_offline_execution: true, ...more});
  const stop = () => act({action: 'stop'});

  /** One guest VM of a replay, read as `chosen` says. Its answers never change, so
   * what was read is kept. */
  class Machine {
    constructor(replay, site, chosen = {}) {
      this.replay = replay; this.site = site;
      this.position = chosen.position ?? null; this.program = chosen.program ?? null; this.offset = chosen.offset ?? null;
      this.info = null;
      this.pages = new Map(); this.reading = new Map(); this.states = new Map();
      this.ending = new AbortController();
    }
    get steps() { return this.info?.steps ?? 0; }
    get last() { return Math.max(0, this.steps - 1); }
    close() { this.ending.abort(); this.pages.clear(); this.states.clear(); }
    read(path, query, signal) {
      const ends = signal && typeof AbortSignal.any === 'function' ? AbortSignal.any([signal, this.ending.signal]) : signal ?? this.ending.signal;
      return read(path, {replay: this.replay, site: this.site, position: this.position, program: this.program, operation_offset: this.offset, ...query}, ends);
    }
    async open() { this.info ??= await this.read('/machine', {limit: 1000}); return this.info; }
    /** Whether the interpreter ran more than one program, so that a place needs both. */
    get several() { return (this.info?.codes?.length ?? 0) > 1; }
    /** A place of a program, in words. */
    placeWords(row) { return `${row.at}${this.several ? ` of program ${row.code}` : ''}`; }
    role(id) { return this.info?.roles.find(role => role.id === id) ?? null; }

    /** The row of a step when it is there already. */
    step(step) { return this.pages.get(Math.floor(step / PAGE))?.[step % PAGE] ?? null; }
    /** Reads what is missing of the steps from..to, and says whether anything was. */
    async have(from, to) {
      const waits = [];
      for (let page = Math.floor(Math.max(0, from) / PAGE); page <= Math.floor(Math.min(to, this.last) / PAGE); page++) {
        const kept = this.pages.get(page);
        if (kept) { this.pages.delete(page); this.pages.set(page, kept); continue; }
        if (!this.reading.has(page)) {
          const reading = this.read('/steps', {step: page * PAGE, limit: PAGE}).then(body => {
            this.pages.set(page, body.rows);
            while (this.pages.size > PAGES) this.pages.delete(this.pages.keys().next().value);
          }).finally(() => this.reading.delete(page));
          this.reading.set(page, reading);
        }
        waits.push(this.reading.get(page));
      }
      await Promise.all(waits);
      return waits.length > 0;
    }
    /** The first step from `step` on that the filter names, or null. */
    async find(filter, step, signal) {
      let from = step;
      while (from !== null && from <= this.last) {
        const body = await this.read('/steps', {...filter, step: from, limit: 1}, signal);
        if (body.rows.length) return body.rows[0];
        from = body.next_step;
      }
      return null;
    }
    async state(step, against, items = ITEMS, signal) {
      const key = `${step}:${against ?? ''}:${items}`, kept = this.states.get(key);
      if (kept) return kept;
      const body = await this.read('/at', {step, compare_with: against, items}, signal);
      this.states.set(key, body);
      while (this.states.size > 64) this.states.delete(this.states.keys().next().value);
      return body;
    }
    async pictures(ids, columns, from, to, signal) {
      const rows = new Map();
      for (let at = 0; at < ids.length; at += 64) {
        const body = await this.read('/pictures', {cells: ids.slice(at, at + 64).join(','), columns, from, to}, signal);
        for (const row of body.rows) rows.set(row.id, {...row, from: body.from, to: body.to, width: body.columns});
      }
      return rows;
    }
  }

  /** The guest VMs of all replays, the newest replay first, each with its name. */
  function machinesOf(states) {
    const out = [];
    for (const {replay, sites} of [...states.replays].reverse()) {
      for (const site of sites) {
        if (!site.steps) continue;
        out.push({key: `${replay.number}:${site.site}`, replay: replay.number, site: site.site, verdict: replay.verdict, language: site.language,
          steps: site.steps, vm: site.verdict !== 'none', sure: site.sure, note: site.note, problem: site.problem, left: site.left_out, stream: replay.recorded_stream, dispatcher: site.dispatcher ?? null,
          // The replay was told to end after so many steps.
          cut: typeof site.most_steps === 'number' && site.steps >= site.most_steps,
          name: `${site.language === 'webassembly' ? 'WebAssembly' : 'JavaScript'} · ${placeOf(site)}`});
      }
    }
    // Two copies of one script have the same places.
    const named = one => `${one.replay}:${one.name}`, seen = new Set(), twice = new Set();
    for (const one of out) (seen.has(named(one)) ? twice : seen).add(named(one));
    for (const one of out.filter(one => twice.has(named(one)))) one.name += `, script ${one.dispatcher?.id ?? one.site}`;
    return out;
  }
  const placeOf = site => {
    const at = site.dispatcher?.offset ?? site.offset, where = site.dispatcher?.function;
    if (site.language === 'webassembly') return typeof where === 'number' ? `function ${where}${typeof at === 'number' ? ` at ${at}` : ''}` : `at ${at ?? '?'}`;
    const position = site.dispatcher?.source_position;
    return typeof position === 'number' ? `character ${position.toLocaleString('en-US')}` : `at ${at ?? '?'}`;
  };
  /** The one to show first: that of the job, or the one with most steps among the surest. */
  function firstOf(machines, job) {
    const named = job && job.site !== null ? machines.find(one => one.replay === job.replay && one.site === job.site) : null;
    if (named) return named;
    const newest = machines.filter(one => one.vm && one.replay === machines.find(other => other.vm)?.replay);
    const weight = one => (one.sure === 'strong' ? 2 : one.sure === 'likely' ? 1 : 0) * 1e12 + one.steps;
    return newest.sort((a, b) => weight(b) - weight(a))[0] ?? null;
  }

  /** How a job that did not end with a new VM came out, for the line above the one that
   * is shown: `own` says whether that one is of this job. */
  function outcomeOf(job, own) {
    const why = job.error ? ` ${ended(job.error)}` : '';
    const kept = {failed: `The replay that keeps every step failed.${why}`, stopped: 'The replay that keeps every step was stopped.'}[job.outcome];
    if (own && kept) return `${kept} Only its first steps are here.`;
    const said = {failed: `The new search failed.${why}`, stopped: 'The new search was stopped.', no_machine: 'The new search found no VM.',
      no_dispatcher: 'The new search found no code that chooses between many handlers.', not_reached: `The place that was chosen could not be followed.${why}`}[job.outcome];
    return said ? `${said} What is shown is from before.` : null;
  }
  /** The threads that a job could not search, each reason once. A VM can still be in one
   * of these. What the job itself failed of, one of them or several, is said with it. */
  function unsearched(job) {
    const whys = new Map();
    for (const {stream, outcome, error} of job?.threads ?? []) {
      if (outcome !== 'failed' || (job.outcome === 'failed' && job.error?.includes(error))) continue;
      const why = error ?? 'it is not known why';
      whys.set(why, [...(whys.get(why) ?? []), stream]);
    }
    return [...whys].map(([why, streams]) => {
      const last = streams.at(-1), many = streams.length > 1;
      return `${many ? `Threads ${streams.slice(0, -1).join(', ')} and ${last}` : `Thread ${last}`} could not be searched, so a VM can still be in ${many ? 'them' : 'it'}: ${ended(why)}`;
    });
  }
  const ended = text => /[.!?]$/.test(text) ? text : `${text}.`;
  /** Where the operation of an instruction stands, seen from the position. */
  const offsetWords = offset => offset === 0 ? 'at the position' : `${Math.abs(offset)} ${offset < 0 ? 'before' : 'after'} the position`;

  /** Bytes in words. */
  function bytes(count) {
    if (count < 1024) return countText(count, 'byte');
    const units = ['KB', 'MB', 'GB'];
    let value = count / 1024, unit = 0;
    while (value >= 1000 && unit < units.length - 1) { value /= 1024; unit++; }
    return `${value < 10 ? value.toFixed(1) : Math.round(value).toLocaleString('en-US')} ${units[unit]}`;
  }

  return {PAGE, ITEMS, MOST_ITEMS, ROLES, GROUPS, SURE, roleName, roleText, verdictOf, ReadError, read, list, start, stop, Machine, machinesOf, placeOf, firstOf, outcomeOf, unsearched, offsetWords, bytes, number};
})();
if (typeof module === 'object' && module?.exports) module.exports = RebVmStatesModel;
