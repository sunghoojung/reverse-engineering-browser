/* Provider, payment, model and permission choices, a part of the agent dock
 * (agent_panel.js makes it with createAgentPanelChoices): what a provider and
 * payment need before the agent can turn on, how a choice and a model are
 * named, the running level, the badge a provider card or picker row shows,
 * and the disclosure of what leaves this Mac. `ctx` is the dock's shared
 * state (see agent_panel.js). This file loads before agent_panel.js. */
function createAgentPanelChoices(ctx) {
  'use strict';
  const {element, view, permissionInfo} = ctx;

  const providerInfo = (id = view.provider) => view.status?.providers?.find(item => item.id === id);
  // A provider without a key path (Grok) is always on its subscription.
  const authFor = (id = view.provider) => providerInfo(id)?.supportsKey === false ? 'subscription' : view.auth[id] ?? 'key';
  const loopFor = (id = view.provider, auth = authFor(id)) => auth === 'subscription' && id !== 'chatgpt' ? 'cli' : 'langgraph';
  const modelKey = (id = view.provider) => `${id}:${authFor(id)}`;
  const modesOf = provider => provider?.supportsKey === false ? ['subscription'] : ['key', 'subscription'];
  const CLI_NAMES = {claude: 'Claude CLI', grok: 'Grok CLI'};
  const CLI_LOGIN = {claude: 'Run claude auth login in Terminal, then check again.', grok: 'Run grok login in Terminal, then check again.'};
  const subscriptionOf = id => view.subs[id] ?? providerInfo(id)?.subscription ?? {};
  // A loopback stand-in replaces only the graph's provider endpoint. A CLI
  // still talks to its own vendor, so its disclosure never says "stand-in".
  const standInApplies = (id = view.provider, auth = authFor(id)) => Boolean(view.status?.standIn) && loopFor(id, auth) === 'langgraph';

  // What a provider and payment need before the agent can turn on.
  function credential(id = view.provider, auth = authFor(id)) {
    const provider = providerInfo(id);
    if (!provider) return {ready: false, text: ''};
    if (auth === 'key') {
      return provider.hasKey ? {ready: true, text: standInApplies(id, auth) ? 'Local stand-in provider' : 'Key in your Keychain'}
        : {ready: false, text: `No ${provider.label} key yet`, action: 'addKey'};
    }
    const sub = subscriptionOf(id);
    if (id === 'chatgpt') {
      if (view.signingIn || sub.waiting) return {ready: false, text: 'Finish signing in to ChatGPT in your browser.', action: 'cancelSignIn'};
      if (sub.signedIn) return {ready: true, text: sub.standIn ? 'Stand-in ChatGPT sign-in' : 'ChatGPT, token sharing allowed'};
      return {ready: false, text: sub.reason ?? 'Sign in with ChatGPT to use your plan.', action: 'signIn'};
    }
    if (view.checking[id]) return {ready: false, text: `Checking the ${CLI_NAMES[id]}…`};
    if (sub.available === false) return {ready: false, text: sub.reason ?? `The ${CLI_NAMES[id]} is not installed.`, action: 'check'};
    if (sub.signedIn === true) {
      const plan = sub.plan ? `${String(sub.plan).replace(/^./, letter => letter.toUpperCase())} plan` : 'Signed in';
      return {ready: true, text: `${plan}, through your ${CLI_NAMES[id]}`};
    }
    if (sub.signedIn === false) return {ready: false, text: sub.reason ? `${sub.reason} ${CLI_LOGIN[id]}` : CLI_LOGIN[id], action: 'check'};
    return {ready: false, text: `Select it to check your ${CLI_NAMES[id]} sign-in.`, action: 'check'};
  }

  // A few words for a provider card or a picker row; credential().text is the full line.
  function credentialBadge(id, auth = authFor(id)) {
    const state = credential(id, auth);
    const sub = subscriptionOf(id);
    if (state.ready) {
      if (auth === 'key') return {tone: 'ready', text: standInApplies(id, auth) ? 'Stand-in' : 'Key saved'};
      return {tone: 'ready', text: id === 'chatgpt' ? 'Signed in' : planText(id) || 'Signed in'};
    }
    if (auth === 'subscription' && view.checking[id]) return {tone: 'busy', text: 'Checking'};
    if (state.action === 'addKey') return {tone: 'todo', text: 'Add key'};
    if (state.action === 'signIn') return {tone: 'todo', text: 'Sign in'};
    if (state.action === 'cancelSignIn') return {tone: 'busy', text: 'Signing in'};
    if (sub.available === false) return {tone: 'todo', text: 'Not installed'};
    if (sub.signedIn === false) return {tone: 'todo', text: 'Signed out'};
    return {tone: 'idle', text: 'Not checked'};
  }

  function badgeNode({tone, text}) {
    const node = element('span', 'agent-badge');
    node.dataset.tone = tone;
    node.append(tone === 'busy' ? element('span', 'agent-spinner') : element('span', 'agent-badge-dot'), element('span', '', text));
    return node;
  }

  const titleCase = word => String(word).replace(/^./, letter => letter.toUpperCase());
  const planText = id => (subscriptionOf(id).plan ? `${titleCase(subscriptionOf(id).plan)} plan` : '');
  // Model ids as a person reads them: claude-opus-5-5 is Claude Opus 5.5 and
  // gpt-6-astra is GPT-6 Astra. Anything else stays as the provider named it.
  function modelName(model, id = view.provider) {
    const raw = String(model ?? '');
    if (!raw || raw === 'default') return '';
    const claude = /^claude-([a-z]+)-(\d+)-(\d+)(?:-\d{8})?$/.exec(raw);
    if (claude) return `Claude ${titleCase(claude[1])} ${claude[2]}.${claude[3]}`;
    const gpt = /^gpt-(\d[\w.]*)((?:-[a-z0-9]+)*)$/i.exec(raw);
    if (gpt) return `GPT-${gpt[1]}${gpt[2].split('-').filter(Boolean).map(part => ` ${titleCase(part)}`).join('')}`;
    if (/^grok-[\w.-]+$/i.test(raw)) return raw.split('-').map(titleCase).join(' ');
    if (/^[a-z]+$/.test(raw)) return `${providerInfo(id)?.label ?? ''} ${titleCase(raw)}`.trim();
    return raw;
  }
  function modeLabel(id, auth) {
    if (auth === 'key') return standInApplies(id, auth) ? 'Stand-in' : 'API key';
    if (id === 'chatgpt') return subscriptionOf(id).standIn ? 'Stand-in sign-in' : 'ChatGPT plan';
    return planText(id) || 'Subscription';
  }
  function selectedModel(id = view.provider, auth = authFor(id)) {
    const provider = providerInfo(id);
    const fallback = auth === 'subscription' ? provider?.subscriptionModel ?? provider?.defaultModel : provider?.defaultModel;
    return view.model[`${id}:${auth}`] ?? fallback ?? view.models[`${id}:${auth}`]?.[0] ?? '';
  }
  const modelsFor = (id, auth) => (view.models[`${id}:${auth}`] ?? [selectedModel(id, auth)]).filter(Boolean);
  // What is running, or what turning on would start.
  function activeChoice() {
    const engine = view.status?.engine;
    if (view.phase !== 'off' && engine?.provider) {
      return {provider: engine.provider, auth: engine.auth ?? authFor(engine.provider), model: engine.model ?? ''};
    }
    return {provider: view.provider, auth: authFor(), model: selectedModel()};
  }
  function choiceLabel(choice = activeChoice()) {
    const name = modelName(choice.model, choice.provider) || providerInfo(choice.provider)?.label || 'Agent';
    return `${name} · ${modeLabel(choice.provider, choice.auth)}`;
  }
  const count = (value, noun) => `${value.toLocaleString('en-US')} ${noun}${value === 1 ? '' : 's'}`;
  // Tool and token counts live here, in the menu and the chip's tooltip.
  function statusDetail() {
    const choice = activeChoice(), engine = view.status?.engine;
    const parts = [providerInfo(choice.provider)?.label, choice.model || 'default model', modeLabel(choice.provider, choice.auth)];
    if (view.phase !== 'off') parts.push(count(engine?.tools?.length ?? 0, 'tool'), permissionInfo(runningPermission()).label);
    if (view.usage) parts.push(`last turn ${count(view.usage.input, 'token')} in, ${count(view.usage.output, 'token')} out`);
    return parts.filter(Boolean).join(' · ');
  }

  // The level the agent runs with, from native; off, the one consent shows.
  const runningPermission = () => (view.phase !== 'off' && view.status?.engine?.permission) || view.permission;

  function disclosureText(level = view.permission) {
    const provider = providerInfo();
    const vendor = provider?.vendor ?? 'the provider';
    const structural = level === 'full'
      ? `With Full access, tool results include captured content: source, bytecode, disassembly, request and response bodies, cookie values and credential headers go to ${standInApplies() ? 'the stand-in' : vendor} when the agent reads them.`
      : 'Tool results are structural: they can include URLs, hosts, identifiers and counts. Source, bytecode, disassembly and request bodies stay on this Mac unless you pin them.';
    const decisions = {'read-only': 'it can only read', ask: 'every action still needs Allow once', auto: 'actions run without asking', full: 'actions run without asking'}[level] ?? 'it can only read';
    if (standInApplies()) return `Your question, excerpts you pin and every tool result go to a local stand-in provider on this machine. ${structural}`;
    if (authFor() === 'key') return `Your question, excerpts you pin and every tool result go to ${vendor}. ${structural}`;
    if (view.provider === 'chatgpt') {
      return `Your question, excerpts you pin and every tool result go to ${vendor} under your ChatGPT plan, through token sharing. ${structural}`;
    }
    const kept = view.provider === 'grok' ? ' Grok keeps its own record of the session in ~/.grok/sessions on this Mac.' : '';
    return `Your question, excerpts you pin and every tool result go to ${vendor} under your plan, through the ${CLI_NAMES[view.provider]} installed and signed in on this Mac. This is your own local use of your own CLI login, which stays with the CLI. The CLI runs its own agent loop with only the reb-api tools; ${decisions}.${kept} ${structural}`;
  }

  // One line for the setup state. The full disclosure is the consent step and Info.
  function shortDisclosure() {
    const vendor = providerInfo()?.vendor ?? 'the provider';
    if (standInApplies()) return 'Local stand-in provider. Nothing leaves this Mac.';
    if (authFor() === 'key') return `Once on, your question, pins and tool results go to ${vendor}.`;
    if (view.provider === 'chatgpt') return `Once on, your question, pins and tool results go to ${vendor} under your ChatGPT plan.`;
    return `Once on, your question, pins and tool results go to ${vendor} through your ${CLI_NAMES[view.provider]}.`;
  }

  return {providerInfo, authFor, loopFor, modelKey, modesOf, CLI_NAMES, subscriptionOf, standInApplies, credential, credentialBadge, modelName,
    selectedModel, modelsFor, activeChoice, choiceLabel, count, statusDetail, runningPermission, disclosureText, shortDisclosure, badgeNode};
}
