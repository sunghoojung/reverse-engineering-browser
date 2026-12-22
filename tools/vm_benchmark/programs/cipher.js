function p(input) {
  let key = "owlet";
  let out = "";
  let last = 113;
  for (let i = 0; i < input.length; i++) {
    let c = input.charCodeAt(i) ^ key.charCodeAt(i % key.length);
    c = (c + last + i * 7) & 255;
    last = c;
    out = out + c + ".";
  }
  return out;
}
