/* The Flow workspace's keys, a part of the workspace (createFlowWorkspace in
 * flow_workspace.js): which chord a key is, which keys the workspace reads,
 * and what each chord does. This file loads after flow_workspace.js, whose
 * FLOW_PANES its chords name. `workspace` is the workspace's shared state
 * (see flow_workspace.js). */

/** The workspace chord a key is, or null, never with Command, Control or
 * Option: 1 to 4 a pane, Z focus mode, Shift with C, L or T a pane toggle,
 * Backspace and Shift+Backspace back and forward along the trail, Enter
 * (with Shift too) follow, and J and K the next and previous sample. A letter or digit
 * matches by its physical key or by what it types, so a layout that moves
 * it keeps the chord. */
function flowWorkspaceChord(event) {
  if (event.metaKey || event.ctrlKey || event.altKey) return null;
  const physical = /^(?:Key|Digit)(\w)$/.exec(event.code ?? '')?.[1].toLowerCase();
  const typed = event.key.length === 1 ? event.key.toLowerCase() : event.key;
  const is = name => physical === name || typed === name;
  if (event.shiftKey) {
    if (is('c')) return 'toggle-cfg';
    if (is('l')) return 'toggle-lineage';
    if (is('t')) return 'toggle-timeline';
    if (is('Backspace')) return 'forward';
    if (is('Enter')) return 'follow';
    return null;
  }
  const pane = ['1', '2', '3', '4'].findIndex(is);
  if (pane >= 0) return FLOW_PANES[pane];
  if (is('z')) return 'focus';
  if (is('Backspace')) return 'back';
  if (is('Enter')) return 'follow';
  if (is('j')) return 'next-sample';
  if (is('k')) return 'previous-sample';
  return null;
}
/* The chords the flow graph canvas leaves to the workspace (its hostKeys);
 * its own Enter, Backspace, J and K stay the graph's. */
const FLOW_HOST_CHORDS = new Set([...FLOW_PANES, 'focus', 'toggle-cfg', 'toggle-lineage', 'toggle-timeline', 'forward']);
const flowWorkspaceKey = event => FLOW_HOST_CHORDS.has(flowWorkspaceChord(event));

function createFlowWorkspaceKeys(workspace) {
  const {root, doc, flash, timeline, back, forward, follow, reveal, focusOrReturn, togglePane} = workspace;

  // Keys. They never fire while typing, never with Command, Control or
  // Option (the app's shortcuts), and the graph and block graph canvases keep
  // every key they handle (they stop it or mark it handled first).
  const typing = target => Boolean(target?.closest?.('input, textarea, select, [contenteditable="true"], [contenteditable=""]'));
  // Opening Flow from the sidebar leaves focus on its button, so keys also
  // come from the page itself and the sidebar while Flow is shown; docks such
  // as the Console and the agent keep their own keys.
  const inScope = target => !target || target === doc.body || target === doc.documentElement || root.contains(target) || Boolean(target.closest?.('.sidebar'));
  /** Whether a key is the workspace's to read: Flow is shown, the key comes
   * from Flow, the page or the sidebar, nothing handled it, and no one is
   * typing or holding a modal dialog. */
  function ownsKey(event) {
    if (!workspace.visible || root.hidden || event.defaultPrevented || event.isComposing) return false;
    if (!inScope(event.target) || typing(event.target)) return false;
    return !doc.querySelector('dialog:modal');
  }
  /** Acts on a chord; false leaves the key to whoever else reads it. */
  function runChord(chord, event) {
    switch (chord) {
      case 'graph': case 'cfg': case 'lineage': case 'timeline':
        reveal(chord, {focus: true});
        return true;
      case 'focus':
        if (event.repeat) return false;
        focusOrReturn(workspace.active);
        return true;
      case 'toggle-cfg': case 'toggle-lineage': case 'toggle-timeline':
        if (event.repeat) return false;
        togglePane(chord.slice('toggle-'.length));
        return true;
      case 'back':
        back();
        return true;
      case 'forward':
        forward();
        return true;
      case 'follow':
        // Enter on a control, a tab or a canvas stays that element's.
        if (event.target.closest?.('button, a, summary, [role="tab"], canvas, [role="application"]')) return false;
        follow();
        return true;
      case 'next-sample': case 'previous-sample':
        if (!event.target.closest?.('#flow-pane-cfg')) return false;
        if (!timeline.stepSample(chord === 'next-sample' ? 1 : -1)) flash('No sample to step: pick one in the timeline.');
        return true;
      default:
        return false;
    }
  }
  doc.addEventListener('keydown', event => {
    if (!ownsKey(event) || !runChord(flowWorkspaceChord(event), event)) return;
    event.preventDefault();
    event.stopPropagation();
  });
}
