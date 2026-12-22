function p(input) {
  let h = 2166;
  for (let i = 0; i < input.length; i++) {
    let c = input.charCodeAt(i);
    if (c % 2 === 0) {
      h = (h * 31 + c) % 1000003;
    } else {
      h = (h ^ (c << 3)) % 1000003;
    }
  }
  return h;
}
