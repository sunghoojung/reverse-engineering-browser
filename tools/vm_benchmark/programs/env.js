function p(input) {
  let h = 7 + navigator.hardwareConcurrency * 1009;
  for (let i = 0; i < input.length; i++) {
    h = (h * 131 + input.charCodeAt(i)) % 999983;
  }
  return h;
}
