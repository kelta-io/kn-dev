import assert from 'node:assert/strict';
import test from 'node:test';
import { retryOwnedMetadataWrite } from '../../support/owned-metadata-write.ts';

const busy = { status: 503, headers: { 'retry-after': '1' }, body: { errors: [{ code: 'DATABASE_BUSY' }] } };
const created = { status: 201, headers: {}, body: { data: { id: 'owned-field' } } };

test('an explicit rollback response waits for Retry-After and retries positive setup once', async () => {
  let calls = 0;
  const started = Date.now();
  const result = await retryOwnedMetadataWrite(async () => (++calls === 1 ? busy : created));
  assert.equal(result, created);
  assert.equal(calls, 2);
  assert.ok(Date.now() - started >= 1000);
});

test('an already successful write and nonretryable or malformed refusals are returned unchanged', async () => {
  const replies = [
    created,
    { ...busy, status: 409 },
    { ...busy, body: { errors: [{ code: 'QUERY_TIMEOUT' }] } },
    { ...busy, body: { errors: [{ code: 'DATABASE_BUSY' }, { code: 'FORBIDDEN' }] } },
    { ...busy, headers: {} },
    { ...busy, headers: { 'retry-after': 'invalid' } },
    { ...busy, headers: { 'retry-after': '30' } },
  ];
  for (const reply of replies) {
    let calls = 0;
    assert.equal(await retryOwnedMetadataWrite(async () => { calls += 1; return reply; }), reply);
    assert.equal(calls, 1);
  }
});

test('a persistent database busy refusal is returned after at most two repeats', async () => {
  let calls = 0;
  assert.equal(await retryOwnedMetadataWrite(async () => { calls += 1; return busy; }), busy);
  assert.equal(calls, 3);
});

test('a transport error with an unknown write outcome is never repeated', async () => {
  let calls = 0;
  await assert.rejects(retryOwnedMetadataWrite(async () => { calls += 1; throw new Error('network lost'); }), /network lost/);
  assert.equal(calls, 1);
});
