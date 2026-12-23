/* What the parts of the VM state screen share: small element helpers, the
 * pictures of how a value behaves, and a list that draws only the rows in view.
 * Captured values reach the page as text alone. */
const RebVmStatesDraw = (() => {
  const el = (tag, name = '', text) => {
    const node = document.createElement(tag);
    if (name) node.className = name;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  };
  const button = (text, name, action) => {
    const node = el('button', name || 'secondary-button', text);
    node.type = 'button';
    if (action) node.addEventListener('click', action);
    return node;
  };
  /** Choices of which one is on. `set` marks it. */
  function choice(label, options, chosen) {
    const root = el('div', 'vs-choice'), buttons = new Map();
    root.setAttribute('role', 'group'); root.setAttribute('aria-label', label);
    for (const [key, text] of options) { const one = button(text, 'vs-choice-button', () => chosen(key)); buttons.set(key, one); root.append(one); }
    return {root, buttons, set(key) { for (const [name, one] of buttons) one.setAttribute('aria-pressed', String(name === key)); }};
  }

  /** The canvas at the size it is shown at, cleared, and its colors. */
  function surface(canvas) {
    const width = canvas.clientWidth, height = canvas.clientHeight, context = canvas.getContext?.('2d');
    if (!width || !height || !context) return null;
    const ratio = window.devicePixelRatio || 1, style = getComputedStyle(canvas);
    const wide = Math.round(width * ratio), high = Math.round(height * ratio);
    if (canvas.width !== wide) canvas.width = wide;
    if (canvas.height !== high) canvas.height = high;
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.clearRect(0, 0, width, height);
    return {context, width, height, color: name => style.getPropertyValue(name).trim(), font: name => style.getPropertyValue(name).trim()};
  }

  // Where the columns of a picture stand: the same place for every kind.
  const pad = height => height > 60 ? 10 : 2;
  /** The step under a place of a picture, or the place of a program under it. */
  function under(canvas, picture, clientX) {
    const box = canvas.getBoundingClientRect(), edge = pad(box.height);
    const share = Math.max(0, Math.min(1, (clientX - box.left - edge) / Math.max(1, box.width - 2 * edge)));
    if (picture.kind === 'cover') return Math.min(picture.long - 1, Math.floor(share * picture.long));
    return Math.min(picture.to, picture.from + Math.floor(share * (picture.to - picture.from + 1)));
  }

  /** How one value behaves over the run. `mark` is a step that is pointed at. */
  function picture(canvas, data, {ink = '--muted', mark = null} = {}) {
    const on = surface(canvas);
    if (!on || !data) return;
    const {context: g, width, height, color} = on, edge = pad(height), big = height > 60, columns = Math.max(1, data.width);
    const x = column => edge + column / columns * (width - 2 * edge);
    const step = Math.max(1, (width - 2 * edge) / columns);
    g.fillStyle = g.strokeStyle = color(ink); g.lineWidth = big ? 1.5 : 1; g.lineJoin = 'round';
    if (data.kind === 'line') {
      let low = Infinity, high = -Infinity;
      data.low.forEach((value, at) => { if (value === null) return; low = Math.min(low, value); high = Math.max(high, data.high[at]); });
      const y = value => high === low ? height / 2 : height - edge - (value - low) / (high - low) * (height - 2 * edge);
      if (data.width * 1.5 > data.to - data.from + 1) {
        // One column is one step, so the way from value to value is what there is to see.
        g.beginPath();
        let drawing = false;
        data.low.forEach((value, at) => { if (value === null) { drawing = false; return; } const px = x(at + .5); if (drawing) g.lineTo(px, y(value)); else g.moveTo(px, y(value)); drawing = true; });
        g.stroke();
      } else data.low.forEach((value, at) => { if (value === null) return; const top = y(data.high[at]), end = y(value); g.fillRect(x(at), Math.min(top, end - 1), step, Math.max(1.5, end - top)); });
    } else if (data.kind === 'height') {
      const top = data.high.reduce((most, value) => Math.max(most, value ?? 0), 1);
      const y = value => height - edge - value / top * (height - 2 * edge);
      g.globalAlpha = .3;
      data.high.forEach((value, at) => { if (value) g.fillRect(x(at), y(value), step + .5, height - edge - y(value)); });
      g.globalAlpha = 1;
      data.high.forEach((value, at) => { if (value !== null) g.fillRect(x(at), y(value) - .5, step + .5, big ? 1.5 : 1); });
    } else if (data.kind === 'slots') {
      const size = big ? 2.6 : 1.7, rows = Math.max(1, data.rows - 1);
      for (let at = 0; at < data.points.length; at += 2) g.fillRect(x(data.points[at] + .5) - size / 2, edge + data.points[at + 1] / rows * (height - 2 * edge - size), size, size);
    } else if (data.kind === 'changes') {
      const most = Math.max(1, ...data.columns);
      data.columns.forEach((times, at) => { if (!times) return; const tall = Math.max(3, times / most * (height - 2 * edge)); g.fillRect(x(at), height - edge - tall, Math.max(1, step - .5), tall); });
    } else if (data.kind === 'cover') {
      const parts = Math.max(1, data.runs.length), wide = (width - 2 * edge) / parts, most = Math.max(1, ...data.runs);
      g.fillStyle = color('--line'); g.fillRect(edge, height - edge - 1, width - 2 * edge, 1); g.fillStyle = color(ink);
      data.runs.forEach((times, at) => { if (!times) return; const tall = Math.max(2, Math.log(times + 1) / Math.log(most + 1) * (height - 2 * edge)); g.fillRect(edge + at * wide, height - edge - tall, Math.max(1, Math.min(wide - .3, 6)), tall); });
    }
    if (mark !== null) {
      const share = data.kind === 'cover' ? (mark + .5) / data.long : (mark - data.from + .5) / (data.to - data.from + 1);
      if (share >= 0 && share <= 1) { g.fillStyle = color('--rp-gold-fill'); g.fillRect(edge + share * (width - 2 * edge) - .75, 0, 1.5, height); }
    }
  }
  /** What the ends of a picture say, for the line below it. */
  function ends(data) {
    const number = value => Number(value).toLocaleString('en-US'), steps = `steps ${number(data.from)} to ${number(data.to)}`;
    if (data.kind === 'line') {
      const low = data.low.filter(value => value !== null), high = data.high.filter(value => value !== null);
      return [low.length ? `${number(low.reduce((a, b) => Math.min(a, b)))} to ${number(high.reduce((a, b) => Math.max(a, b)))}` : 'no number', steps];
    }
    if (data.kind === 'height') return [`up to ${countText(data.high.reduce((most, value) => Math.max(most, value ?? 0), 0), 'entry', 'entries')}`, steps];
    if (data.kind === 'slots') return [`${countText(data.slots, 'slot')}, a dot for each change${data.sampled ? ' (some left out here)' : ''}`, steps];
    if (data.kind === 'cover') return ['how often each place ran', `${countText(data.long, 'place')}`];
    return [data.columns.some(Boolean) ? 'how often it changed' : 'it never changed', steps];
  }

  // Rows in the part of a list that has a height of its own. Browsers stop
  // laying out boxes some ten million pixels high, so a run of millions of steps
  // scrolls in a part of this many that moves along.
  const PART = 100_000;
  /** A list of any length that draws the rows in view. `make(index)` gives a row's
   * element, and `need(from, to)` hears which rows are in view. */
  class LongList {
    constructor(root, {row, make, need}) {
      this.root = root; this.row = row; this.make = make; this.need = need;
      this.total = 0; this.base = 0; this.waiting = 0;
      this.inner = el('div', 'vs-rows'); this.slice = el('div', 'vs-rows-slice');
      this.inner.append(this.slice); root.append(this.inner);
      root.addEventListener('scroll', () => { this.move(); this.ask(); }, {passive: true});
      if (typeof ResizeObserver !== 'undefined') new ResizeObserver(() => this.ask()).observe(root);
    }
    get part() { return Math.min(PART, this.total - this.base); }
    get room() { return Math.max(1, Math.ceil(this.root.clientHeight / this.row)); }
    get first() { return this.base + Math.floor(this.root.scrollTop / this.row); }
    set(total) {
      this.total = total; this.base = Math.min(this.base, Math.max(0, total - PART));
      this.inner.style.height = `${this.part * this.row}px`;
      this.ask();
    }
    move() {
      if (this.total <= PART) return;
      const top = this.root.scrollTop / this.row, half = PART / 2;
      let base = this.base;
      if (top < PART / 8) base -= half; else if (top + this.room > PART * 7 / 8) base += half;
      base = Math.max(0, Math.min(this.total - PART, base));
      if (base === this.base) return;
      const by = this.base - base;
      this.base = base; this.inner.style.height = `${this.part * this.row}px`;
      this.root.scrollTop += by * this.row;
    }
    /** Brings a row into view: in the middle when it is far, else just inside. */
    show(index, near = 2) {
      if (index < 0 || index >= this.total) return;
      if (index < this.base || index >= this.base + this.part) {
        this.base = Math.max(0, Math.min(this.total - PART, index - PART / 2));
        this.inner.style.height = `${this.part * this.row}px`;
      }
      const top = this.root.scrollTop / this.row, room = this.root.clientHeight / this.row, at = index - this.base;
      if (at < top + near || at > top + room - 1 - near) {
        const close = at > top - room && at < top + 2 * room;
        const to = !close ? at - room / 2 : at < top + near ? at - near : at - room + 1 + near;
        this.root.scrollTop = Math.max(0, to * this.row);
      }
      this.ask();
    }
    ask() { if (!this.waiting) this.waiting = requestAnimationFrame(() => { this.waiting = 0; this.paint(); }); }
    paint() {
      if (!this.root.clientHeight) return;
      const from = Math.max(this.base, this.first - 4), to = Math.min(this.base + this.part, this.first + this.room + 5);
      if (to <= from) { this.slice.replaceChildren(); return; }
      this.need?.(from, to - 1);
      const rows = [];
      for (let index = from; index < to; index++) rows.push(this.make(index));
      this.slice.style.transform = `translateY(${(from - this.base) * this.row}px)`;
      this.slice.replaceChildren(...rows);
    }
  }

  /** Calls back when a canvas has another size, and when the theme changes. */
  function whenShown(canvases, draw) {
    let waiting = 0;
    const ask = () => { if (!waiting) waiting = requestAnimationFrame(() => { waiting = 0; draw(); }); };
    if (typeof ResizeObserver !== 'undefined') { const seen = new ResizeObserver(ask); for (const one of canvases) seen.observe(one); }
    if (typeof MutationObserver !== 'undefined') new MutationObserver(ask).observe(document.documentElement, {attributes: true, attributeFilter: ['data-theme']});
    return ask;
  }

  /** Room for the number of any step of a run, in the small mono font. */
  const stepWidth = steps => `${Math.max(40, Math.ceil(steps.toLocaleString('en-US').length * 6.7) + 4)}px`;

  return {stepWidth, el, button, choice, surface, under, picture, ends, LongList, whenShown};
})();
