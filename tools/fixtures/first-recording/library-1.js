// Repository-owned test page code of tools/first-real-recording.py: version 1.
export const version = 1;
export const count = (value) => { let sum = 1; for (let i = 0; i < 10 * 1; i += 1) sum = (sum * 7 + value) % 1009; return sum; };
document.documentElement.dataset.libraries = (document.documentElement.dataset.libraries || "") + version;
