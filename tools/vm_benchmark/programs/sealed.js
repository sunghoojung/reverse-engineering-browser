function p(input) {
  const every = [["mul", 33], ["with", 0], ["mix", 3], ["shift", 7], ["add", 4211], ["xor", 61681], ["with", 1], ["mix", 11], ["sub", 977], ["low", 4095], ["with", 2], ["less", 97], ["shift", 11], ["mix", 27]];
  const late = [["mul", 2741], ["mix", 19], ["sub", 12007], ["with", 1], ["shift", 3]];
  let h = 5;
  const round = (op, k, c) => {
    if (op === "mul") h = Math.imul(h, k) >>> 0;
    else if (op === "add") h = (h + k) >>> 0;
    else if (op === "sub") h = (h - k) >>> 0;
    else if (op === "xor") h = (h ^ k) >>> 0;
    else if (op === "mix") {
      const v = 0x9e37 + k * 0x2f1;
      h = Math.imul((h ^ v) >>> 0, v | 1) >>> 0;
    } else if (op === "shift") h = (h ^ (h >>> k)) >>> 0;
    else if (op === "with") h = (k === 0 ? h + c : k === 1 ? h ^ c : Math.imul(h, c)) >>> 0;
    else if (op === "low") h = (h + (h & k)) >>> 0;
    else h = (h + (c < k ? 1 : 0) + (h % k === c ? 1 : 0)) >>> 0;
  };
  for (let i = 0; i < input.length; i++) {
    const c = input.charCodeAt(i);
    for (const [op, k] of every) round(op, k, c);
    if (input.length > 16) for (const [op, k] of late) round(op, k, c);
  }
  return h + "." + (((h + input.length) >>> 0) % 9973) + ".";
}
