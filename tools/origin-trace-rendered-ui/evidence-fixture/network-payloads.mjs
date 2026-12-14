// Fixed-size native network payloads (protocol/native-network-v3.md and
// native-network-v2.md): request and response bodies, header blocks, cookie
// lists, script cookies and request targets, encoded as their producers write
// them.
import {createHash} from 'node:crypto';

function requestBodyPayload({state, content, bytes, contentType = 'application/json', captured = 0}) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 1;
  payload[5] = state;
  payload[6] = (content ? 1 : 0) | 2 | 16;
  payload[7] = contentType.length;
  payload.writeBigUInt64LE(BigInt(bytes.length), 8);
  payload.writeBigUInt64LE(BigInt(captured), 16);
  payload.writeUInt32LE(1, 24);
  createHash('sha256').update(bytes).digest().copy(payload, 32);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}

// protocol/native-network-v3.md: one header record per block.
function headerBlockPayload({source, block, status = 0, policy = 0, hop = 0, state = 1}) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = source;
  payload[5] = state;
  payload[6] = policy;
  payload.writeUInt32LE(block.toString().split('\r\n').length - 1, 8);
  payload.writeUInt32LE(block.length, 12);
  payload.writeUInt32LE(hop, 16);
  payload.writeUInt16LE(status, 20);
  // Only the browser's response block knows the remote endpoint.
  if (status && source === 1) {
    payload[7] = 4;
    payload.writeUInt16LE(8443, 22);
    Buffer.from([127, 0, 0, 1]).copy(payload, 24);
  }
  createHash('sha256').update(block).digest().copy(payload, 48);
  return payload.toString('hex');
}

// "Cookies" in protocol/native-network-v3.md: an RBCK list, its record and a
// renderer script_cookie write.
function cookieListBytes(direction, cookies) {
  const header = Buffer.alloc(16);
  header.write('RBCK', 0, 'latin1');
  header.writeUInt16LE(1, 4);
  header[6] = direction;
  header.writeUInt32LE(cookies.length, 8);
  return Buffer.concat([header, ...cookies.map(({strings, exclusions = 0n, flags = 0x07, sameSite = 3}) => {
    const fixed = Buffer.alloc(64);
    fixed.writeBigUInt64LE(exclusions, 0);
    fixed[24] = flags;
    fixed[25] = sameSite;
    fixed[26] = 2;
    fixed[27] = 2;
    fixed[28] = 2;
    fixed.writeInt32LE(443, 32);
    const parts = strings.map(text => Buffer.from(text));
    parts.forEach((part, index) => fixed.writeUInt32LE(part.length, 36 + index * 4));
    return Buffer.concat([fixed, ...parts]);
  })]);
}

function cookieListPayload(direction, bytes, count, blocked) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = direction;
  payload[5] = 1;
  payload.writeUInt32LE(count, 8);
  payload.writeUInt32LE(blocked, 12);
  payload.writeUInt32LE(bytes.length, 16);
  createHash('sha256').update(bytes).digest().copy(payload, 32);
  return payload.toString('hex');
}

function scriptCookiePayload(name, value) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 1;
  payload[5] = 2;
  payload.writeUInt32LE(1, 8);
  payload.writeUInt32LE(name.length, 12);
  payload.writeUInt32LE(value.length, 16);
  payload.writeUInt32LE(name.length + value.length + 8, 20);
  payload[24] = 1;
  payload.writeUInt32LE(77, 28);
  payload.writeUInt32LE(1234, 32);
  createHash('sha256').update(value).digest().copy(payload, 72);
  payload.write(name, 104, 'latin1');
  return payload.toString('hex');
}

function responseBodyPayload(bytes, contentType = 'application/json') {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 1;
  payload[5] = 0x40;
  payload[6] = contentType.length;
  payload.writeBigUInt64LE(BigInt(bytes.length), 8);
  payload.writeBigUInt64LE(BigInt(bytes.length), 16);
  createHash('sha256').update(bytes).digest().copy(payload, 32);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}

// A version 1 response_body record an older browser's response body budget
// refused: no artifact, no captured bytes and no digest.
function budgetResponsePayload(length, contentType = 'application/json') {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 12;
  payload[5] = 0x40;
  payload[6] = contentType.length;
  payload.writeBigUInt64LE(BigInt(length), 8);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}

// Refused to keep the receiver's free-disk reserve: a version 2 request body
// read whole (bit 6) with no digest, and a version 3 response body with no
// artifact, captured bytes or digest.
function diskReserveRequestBodyPayload(length, contentType = 'application/json') {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(2, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 1;
  payload[5] = 13;
  payload[6] = 1 | 16 | 64;
  payload[7] = contentType.length;
  payload.writeBigUInt64LE(BigInt(length), 8);
  payload.writeUInt32LE(1, 24);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}
function diskReserveResponsePayload(length, contentType = 'application/json') {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(3, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = 13;
  payload[5] = 0x40;
  payload[6] = contentType.length;
  payload.writeBigUInt64LE(BigInt(length), 8);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}

// A version 2 request_target whose bytes past the prefix were not retained.
function requestTargetPayloadV2(target, retention) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(2, 0);
  payload.writeUInt16LE(128, 2);
  payload.writeUInt32LE(Buffer.byteLength(target), 4);
  payload[8] = 2;
  payload[9] = retention;
  payload.write(target.slice(0, 116), 12, 'utf8');
  return payload.toString('hex');
}

function requestTargetPayload(target) {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload.writeUInt32LE(Buffer.byteLength(target), 4);
  payload[8] = 2;
  payload.write(target.slice(0, 116), 12, 'utf8');
  return payload.toString('hex');
}

function responseBodyRecord(state, length, captured, digest, partial = 0, contentType = 'application/json') {
  const payload = Buffer.alloc(128);
  payload.writeUInt16LE(1, 0);
  payload.writeUInt16LE(128, 2);
  payload[4] = state;
  payload[5] = 0x40;
  payload[6] = contentType.length;
  payload.writeBigUInt64LE(BigInt(length), 8);
  payload.writeBigUInt64LE(BigInt(captured), 16);
  payload.writeUInt16LE(partial, 28);
  if (digest) digest.copy(payload, 32);
  payload.write(contentType, 64, 'ascii');
  return payload.toString('hex');
}

export {requestBodyPayload, headerBlockPayload, cookieListBytes, cookieListPayload, scriptCookiePayload, responseBodyPayload,
  budgetResponsePayload, diskReserveRequestBodyPayload, diskReserveResponsePayload, requestTargetPayloadV2, requestTargetPayload,
  responseBodyRecord};
