// The script of the three kinds of worker. Each sends the dump of its own global.
'use strict';
importScripts('/walk.js', '/report.js');
reportGlobalShape({
  DedicatedWorkerGlobalScope: 'worker',
  SharedWorkerGlobalScope: 'shared-worker',
  ServiceWorkerGlobalScope: 'service-worker',
}[self[Symbol.toStringTag]]);
