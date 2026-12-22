function p(input) {
  const rounds = [[33, 4211, 50021], [29, 913, 65521], [37, 2741, 40009], [31, 77, 30011], [41, 6007, 20011], [43, 1543, 60013], [23, 3301, 10007], [47, 5119, 45007], [19, 881, 35023], [53, 7001, 25013]];
  const late = [[59, 1299, 15013], [61, 2203, 55001], [67, 431, 12007], [71, 3511, 33013]];
  let h = 5;
  for (let i = 0; i < input.length; i++) {
    const c = input.charCodeAt(i);
    for (const [a, b, m] of rounds) h = ((h * a + c) ^ b) % m;
    if (input.length > 16) {
      for (const [a, b, m] of late) h = ((h * a + c) ^ b) % m;
      h += 1000;
    }
  }
  return h + ".";
}
