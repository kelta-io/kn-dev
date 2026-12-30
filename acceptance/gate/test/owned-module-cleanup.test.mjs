import assert from 'node:assert/strict';
import test from 'node:test';
import { retryOwnedModuleCleanup } from '../../support/owned-module-cleanup.ts';

const stale = { status: 409, headers: {}, body: { errors: [{ code: 'PLAN_STALE' }] } };
const busy = { status: 503, headers: { 'retry-after': '1' }, body: { errors: [{ code: 'DATABASE_BUSY' }] } };
const applied = { status: 201, headers: {}, body: { data: { id: 'uninstalled' } } };

test('a stale plan and explicit busy rollback each cause a fresh plan/apply', async () => {
  const replies = [stale, busy, applied];
  const attempts = [];
  const started = Date.now();
  const result = await retryOwnedModuleCleanup(async () => {
    attempts.push(`fresh-plan-${attempts.length + 1}`);
    return replies.shift();
  });
  assert.equal(result, applied);
  assert.deepEqual(attempts, ['fresh-plan-1', 'fresh-plan-2', 'fresh-plan-3']);
  assert.ok(Date.now() - started >= 1250);
});

test('success, other refusals, mixed errors and invalid or over-budget Retry-After are final', async () => {
  const responses = [applied, { ...stale, status: 403 }, { ...stale, body: { errors: [{ code: 'MODULE_ALREADY_INSTALLED' }] } },
    { ...busy, body: { errors: [{ code: 'DATABASE_BUSY' }, { code: 'FORBIDDEN' }] } },
    { ...busy, headers: {} }, { ...busy, headers: { 'retry-after': 'invalid' } }, { ...busy, headers: { 'retry-after': '30' } }];
  for (const response of responses) {
    let calls = 0;
    assert.equal(await retryOwnedModuleCleanup(async () => { calls += 1; return response; }), response);
    assert.equal(calls, 1);
  }
});

test('persistent stale refusals stop after at most two repeats', async () => {
  let calls = 0;
  assert.equal(await retryOwnedModuleCleanup(async () => { calls += 1; return stale; }), stale);
  assert.equal(calls, 3);
});

test('a transport error never repeats an unknown apply outcome', async () => {
  let calls = 0;
  await assert.rejects(retryOwnedModuleCleanup(async () => { calls += 1; throw new Error('network lost'); }), /network lost/);
  assert.equal(calls, 1);
});
