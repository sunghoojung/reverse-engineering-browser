"use strict";
importScripts("/surface.js");
const realm = describeRealm(self);
postMessage({
  "worker.globals": realm.globals,
  "worker.interfaces": realm.interfaces,
  "worker.userAgent": navigator.userAgent,
  "worker.languages": [...navigator.languages],
  "worker.hardwareConcurrency": navigator.hardwareConcurrency,
  "worker.stack": new Error("worker").stack,
});
