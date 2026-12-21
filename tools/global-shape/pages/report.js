// Sends one dump to the server that served the page.
'use strict';
const reportGlobalShape = (name) => {
  const begin = performance.now();
  const dump = describeGlobalShape(globalThis);
  const milliseconds = Math.round(performance.now() - begin);
  return fetch(`/dump/${name}?${milliseconds}`, { method: 'POST', body: JSON.stringify(dump) });
};
