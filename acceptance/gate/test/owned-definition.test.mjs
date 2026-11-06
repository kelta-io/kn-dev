import assert from 'node:assert/strict';
import test from 'node:test';
import { waitForOwnedDefinition } from '../../support/owned-definition.ts';
const collection = { id: 'owned-uuid', name: 'owned_name' };
const valid = { status: 200, body: { data: { type: 'collection-definitions', id: collection.name, relationships: { collection: { data: { type: 'collections', id: collection.id } } } }, included: [{ type: 'collections', id: collection.id, attributes: { name: collection.name } }, { type: 'fields', id: 'field-uuid', attributes: { name: 'title' } }] } };
test('only exact owned UUID/name definition and fields complete the barrier', async () => {
  let calls = 0;
  await waitForOwnedDefinition(async (path, timeout) => {
    assert.equal(path, '/api/collection-definitions/owned_name?include=collection,fieldRecords');
    assert.ok(timeout > 0 && timeout <= 5000);
    calls++;
    if (calls === 1) return { ...valid, body: { ...valid.body, included: [] } };
    if (calls === 2) return { ...valid, body: { ...valid.body, included: valid.body.included.map(row => ({ ...row, id: 'foreign-uuid' })) } };
    if (calls === 3) return { ...valid, body: { ...valid.body, included: valid.body.included.map(row => ({ ...row, attributes: { name: 'foreign_name' } })) } };
    if (calls === 4) return { status: 403, body: {} };
    if (calls === 5) return { status: 503, body: {} };
    return valid;
  }, collection, { title: 'field-uuid' });
  assert.equal(calls, 7);
});
test('unexpected responses fail immediately without retry', async () => {
  let calls = 0;
  await assert.rejects(waitForOwnedDefinition(async () => { calls++; return { status: 401, body: {} }; }, collection), /HTTP 401/);
  assert.equal(calls, 1);
});
test('permanent fail-closed denial exhausts original five second budget', async () => {
  const started = Date.now();
  await assert.rejects(waitForOwnedDefinition(async () => ({ status: 403, body: {} }), collection), /within 5000 ms/);
  assert.ok(Date.now() - started < 5500);
});
