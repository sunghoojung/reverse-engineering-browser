// The C++ core verdict on WebSocket records (tests/websocket_test.cpp
// --golden) must match the Python evidence validator and the UI's event model.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import fs from 'node:fs';
import {evidenceModelsSource} from './evidence-models-source.mjs';

const root = new URL('../', import.meta.url);
const exe = process.env.REB_WEBSOCKET_TEST ?? new URL('build/tests/websocket-test', root).pathname;
assert(fs.existsSync(exe), `missing ${exe}; build it with make build/tests/websocket-test`);
const model = new Function(`${evidenceModelsSource(root)}\nreturn {isBrokerEvent};`)();

const cases = JSON.parse(execFileSync(exe, ['--golden'], {encoding: 'utf8'}));
for (const type of ['websocket_recorder', 'websocket_opened', 'websocket_messages', 'websocket_closed']) {
  for (const valid of [true, false]) assert(cases.some(item => item.event.type === type && item.valid === valid), type);
}
const python = `import importlib.util,json,sys
s=importlib.util.spec_from_file_location('validator',sys.argv[1]);m=importlib.util.module_from_spec(s);s.loader.exec_module(m)
for event in json.load(sys.stdin):
  try: m.validate_event(event,1);print('true')
  except ValueError: print('false')`;
const verdicts = execFileSync('python3', ['-c', python, new URL('tools/validate-evidence-store.py', root).pathname],
  {input: JSON.stringify(cases.map(item => item.event)), encoding: 'utf8'}).trim().split('\n').map(value => value === 'true');
cases.forEach((item, index) => {
  assert.equal(verdicts[index], item.valid, `Python validator: ${item.name}`);
  assert.equal(model.isBrokerEvent(item.event), item.valid, `UI: ${item.name}`);
});

console.log(`PASS WebSocket wire: ${cases.length} C++ golden records agree with Python and the UI event model`);
