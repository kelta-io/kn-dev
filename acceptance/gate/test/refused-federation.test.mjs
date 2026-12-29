import assert from 'node:assert/strict';
import test from 'node:test';
import { observeFederatedRefusal } from '../../auth/support/refused-federation.ts';
import { expectNoCode } from '../../support/no-code.ts';

const unavailable = { callback: { status: 503, headers: { 'retry-after': '1' } }, code: null };
const refused = { callback: { status: 200, headers: {} }, code: null };

test('a failure-floor 503 begins one fresh sign-in after verifying the earlier refusal', async () => {
  const steps = [];
  let calls = 0;
  const started = Date.now();
  const result = await observeFederatedRefusal(async () => {
    steps.push('fresh');
    return ++calls === 1 ? unavailable : refused;
  }, async (run) => { expectNoCode(run.code); steps.push('verify'); });
  assert.equal(result, refused);
  assert.deepEqual(steps, ['fresh', 'verify', 'fresh', 'verify']);
  assert.ok(Date.now() - started >= 1000);
});

test('other terminal responses are returned without beginning another attempt', async () => {
  const replies = [refused, { ...unavailable, callback: { status: 400, headers: {} } },
    { ...unavailable, callback: { status: 503, headers: {} } }];
  for (const reply of replies) {
    let calls = 0;
    assert.equal(await observeFederatedRefusal(async () => { calls += 1; return reply; }, async (run) => expectNoCode(run.code)), reply);
    assert.equal(calls, 1);
  }
});

test('an attempted refusal that grants a code fails immediately without replay or disclosure', async () => {
  let calls = 0;
  const run = { ...unavailable, code: new URL('https://example.test/callback?code=synthetic-code') };
  await assert.rejects(observeFederatedRefusal(async () => { calls += 1; return run; }, async (result) => expectNoCode(result.code)),
    (error) => error.message.includes('client got a code') && !error.message.includes('synthetic-code'));
  assert.equal(calls, 1);
});

test('a persistent unavailable response stops after at most two fresh retries', async () => {
  let calls = 0;
  let verified = 0;
  assert.equal(await observeFederatedRefusal(async () => { calls += 1; return unavailable; }, async (run) => { expectNoCode(run.code); verified += 1; }), unavailable);
  assert.equal(calls, 3);
  assert.equal(verified, 3);
});
