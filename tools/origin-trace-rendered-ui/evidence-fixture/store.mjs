// Store plumbing for the rendered UI fixture: digests, hex payloads, blobs
// and artifact records, JSON Lines, and the golden native Wasm stores copied
// in whole.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const hex = text => Buffer.from(text, 'utf8').toString('hex');

async function writeBlob(root, bytes) {
  const hash = sha256(bytes);
  await writeFile(join(root, 'blobs', `${hash}.bin`), bytes);
  return hash;
}

async function artifact(root, fields, bytes) {
  const hash = await writeBlob(root, bytes);
  return {protocol_version: 1, parent_artifact_id: '0', creator_event_id: '0', execution_context_id: '1',
    capture_origin: 'unknown', mime_type: 'application/octet-stream', sensitive: false, ...fields,
    byte_size: bytes.length, sha256: hash, content_path: `blobs/${hash}.bin`};
}

function jsonLines(text) {
  return text.trim().split('\n').filter(Boolean).map(line => JSON.parse(line));
}

// The exact evidence stores that `make native-wasm-golden-check` built from the
// actual C++ encoders and validated through the Rust workspace builder: one
// adapter-interpreted guest sample with its synchronous host child, and one
// physical br_table observation with the widest identities the wire allows.
// `make vm-observed-evidence` exports the observed-claims test store the same way.
async function goldenEvidence(root, store) {
  const artifacts = jsonLines(await readFile(join(store, 'manifest.jsonl'), 'utf8'));
  const events = jsonLines(await readFile(join(store, 'events.jsonl'), 'utf8'));
  assert(artifacts.length && events.length, `${store} must hold an exported golden store`);
  for (const record of artifacts) {
    const bytes = await readFile(join(store, record.content_path));
    assert.equal(sha256(bytes), record.sha256, `golden blob ${record.content_path}`);
    await writeFile(join(root, record.content_path), bytes);
  }
  return {artifacts, events};
}

export {sha256, hex, artifact, jsonLines, goldenEvidence};
