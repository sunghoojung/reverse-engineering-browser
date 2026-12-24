/* Tool calls and approvals in the agent dock's transcript, a part of the
 * dock (agent_panel.js makes it with createAgentPanelTools): one collapsed
 * line per call, with the arguments and the result sent to the provider a
 * click away, browser and session actions in plain words, and the card that
 * asks Allow once or Deny before an action runs. `ctx` is the dock's shared
 * state (see agent_panel.js). This file loads before agent_panel.js. */
function createAgentPanelTools(ctx) {
  'use strict';
  const {element, button, transcript, heights, mountedRows, icon, appendNotice, scheduleTranscript, formatBytes, toolText, rowSignature} = ctx;

  const domId = (prefix, value) => `${prefix}-${String(value).replace(/[^\w-]/g, '_').slice(0, 80)}`;
  const TOOL_STATES = {running: 'Running', done: 'Done', error: 'Failed', denied: 'Denied', refused: 'Refused'};

  // One line per call: state, tool, arguments and result size. The full
  // arguments and result stay one click or key press away and are drawn only
  // while open, so a long log keeps no hidden result nodes.
  function toolRow(row) {
    const wrap = element('div', `agent-tool agent-tool-${row.state}`);
    const detailId = domId('agent-tool', row.id);
    const summary = element('button', 'agent-tool-summary');
    summary.type = 'button';
    summary.dataset.focusKey = 'summary';
    summary.setAttribute('aria-expanded', String(Boolean(row.openTool)));
    summary.setAttribute('aria-controls', detailId);
    const mark = row.state === 'running' ? element('span', 'agent-tool-mark agent-spinner')
      : icon({done: 'check', error: 'error'}[row.state] ?? 'denied', 'agent-tool-mark');
    summary.append(mark, element('span', 'agent-tool-name', row.name));
    const args = plainAction(row.name, row.arguments) || compactArguments(row.arguments);
    if (args) summary.append(element('span', 'agent-tool-args', args));
    const size = row.resultBytes ? formatBytes(row.resultBytes) : '';
    const state = row.state === 'done' ? size || 'Done' : row.state === 'error' && size ? `Failed · ${size}` : TOOL_STATES[row.state] ?? row.state;
    summary.append(element('span', `agent-tool-state agent-tool-state-${row.state}`, state), icon('caret', 'agent-tool-caret'));
    summary.title = `${TOOL_STATES[row.state] ?? row.state}. ${row.openTool ? 'Hide' : 'Show'} the arguments and the result sent to the provider.`;
    summary.addEventListener('click', () => {
      row.openTool = !row.openTool;
      summary.setAttribute('aria-expanded', String(row.openTool));
      summary.title = `${TOOL_STATES[row.state] ?? row.state}. ${row.openTool ? 'Hide' : 'Show'} the arguments and the result sent to the provider.`;
      if (row.openTool) wrap.append(toolDetail(row, detailId));
      else wrap.querySelector('.agent-tool-detail')?.remove();
      // This node already shows the new state, so the next frame keeps it
      // (and the focus on it) instead of drawing the row again.
      const kept = mountedRows.get(row.id);
      if (kept) kept.signature = rowSignature(row);
      heights.delete(row.id);
      scheduleTranscript(true);
    });
    wrap.append(summary);
    if (row.openTool) wrap.append(toolDetail(row, detailId));
    return wrap;
  }

  function toolDetail(row, id) {
    const area = element('div', 'agent-tool-detail');
    area.id = id;
    area.append(element('div', 'agent-tool-label', 'Arguments'), toolText(row.arguments || '{}'));
    area.append(element('div', 'agent-tool-label', `Result sent to the provider${row.resultBytes ? ` · ${formatBytes(row.resultBytes)}` : ''}`));
    const result = toolText(row.result ?? (row.state === 'running' ? 'Running' : 'No result'));
    // The block is bounded and scrolls; it takes focus so keys can scroll it.
    result.tabIndex = 0;
    result.setAttribute('role', 'region');
    result.setAttribute('aria-label', `Result of ${row.name}`);
    area.append(result);
    return area;
  }

  function compactArguments(raw) {
    if (!raw) return '';
    try {
      const value = JSON.parse(raw);
      return Object.entries(value).map(([key, item]) => `${key}=${typeof item === 'string' ? item : JSON.stringify(item)}`).join(' ').slice(0, 160);
    } catch { return ''; }
  }

  // A browser or session action in words, so the researcher deciding on it,
  // or reading the log, sees what it does to the capture browser. Typed text
  // is counted, not repeated; the arguments stay one click away.
  function plainAction(name, raw) {
    if (name !== 'browser_action' && name !== 'session_action') return '';
    let body;
    try { body = JSON.parse(raw || '{}')?.body; } catch { return ''; }
    if (!body || typeof body !== 'object') return '';
    const url = String(body.url ?? '').slice(0, 120);
    const ref = typeof body.ref === 'string' ? body.ref.slice(0, 12) : '';
    switch (body.action) {
      case 'click': case 'hover': {
        const does = body.action === 'click' ? 'Click' : 'Point at';
        if (ref) return `${does} element ${ref} in the capture browser`;
        if (body.name || body.role) return `${does} the ${String(body.role ?? 'control').slice(0, 20)}${body.name ? ` named '${String(body.name).slice(0, 60)}'` : ''} in the capture browser`;
        return `${does === 'Click' ? 'Click at' : 'Point at'} ${Number(body.x) || 0}, ${Number(body.y) || 0} in the capture browser page`;
      }
      case 'type': {
        const count = [...String(body.text ?? '')].length;
        return `Type ${count} character${count === 1 ? '' : 's'}${ref ? ` into ${ref}` : ''}${body.clear === true ? ' after clearing it' : ''}${body.submit === true ? ', then press Enter' : ''}`;
      }
      case 'press': return `Press ${String(body.key ?? '').slice(0, 20)} in the capture browser page`;
      case 'scroll': {
        if (ref) return `Scroll element ${ref} into view`;
        const dy = Number(body.dy) || 0, dx = Number(body.dx) || 0;
        const parts = [dy && `${dy > 0 ? 'down' : 'up'} ${Math.abs(dy)}`, dx && `${dx > 0 ? 'right' : 'left'} ${Math.abs(dx)}`].filter(Boolean);
        return `Scroll the page ${parts.join(' and ') || 'by 0'} points`;
      }
      case 'navigate': return `Open ${url} in place of the active tab`;
      case 'new_tab': case 'open_url': return `Open ${url} in a new tab`;
      case 'back': return 'Go back in the active tab';
      case 'forward': return 'Go forward in the active tab';
      case 'reload': return 'Reload the active tab';
      case 'switch_tab': return `Switch to tab ${Number(body.index) || 0}`;
      case 'close_tab': return Number.isInteger(body.index) ? `Close tab ${body.index}` : 'Close the active tab';
      case 'answer_dialog': {
        const count = typeof body.text === 'string' ? [...body.text].length : -1;
        return `${body.accept === true ? 'Accept' : 'Dismiss'} the open dialog${count < 0 ? '' : ` with an answer of ${count} character${count === 1 ? '' : 's'}`}`;
      }
      case 'wait': return body.until === 'load' ? 'Wait for the page to load and its network to go quiet' : 'Wait for the page\'s network to go quiet';
      case 'list_inputs': return 'List the controls on the capture browser page';
      case 'reset_wasm_sample_budgets': return 'Reset both Wasm sample budgets';
      case 'end': return 'End this live capture session and close its browser';
      default: return '';
    }
  }

  function approvalRow(row) {
    const card = element('div', `agent-approval agent-approval-${row.state}`);
    const titleId = domId('agent-approval', row.callId);
    card.setAttribute('role', 'group');
    card.setAttribute('aria-labelledby', titleId);
    const top = element('div', 'agent-approval-head');
    const title = element('div', 'agent-approval-title', `Allow ${row.name}?`);
    title.id = titleId;
    top.append(icon('shield', 'agent-approval-icon'), title);
    card.append(top);
    const plain = plainAction(row.name, row.arguments);
    if (plain) card.append(element('p', 'agent-approval-text', `${plain}.`));
    if (row.state === 'pending') {
      card.tabIndex = -1;
      card.dataset.focusKey = 'card';
      card.append(element('p', 'agent-approval-text', 'The agent asks to run this action once. Read-only calls run without asking.'));
    }
    card.append(toolText(row.arguments || '{}'));
    if (row.state === 'pending') {
      const actions = element('div', 'agent-approval-actions');
      const deny = button('agent-button', 'Deny', () => decide(row, false));
      deny.dataset.focusKey = 'deny';
      const allow = button('agent-button agent-button-approve', 'Allow once', () => decide(row, true));
      allow.dataset.approve = row.callId;
      allow.dataset.focusKey = 'allow';
      actions.append(deny, allow);
      card.append(actions);
    } else {
      const decided = element('div', 'agent-approval-state');
      decided.append(icon(row.state === 'allowed' ? 'check' : 'denied'), element('span', '', row.state === 'allowed' ? 'Allowed once' : 'Denied'));
      card.append(decided);
    }
    return card;
  }

  async function decide(row, allow) {
    transcript.update(row.id, {state: allow ? 'allowed' : 'denied'});
    scheduleTranscript(true);
    if (!ctx.runtime?.decide(row.callId, allow)) appendNotice('This request is no longer waiting for a decision.', 'error');
  }

  return {toolRow, approvalRow};
}
