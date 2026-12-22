/* Basic-block graphs for the block graph layout (blockGraphLayout in
 * block_graph_layout.js): a `wasm-block-graph-v1` document, a VM's static
 * analysis and a VM trace's retained steps, each normalized into the typed
 * arrays the layout reads, with the edge kinds, the block flags and where
 * each row starts in the rows text. The page, the layout worker and the
 * offline check load it before block_graph_layout.js. */
'use strict';

const blockGraphModel = (() => {
  const KIND = {fallthrough: 0, branch: 1, taken: 2, not_taken: 3, table: 4, table_default: 5, exception: 6, unresolved: 7, call: 8, assumed: 9, sequence: 10};

  /* Instructions that only open or close structure. A block of nothing else
   * runs no instruction, so the drawing folds it into the block it falls into
   * and shows its rows as one summary row; the document keeps every block. */
  const STRUCTURAL = new Set(['end', 'block', 'loop', 'nop', 'try', 'try_table', 'delegate']);
  const REACHABLE = 2, EXIT = 4, TRAP = 8, GAP = 16;

  /** Normalizes a `wasm-block-graph-v1` document. Refuses an unknown shape. */
  function wasmGraph(doc, starts = null) {
    if (doc?.schema !== 'wasm-block-graph-v1' || !Array.isArray(doc.blocks) || !Array.isArray(doc.edges) || typeof doc.rows !== 'string')
      throw Error('The WASM graph provider returned an invalid document.');
    const total = doc.blocks.length, edgeTotal = doc.edges.length, rows = doc.rows;
    const lines = starts ?? rowStarts(rows);
    const block = doc.blocks;
    const names = doc.edge_kinds;
    const kindOf = edge => { const known = KIND[names[edge[2]]]; return known === undefined ? KIND.unresolved : known; };
    // A structural block folds when its one edge falls into the next block,
    // both have the same reachability and its rows run straight into the next.
    const degree = new Uint32Array(total), only = new Int32Array(total).fill(-1);
    doc.edges.forEach((edge, index) => { degree[edge[0]] += 1; only[edge[0]] = index; });
    const mnemonic = row => {
      let a = lines[row]; const end = lines[row + 1] - 1;
      while (a < end && rows.charCodeAt(a) !== 32) a += 1;
      let b = a + 1; while (b < end && rows.charCodeAt(b) !== 32) b += 1;
      return rows.slice(a + 1, b);
    };
    const folds = new Uint8Array(total);
    for (let index = 0; index + 1 < total; index += 1) {
      const [, byteEnd, first, count, , flags] = block[index], next = block[index + 1];
      if (degree[index] !== 1 || !count || flags & (EXIT | TRAP)) continue;
      const edge = doc.edges[only[index]];
      if (edge[1] !== index + 1 || kindOf(edge) !== KIND.fallthrough || (flags & REACHABLE) !== (next[5] & REACHABLE)) continue;
      if (first + count !== next[2] || byteEnd !== next[0]) continue;
      let structural = true;
      for (let row = first; row < first + count && structural; row += 1) structural = STRUCTURAL.has(mnemonic(row));
      folds[index] = structural ? 1 : 0;
    }
    const keep = new Int32Array(total);
    let count = 0;
    for (let index = 0; index < total; index += 1) { keep[index] = count; if (!folds[index]) count += 1; }
    const offsets = new Float64Array(count), ends = new Float64Array(count), firstRow = new Uint32Array(count), rowCount = new Uint32Array(count),
      instructionCount = new Uint32Array(count), flags = new Uint32Array(count), folded = new Uint32Array(count), foldNote = new Array(count).fill(null);
    let run = 0;
    for (let index = 0; index < total; index += 1) {
      const [byteOffset, byteEnd, first, rowsHere, instructions, bits] = block[index], at = keep[index];
      if (run === 0) { offsets[at] = byteOffset; firstRow[at] = first; }
      run += 1;
      rowCount[at] += rowsHere; instructionCount[at] += instructions; flags[at] |= bits;
      if (folds[index]) { folded[at] += rowsHere; continue; }
      ends[at] = byteEnd;
      if (folded[at]) foldNote[at] = foldSummary(rows, lines, firstRow[at], folded[at], mnemonic);
      run = 0;
    }
    const from = [], to = [], kind = [], labels = [];
    doc.edges.forEach(edge => {
      if (folds[edge[0]]) return;
      from.push(keep[edge[0]]); to.push(edge[1] === null ? -1 : keep[edge[1]]); kind.push(kindOf(edge)); labels.push(edge[3]);
    });
    return {count, offsets, ends, firstRow, rowCount, instructionCount, flags, folded, foldNote, foldedBlocks: total - count,
      from: Int32Array.from(from), to: Int32Array.from(to), kind: Uint8Array.from(kind), labels, rows, roots: [0],
      title: `func ${doc.function_index}`, status: doc.status, instructions: doc.instruction_count, omissions: doc.omissions, notice: doc.notice,
      evidence: 'declared', functionIndex: doc.function_index, byteOffset: doc.byte_offset, byteEnd: doc.byte_end,
      // Researcher comments as this read found them; the annotation store's replace them.
      comments: doc.analyst_comments ?? null};
  }
  /** `end ×3, block ×2`: what a run of folded rows held, in first-seen order. */
  function foldSummary(rows, lines, first, count, mnemonic) {
    const seen = new Map();
    for (let row = first; row < first + count; row += 1) {
      const name = mnemonic(row), text = rows.slice(lines[row], lines[row + 1] - 1), times = /\sx(\d+)$/.exec(text);
      seen.set(name, (seen.get(name) ?? 0) + (times ? Number(times[1]) : 1));
    }
    return [...seen].map(([name, times]) => (times > 1 ? `${name} ×${times}` : name)).join(', ');
  }

  /** Basic blocks for a `reb-vm-static-analysis-v1` report, as declared edges. */
  function vmStaticGraph(report) {
    const instructions = report.instructions, edges = report.cfg.edges;
    const hex = value => value.toString(16);
    const byOffset = new Map(instructions.map((instruction, index) => [instruction.offset, index]));
    const reachable = new Set(report.cfg.nodes.filter(node => node.reachable).map(node => node.offset));
    const leaders = new Set();
    if (instructions.length) leaders.add(instructions[0].offset);
    for (const entry of report.cfg.entries) if (entry.status === 'resolved' && byOffset.has(entry.offset)) leaders.add(entry.offset);
    const fallsThrough = new Set();
    for (const edge of edges) if (edge.kind === 'fallthrough') fallsThrough.add(edge.from_offset);
    for (const edge of edges) {
      if (edge.status === 'resolved' && edge.to_offset !== null && edge.kind !== 'fallthrough') leaders.add(edge.to_offset);
    }
    instructions.forEach((instruction, index) => {
      const next = instructions[index + 1];
      if (next && !fallsThrough.has(instruction.offset)) leaders.add(next.offset);
    });
    const blocks = [], blockOf = new Map();
    let current = null;
    for (const instruction of instructions) {
      if (leaders.has(instruction.offset) || !current) {
        current = {start: instruction.offset, end: instruction.offset + instruction.size, list: []}; blocks.push(current);
      }
      current.list.push(instruction); current.end = instruction.offset + instruction.size;
      blockOf.set(instruction.offset, blocks.length - 1);
    }
    const kinds = {fallthrough: KIND.fallthrough, jump: KIND.branch, branch_taken: KIND.taken,
      branch_not_taken: KIND.not_taken, call: KIND.call, call_continuation: KIND.assumed};
    const labels = {branch_taken: 'taken', branch_not_taken: 'not taken', call: 'call', call_continuation: 'assumed continuation', return: 'return: unknown destination', unknown: 'unknown target'};
    const from = [], to = [], kind = [], edgeLabels = [];
    for (const edge of edges) {
      const source = blockOf.get(edge.from_offset);
      // Every non-fallthrough instruction ends a block, so only fallthroughs
      // inside a block are left out.
      if (source === undefined || blocks[source].list.at(-1).offset !== edge.from_offset) continue;
      const resolved = edge.status === 'resolved' && edge.to_offset !== null && blockOf.has(edge.to_offset) && kinds[edge.kind] !== undefined;
      from.push(source);
      if (resolved) { to.push(blockOf.get(edge.to_offset)); kind.push(kinds[edge.kind]); edgeLabels.push(labels[edge.kind] ?? null); }
      else {
        to.push(-1); kind.push(KIND.unresolved);
        edgeLabels.push(edge.to_offset === null ? (labels[edge.kind] ?? 'unresolved') : `${edge.kind} ${edge.status} 0x${hex(edge.to_offset)}`);
      }
    }
    const parts = [];
    let rowIndex = 0;
    const firstRow = new Uint32Array(blocks.length), rowCount = new Uint32Array(blocks.length), counts = new Uint32Array(blocks.length), flags = new Uint32Array(blocks.length),
      offsets = new Float64Array(blocks.length), ends = new Float64Array(blocks.length);
    blocks.forEach((item, index) => {
      firstRow[index] = rowIndex; rowCount[index] = item.list.length; counts[index] = item.list.length; offsets[index] = item.start; ends[index] = item.end;
      if (index === 0) flags[index] |= 1;
      if (reachable.has(item.start)) flags[index] |= REACHABLE;
      for (const instruction of item.list) {
        const operands = instruction.operands.map(operand => `${operand.name}=${operand.value}`).join(' ');
        parts.push(`${hex(instruction.offset)} ${instruction.mnemonic}${operands ? ` ${operands}` : ''}\n`); rowIndex += 1;
      }
    });
    const roots = [...new Set(report.cfg.entries.filter(entry => entry.status === 'resolved' && blockOf.has(entry.offset)).map(entry => blockOf.get(entry.offset)))];
    return {count: blocks.length, offsets, ends, firstRow, rowCount, instructionCount: counts, flags,
      from: Int32Array.from(from), to: Int32Array.from(to), kind: Uint8Array.from(kind), labels: edgeLabels, rows: parts.join(''), roots: roots.length ? roots : [0],
      title: report.image.image_id, status: 'decoded', instructions: instructions.length, omissions: [], evidence: 'declared',
      notice: 'cfg.complete is false. Declared edges are not observed execution.'};
  }

  /** Occurrence graph of a VM trace's retained steps (vm_semantics.js
   * observedPath). A gap card has no edge on either side. */
  function vmObservedGraph(path) {
    const cards = [], from = [], to = [], kind = [], labels = [], parts = [];
    const indexOf = new Map(), gapAfter = new Map(path.gaps.map(gap => [gap.after_sequence, gap]));
    path.nodes.forEach((node, index) => {
      const gap = index ? gapAfter.get(node.sequence) : undefined;
      if (gap) { cards.push({gap}); parts.push(`${gap.missing_steps} gap missing execution unknown\n`); }
      indexOf.set(node.sequence, cards.length);
      cards.push({node}); parts.push(`${node.sequence.toString(16)} pc 0x${node.pc_before.toString(16)} op ${node.opcode}\n`);
    });
    for (const edge of path.edges) { from.push(indexOf.get(edge.from_sequence)); to.push(indexOf.get(edge.to_sequence)); kind.push(KIND.sequence); labels.push(null); }
    const count = cards.length;
    const offsets = new Float64Array(count), flags = new Uint32Array(count), firstRow = new Uint32Array(count), rowCount = new Uint32Array(count).fill(1);
    cards.forEach((card, index) => {
      firstRow[index] = index; offsets[index] = card.node ? card.node.sequence : 0;
      flags[index] = card.node ? REACHABLE : GAP;
      if (index === 0) flags[index] |= 1;
    });
    // Each run of consecutive sequences and each gap card is its own stacked
    // root, so the layout can never draw an edge across a missing step.
    const roots = cards.map((card, index) => (index === 0 || card.gap || cards[index - 1].gap) ? index : -1).filter(index => index >= 0);
    return {count, offsets, ends: offsets.slice(), firstRow, rowCount, instructionCount: rowCount.slice(), flags,
      from: Int32Array.from(from), to: Int32Array.from(to), kind: Uint8Array.from(kind), labels, rows: parts.join(''), roots, stackedRoots: true,
      title: path.identity.trace_id, status: path.coverage.complete ? 'decoded' : 'partial', instructions: path.nodes.length, omissions: [...path.warnings], evidence: 'observed',
      notice: 'Retained steps only. No edge crosses a gap. Not a static control-flow graph.', gaps: path.gaps.length};
  }

  function rowStarts(rows) {
    let lines = 0;
    for (let index = 0; index < rows.length; index += 1) if (rows.charCodeAt(index) === 10) lines += 1;
    if (rows.length && rows.charCodeAt(rows.length - 1) !== 10) lines += 1;
    const starts = new Uint32Array(lines + 1);
    let line = 0;
    for (let index = 0; index < rows.length; index += 1) if (index === 0 || rows.charCodeAt(index - 1) === 10) starts[line++] = index;
    starts[lines] = rows.length;
    return starts;
  }
  return {KIND, GAP, wasmGraph, vmStaticGraph, vmObservedGraph, rowStarts};
})();
