// Repository-owned test page code of tools/first-real-recording.py: how view
// libraries take over markup that a server made. One listener for each event at
// the root, a queue of work behind a MessageChannel, and nodes that know their
// element of the tree.
(() => {
  const root = document.getElementById("root");
  const data = JSON.parse(document.getElementById("__DATA__").textContent);
  const ofNode = "__view$" + Math.random().toString(36).slice(2);
  const element = Symbol.for("view.element");
  const h = (type, props, ...children) => Object.freeze({ $$typeof: element, type, props: Object.freeze({ ...props, children }) });
  let fixed = seed, state = { items: data.items, q: data.q, open: null }, scheduled = false, renders = 0;

  // The queue: a slice of work, then the browser gets its turn.
  const jobs = [], { port1, port2 } = new MessageChannel();
  port1.onmessage = () => {
    const until = performance.now() + 5;
    while (jobs.length && performance.now() < until) jobs.shift()();
    if (jobs.length) port2.postMessage(null);
  };
  const later = (job) => { if (jobs.push(job) === 1) port2.postMessage(null); };
  const setState = (change) => {
    state = { ...state, ...(typeof change === "function" ? change(state) : change) };
    if (!scheduled) { scheduled = true; later(() => { scheduled = false; render(); }); }
  };

  const view = () => h("main", { "data-page": "list" },
    h("h1", null, "Items"),
    h("ul", null, ...state.items.map((name, at) => h("li", { key: name },
      h("button", { type: "button", onClick: () => setState({ open: at }), style: { fontWeight: state.open === at ? "bold" : "" } }, name)))),
    h("form", { onSubmit: (event) => { event.preventDefault(); setState((now) => ({ items: [...now.items, now.q] })); } },
      h("input", { name: "q", value: state.q, onInput: (event) => setState({ q: event.target.value }) }),
      h("p", null, "Count: ", String(state.items.length))));

  // The input's own value setter tells typed text from text the code put there.
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  function track(input) {
    let last = input.value;
    Object.defineProperty(input, "value", {
      configurable: true, enumerable: true,
      get() { return Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").get.call(this); },
      set(value) { last = String(value); setter.call(this, value); },
    });
    input.changed = () => input.value !== last && ((last = input.value), true);
  }
  function apply(node, props) {
    node[ofNode] = props;
    for (const [name, value] of Object.entries(props)) {
      if (name === "children" || name === "key" || name.startsWith("on")) continue;
      if (name === "style") Object.assign(node.style, value);
      else if (name === "value") { if (node.value !== value) node.value = value; }
      else if (node.getAttribute(name) !== value) node.setAttribute(name, value);
    }
  }
  const nodes = (parent) => Array.from(parent.childNodes).filter((node) =>
    node.nodeType === Node.ELEMENT_NODE || (node.nodeType === Node.TEXT_NODE && node.data.trim() !== ""));
  function take(parent, children, taken) {
    const found = nodes(parent);
    children.forEach((child, at) => {
      let node = found[at];
      if (typeof child === "string") {
        if (!node || node.nodeType !== Node.TEXT_NODE) parent.insertBefore(document.createTextNode(child), node || null);
        else if (node.data.trim() !== child.trim()) node.data = child;
        return;
      }
      if (!node || node.localName !== child.type) {
        if (taken) throw new Error("the markup does not fit: " + child.type);
        node = document.createElement(child.type);
        parent.insertBefore(node, found[at] || null);
      }
      if (taken && child.type === "input") track(node);
      apply(node, child.props);
      take(node, child.props.children, taken);
    });
    for (const extra of found.slice(children.length)) extra.remove();
  }
  function render(first = false) {
    performance.mark("render-start");
    take(root, [view()], first);
    performance.measure("render", { start: "render-start", detail: { renders } });
    renders += 1;
    fixed = step(fixed, root.textContent.replace(/\s+/g, "").length);
  }
  for (const [type, capture] of [["click", false], ["submit", true], ["input", false], ["focusin", true]]) {
    root.addEventListener(type, (event) => {
      const handler = "on" + { click: "Click", submit: "Submit", input: "Input", focusin: "Focus" }[type];
      for (const node of event.composedPath()) {
        if (node === root) break;
        const props = node[ofNode];
        if (type === "input" && node.changed && !node.changed()) return;
        if (props && props[handler]) props[handler](event);
      }
    }, { capture, passive: false });
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_COMMENT, { acceptNode: (node) => node.data.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP });
  const marks = []; while (walker.nextNode()) marks.push(walker.currentNode);
  for (const mark of marks) { fixed = step(fixed, mark.data.length); mark.remove(); }
  render(true);

  const wait = () => new Promise((resolve) => requestAnimationFrame(() => setTimeout(resolve, 5)));
  (async () => {
    root.querySelectorAll("button")[1].click();
    await wait();
    fixed = step(fixed, root.querySelectorAll("button")[1].style.fontWeight.length);
    const input = root.querySelector("input");
    input.focus();
    setter.call(input, "third item"); input.dispatchEvent(new Event("input", { bubbles: true }));
    await wait();
    root.querySelector("form").requestSubmit();
    await wait();
    fixed = step(fixed, state.items.length + root.querySelectorAll("li").length + renders);
    await new Promise((resolve) => requestIdleCallback(resolve, { timeout: 200 }));
    const measured = performance.getEntriesByName("render");
    fixed = step(fixed, measured.length + measured[1].detail.renders);
    answer(fixed, step(fixed, Math.floor(measured[0].startTime + measured[0].duration)));
  })();
})();
