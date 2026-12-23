// Repository-owned test page code of tools/first-real-recording.py.
export const add = (value, more) => (value * 31 + more) % 1000003;
export const twice = (value) => add(add(value, 1), 2);
