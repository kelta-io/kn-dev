import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import Ajv from 'ajv/dist/2020.js';
import addFormats from 'ajv-formats';
import YAML from 'yaml';

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const client = JSON.parse(read('schemas/realtime/realtime-client-message.v1.schema.json'));
const server = JSON.parse(read('schemas/realtime/realtime-server-message.v1.schema.json'));
const ajv = new Ajv({ strict: false });
addFormats(ajv);
const clientCheck = ajv.compile(client);
const serverCheck = ajv.compile(server);
const subscriptionId = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2901';
const watchGeneration = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2902';
const envelope = { subscriptionId, watchGeneration, sequence: '1' };
const messages = [
  { type: 'view.subscribed', ...envelope },
  { type: 'view.invalidated', ...envelope, reason: 'refresh' },
  { type: 'view.denied', ...envelope, code: 'VIEW_NOT_FOUND' },
  { type: 'view.unavailable', ...envelope },
];

test('view subscription is closed and uses bounded package-qualified natural keys', () => {
  const message = { type: 'view.subscribe', subscriptionId, view: 'core.work-queue' };
  assert.equal(clientCheck(message), true);
  for (const view of ['', 'work-queue', '../core.view', 'core.View', 'core.view\n', 'core.' + 'x'.repeat(96)]) {
    assert.equal(clientCheck({ ...message, view }), false, view);
  }
  assert.equal(clientCheck({ ...message, view: 'core.' + 'x'.repeat(95) }), true);
  for (const field of ['tenantId', 'userId', 'permission', 'collection', 'token', 'definition']) {
    assert.equal(clientCheck({ ...message, [field]: 'untrusted' }), false, field);
  }
  assert.equal(clientCheck({ type: 'view.unsubscribe', subscriptionId }), true);
  assert.equal(clientCheck({ type: 'view.unsubscribe', subscriptionId, view: message.view }), false);
});

test('every view frame requires canonical nonnil UUIDs, not anonymous collection identity', () => {
  for (const message of messages) {
    assert.equal(serverCheck(message), true);
    for (const key of ['subscriptionId', 'watchGeneration']) {
      for (const value of [null, '', '00000000-0000-0000-0000-000000000000', subscriptionId.toUpperCase()]) {
        assert.equal(serverCheck({ ...message, [key]: value }), false, `${message.type}/${key}`);
      }
      const missing = { ...message }; delete missing[key];
      assert.equal(serverCheck(missing), false);
    }
  }
  for (const subscriptionId of [null, '', '00000000-0000-0000-0000-000000000000', 'not-a-uuid']) {
    assert.equal(clientCheck({ type: 'view.unsubscribe', subscriptionId }), false);
  }
});

test('watch sequence preserves exact positive signed-i64 values without number coercion or wrap', () => {
  for (const message of messages) {
    for (const sequence of ['1', '9007199254740993', '9223372036854775807']) {
      assert.equal(serverCheck({ ...message, sequence }), true, sequence);
    }
    for (const sequence of [0, 1, null, '', '0', '01', '-1', '+1', '1.0', '1e2', '1\n', '1\r\n', ' 1', '1 ', '9223372036854775808', '10000000000000000000']) {
      assert.equal(serverCheck({ ...message, sequence }), false, String(sequence));
    }
  }
});

test('view invalidation is payload-free, all three reasons explicit, and denial cannot expose existence', () => {
  for (const reason of ['refresh', 'access', 'resync']) {
    assert.equal(serverCheck({ type: 'view.invalidated', ...envelope, reason }), true);
  }
  assert.equal(serverCheck({ type: 'view.invalidated', ...envelope, reason: 'updated' }), false);
  assert.equal(serverCheck({ type: 'view.denied', ...envelope, code: 'FORBIDDEN' }), false);
  for (const message of messages) {
    for (const field of ['view', 'title', 'definition', 'source', 'record', 'requiredPermission', 'token', 'detail', 'tenantId']) {
      assert.equal(serverCheck({ ...message, [field]: 'private' }), false, `${message.type}/${field}`);
    }
  }
});

test('legacy collection frames retain their wire behavior and examples all validate', () => {
  assert.equal(clientCheck({ type: 'subscribe', collection: 'orders', unknown: true }), true);
  assert.equal(serverCheck({ type: 'resync' }), true);
  for (const example of client.examples) assert.equal(clientCheck(example), true, JSON.stringify(clientCheck.errors));
  for (const example of server.examples) assert.equal(serverCheck(example), true, JSON.stringify(serverCheck.errors));
});

test('AsyncAPI exposes both view-watch operations on the existing authenticated socket', () => {
  const document = YAML.parse(read('asyncapi/realtime.v1.yaml'));
  assert.equal(document.channels.realtime.address, '/{slug}/ws/realtime');
  for (const name of ['viewSubscribe', 'viewUnsubscribe']) {
    assert.ok(document.channels.realtime.messages[name]);
    assert.ok(document.operations.sendSubscribe.messages.some(message => message.$ref.endsWith(`/${name}`)));
    assert.match(document.components.messages[name].payload.$ref, /realtime-client-message\.v1\.schema\.json#\/\$defs\/view/);
  }
});

test('decimal range validation agrees with exact bigint boundary arithmetic', () => {
  const values = new Set([0n, 1n, 9223372036854775807n, 9223372036854775808n]);
  for (let digits = 1n; digits <= 20n; digits++) {
    for (const offset of [-1n, 0n, 1n]) values.add(10n ** digits + offset);
  }
  let seed = 2917n;
  for (let i = 0; i < 512; i++) {
    seed = (seed * 6364136223846793005n + 1442695040888963407n) % (2n ** 64n);
    values.add(seed);
  }
  for (const value of values) {
    assert.equal(serverCheck({ ...messages[0], sequence: String(value) }),
      value > 0n && value <= 9223372036854775807n, String(value));
  }
});
