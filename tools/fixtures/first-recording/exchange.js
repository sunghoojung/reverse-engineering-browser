onmessage = async ({ data }) => {
  if (data.kind !== "double") return;
  let parts = 0;
  const counted = new TransformStream({ transform(part, out) { parts += 1; out.enqueue(part + 1); } });
  await data.sent.pipeThrough(counted).pipeTo(data.writable);
  postMessage({ parts });
};
