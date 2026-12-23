// Counts in interface text, in one place so that one thing is never called
// "1 frames". Pages and workers load it before anything that writes a count.

/** `one` for a count of one, else `many`. A count is a number, a BigInt or
 * decimal digits. */
function countWord(count, one, many = `${one}s`) {
  return String(count) === '1' ? one : many;
}

/** A count with grouped digits and its word: "1 frame", "2,048 frames". */
function countText(count, one, many) {
  const exact = typeof count === 'string' && /^[0-9]+$/.test(count) ? BigInt(count) : count;
  const digits = typeof exact === 'number' || typeof exact === 'bigint' ? exact.toLocaleString('en-US') : String(exact);
  return `${digits} ${countWord(count, one, many)}`;
}
