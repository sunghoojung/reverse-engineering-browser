function p(input) {
  let h = 4213;
  for (let i = 0; i < input.length; i++) {
    h = ((h * 31 + input.charCodeAt(i)) ^ 4213) % 100003;
  }
  return h + ".";
}
