function p(input) {
  let n = input.length;
  for (let i = 0; i < input.length; i++) {
    n = n + input.charCodeAt(i);
  }
  let steps = 0;
  let peak = n;
  while (n !== 1) {
    if (n % 2 === 0) {
      n = n / 2;
    } else {
      n = n * 3 + 1;
    }
    if (n > peak) {
      peak = n;
    }
    steps = steps + 1;
  }
  return steps * 100000 + peak;
}
