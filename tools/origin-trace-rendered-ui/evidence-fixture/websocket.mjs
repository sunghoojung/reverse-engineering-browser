// WebSocket connections for the rendered UI fixture, copied from the recorded
// store tools/fixtures/native-websocket (protocol/native-websocket-v1.md) into
// this session: a chat that closed, one of 500 small messages, one Shields
// refused and one whose log lacks a segment. Identities and times are this
// session's; everything a message held is as recorded. The other requests here
// last two milliseconds, so eight seconds of sockets are told that much faster:
// the waterfall and the time range keep their scale.
import assert from 'node:assert/strict';
import {readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {jsonLines, sha256} from './store.mjs';

const CONNECTIONS = ['chat', 'many-small', 'blocked', 'lost-segment'];
// The browser and the page of these connections, in streams of their own, and
// the first of their artifact IDs.
export const SOCKET_PROCESSES = Object.freeze({42: 4801, 300: 4802});
const FIRST_ARTIFACT = 600;
const HEAD = 32;
const FASTER = 4096n;

// Every entry of a segment names its time, so the log keeps the clock of its records.
function retimeSegment(bytes, time) {
  const moved = Buffer.from(bytes);
  assert.equal(moved.toString('latin1', 0, 8), 'REBWSLOG');
  for (let at = HEAD; at < moved.length;) {
    moved.writeBigUInt64LE(time(moved.readBigUInt64LE(at + 16)), at + 16);
    at += HEAD + (moved[at + 3] & 1 ? Number(moved.readBigUInt64LE(at + 24)) : 0);
  }
  return moved;
}

export async function webSocketConnections(template, artifactsRoot) {
  const store = new URL('../../fixtures/native-websocket/content/', import.meta.url);
  const recorded = jsonLines(await readFile(new URL('events.jsonl', store), 'utf8'));
  const manifest = jsonLines(await readFile(new URL('artifacts/manifest.jsonl', store), 'utf8'));
  const truth = JSON.parse(await readFile(new URL('truth.json', store), 'utf8'));
  const browser = new Set(CONNECTIONS.map(name => truth.connections.find(connection => connection.name === name).request_id));
  const page = new Set(recorded.filter(event => browser.has(event.request_id) && event.type === 'request_started').map(event => String(event.initiator_request_id)));
  assert.equal(recorded[0].type, 'websocket_recorder');
  const kept = [], parents = new Set();
  for (const event of recorded) {
    // The recorder's start says that connections are looked for; its end counts those left out here too.
    const own = event.process_id === 300 ? page.has(event.request_id) : browser.has(event.request_id) || event === recorded[0] ||
      (['artifact_captured', 'artifact_capture_failed'].includes(event.type) && parents.has(event.parent_event_id));
    if (!own) continue;
    kept.push(event);
    if (event.process_id === 42) parents.add(event.sequence_number);
  }
  const start = BigInt(recorded[0].monotonic_time_ns);
  const time = ns => BigInt(template.monotonic_time_ns) + (BigInt(ns) - start) / FASTER;
  const sequences = new Map(), counts = {42: 0, 300: 0};
  for (const event of kept) sequences.set(`${event.process_id}:${event.sequence_number}`, String(counts[event.process_id] += 1));
  const sequence = (process, number) => number === '0' ? '0' : sequences.get(`${process}:${number}`);
  const named = new Set(kept.map(event => event.artifact_id)), digests = new Map();
  const urls = new Map(truth.connections.map(connection => [connection.request_id, connection.url]));
  const artifactId = id => id === '0' ? '0' : String(FIRST_ARTIFACT + Number(id));
  const artifacts = [];
  for (const record of manifest.filter(entry => named.has(entry.artifact_id))) {
    let bytes = await readFile(new URL(`artifacts/${record.content_path}`, store));
    if (record.kind === 'websocket_messages') bytes = retimeSegment(bytes, time);
    const digest = sha256(bytes);
    digests.set(record.artifact_id, digest);
    await writeFile(join(artifactsRoot, 'blobs', `${digest}.bin`), bytes);
    // The browser stores equal headers once, for the first connection that had
    // them. Where that one is left out, they are of the first one here.
    const creator = kept.find(event => event.process_id === 42 && event.sequence_number === record.creator_event_id) ??
      kept.find(event => event.artifact_id === record.artifact_id);
    artifacts.push({...record, session_id: template.session_id, artifact_id: artifactId(record.artifact_id),
      url: urls.get(creator.request_id) ?? record.url, creator_event_id: sequence(42, creator.sequence_number), sha256: digest, content_path: `blobs/${digest}.bin`});
  }
  const events = kept.map(event => {
    let payload = event.payload;
    if (event.type === 'websocket_messages') {
      const bytes = Buffer.from(payload, 'hex');
      bytes.writeBigUInt64LE(time(bytes.readBigUInt64LE(72)), 72);
      if (digests.has(event.artifact_id)) Buffer.from(digests.get(event.artifact_id), 'hex').copy(bytes, 96);
      payload = bytes.toString('hex');
    }
    const process = SOCKET_PROCESSES[event.process_id];
    return {...event, session_id: template.session_id, process_id: process, thread_id: process,
      sequence_number: sequence(event.process_id, event.sequence_number), parent_event_id: sequence(event.process_id, event.parent_event_id),
      monotonic_time_ns: String(time(event.monotonic_time_ns)), artifact_id: artifactId(event.artifact_id),
      initiator_process_id: SOCKET_PROCESSES[event.initiator_process_id] ?? 0, payload};
  });
  assert(events.every(event => event.parent_event_id !== undefined), 'every parent is copied');
  assert(artifacts.every(artifact => artifact.creator_event_id !== undefined), 'every creator is copied');
  return {events, artifacts};
}
