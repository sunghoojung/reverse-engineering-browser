function p(input) {
  let n = Number(input);
  let h = 24301;
  while (n !== 0) {
    h = ((h ^ n) + 40499) >>> 0;
    h = Math.imul(h, 3);
    h = (h ^ (h >>> 7)) >>> 0;
    n = n - 1;
  }
  return h >>> 0;
}
