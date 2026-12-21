// The names a realm exposes: every global, and every property of every global
// constructor, prototype and namespace. The window and the worker share it.
"use strict";

function describeProperty(owner, name, key, descriptor) {
  const flags = `${descriptor.enumerable ? "e" : ""}${descriptor.configurable ? "c" : ""}${descriptor.writable ? "w" : ""}`;
  if (descriptor.get || descriptor.set) {
    return `${name}.${String(key)} ${descriptor.get ? "get" : ""}${descriptor.set ? "set" : ""} ${flags}`;
  }
  const value = descriptor.value;
  // Constants are the same for everyone; other values belong to other facts.
  const detail = typeof value === "function" ? `function/${value.length}`
    : typeof value === "number" && !descriptor.writable ? `number=${value}` : typeof value;
  return `${name}.${String(key)} ${detail} ${flags}`;
}

function describeRealm(realm) {
  const names = Object.getOwnPropertyNames(realm);
  const surface = [];
  const seen = new Set();
  const walk = (object, name) => {
    if (object === null || (typeof object !== "object" && typeof object !== "function") || seen.has(object)) return;
    seen.add(object);
    for (const key of Reflect.ownKeys(object)) {
      surface.push(describeProperty(object, name, key, Object.getOwnPropertyDescriptor(object, key)));
    }
  };
  for (const name of names) {
    // Only names the standard writes with a capital are interfaces or
    // namespaces; reading the others could run a getter.
    const descriptor = Object.getOwnPropertyDescriptor(realm, name);
    if (!/^[A-Z]/.test(name) || !("value" in descriptor)) continue;
    walk(descriptor.value, name);
    if (descriptor.value && descriptor.value.prototype) walk(descriptor.value.prototype, `${name}.prototype`);
  }
  return {
    globals: names.map((name) => describeProperty(realm, "global", name, Object.getOwnPropertyDescriptor(realm, name))).sort(),
    // The harness's own functions are declarations of this file and probe.js,
    // the same in both browsers.
    globalOrder: names,
    interfaces: surface.sort(),
  };
}
