function p(input) {
  let h = 7;
  for (let i = 0; i < input.length; i++) {
    const c = input.charCodeAt(i);
    h = (h * 33 + c) % 65521;
    h = c < 97 ? h + 500 - c : h ^ (c & 15);
  }
  return h + "." + (((h * input.length) ^ (h + input.length)) % 9973) + ".";
}
