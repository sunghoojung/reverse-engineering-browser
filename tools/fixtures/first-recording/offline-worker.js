// Repository-owned test page code of tools/first-real-recording.py: the storage of offline.html.
onmessage = async ({ data: { blob, name } }) => {
  const read = new FileReaderSync(), told = [read.readAsText(blob).length, read.readAsDataURL(blob).length, read.readAsArrayBuffer(blob).byteLength];
  try { read.readAsText(null); } catch (error) { told.push(error.name.length); }
  const request = new XMLHttpRequest(); request.open("GET", "data.json?seed=7", false); request.responseType = "json"; request.send(); told.push(request.response.values.length);
  const root = await navigator.storage.getDirectory(), file = await root.getFileHandle(name, { create: true }), access = await file.createSyncAccessHandle();
  const text = new TextEncoder().encode("kept in a file"); told.push(access.write(text, { at: 2 }), access.getSize()); const back = new Uint8Array(4); told.push(access.read(back, { at: 2 }), back[0]); access.truncate(5); access.flush(); told.push(access.getSize()); access.close();
  told.push((await (await file.getFile()).text()).length); await root.removeEntry(name); const names = []; for await (const one of root.keys()) names.push(one); told.push(names.includes(name) ? 1 : 0);
  // The database, from this side.
  const base = await new Promise((go) => { indexedDB.open(name).onsuccess = (event) => go(event.target.result); }); told.push(base.version); const count = base.transaction("notes").objectStore("notes").count(); told.push(await new Promise((go) => { count.onsuccess = () => go(count.result); })); base.close();
  postMessage(told); close();
};
