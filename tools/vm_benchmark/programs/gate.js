function p(input) {
  if (input.length < 6 || input.charCodeAt(0) !== 107 || input.charCodeAt(1) !== 45) {
    return "no";
  }
  let sum = 0;
  for (let i = 2; i < input.length; i++) {
    sum = sum + input.charCodeAt(i) * i;
  }
  if (sum % 3 === 0) {
    return "yes";
  }
  return "no";
}
