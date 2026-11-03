import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import Ajv from 'ajv/dist/2020.js';
import addFormats from 'ajv-formats';

const ajv = new Ajv({ strict: false });
addFormats(ajv);
const schema = JSON.parse(await readFile(new URL('../schemas/events/config-changed.v1.schema.json', import.meta.url)));
const validate = ajv.compile(schema);
const event = {
  collection: 'authz-generations', recordId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701',
  change: 'updated', version: 0, changedFields: [], parents: {},
};

test('authorization generation event requires a nonnull JSON-safe revision including zero', () => {
  for (const version of [0, 1, 9007199254740991]) assert.equal(validate({ ...event, version }), true);
  for (const version of [null, -1, 1.5, 9007199254740992]) assert.equal(validate({ ...event, version }), false);
  const { version, ...missing } = event;
  assert.equal(validate(missing), false);
  assert.equal(validate({ ...event, change: 'deleted' }), false);
  assert.equal(validate({ ...event, parents: { profile: event.recordId } }), false);
});

test('ordinary config events retain their positive-or-null version contract', () => {
  assert.equal(validate({ ...event, collection: 'fields', version: 0 }), false);
  assert.equal(validate({ ...event, collection: 'fields', version: 1 }), true);
  assert.equal(validate({ ...event, collection: 'tiers', version: null }), true);
});

// Official Cedar WASM uses the same4.14 language/strict validator as kn-routes. It
// needs no native linker and makes schema/example failures visible contract-first.
const { default: cedar } = await import('@cedar-policy/cedar-wasm/nodejs');
const edgeSchema = await readFile(new URL('../cedar/edge-route.cedarschema', import.meta.url), 'utf8');

test('every platform and tenant route policy example validates strictly against Cedar', async () => {
  for (const name of ['edge-route-policies', 'tenant-edge-route-policies']) {
    const doc = JSON.parse(await readFile(new URL(`../schemas/internal/${name}.v1.schema.json`, import.meta.url)));
    for (const example of doc.examples) {
      const answer = cedar.validate({ schema: example.schema ?? edgeSchema,
        policies: { staticPolicies: example.policies }, validationSettings: { mode: 'strict' } });
      assert.equal(answer.type, 'success', JSON.stringify(answer));
      assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
    }
  }
});

test('record schema generation template parses with the reserved empty group and share seam', async () => {
  const schema = await readFile(new URL('../cedar/record.cedarschema', import.meta.url), 'utf8');
  const answer = cedar.validate({ schema, policies: { staticPolicies: '' }, validationSettings: { mode: 'strict' } });
  assert.equal(answer.type, 'success', JSON.stringify(answer));
  assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
});


test('record identity-set policy validates strictly without record attribute values', async () => {
  const schema = await readFile(new URL('../cedar/record.cedarschema', import.meta.url), 'utf8');
  const policy = `permit(principal, action == Action::"read", resource) when {
    principal.tenant == Tenant::"example-tenant" && principal.profile.tenant == principal.tenant &&
    resource.tenant == principal.tenant &&
    (principal.profile.readCollections.contains(resource.id) ||
      (principal.platformAdmin && principal.profile.adminReadCollections.contains(resource.id)))
  };`;
  const answer = cedar.validate({ schema, policies: { staticPolicies: policy }, validationSettings: { mode: 'strict' } });
  assert.equal(answer.type, 'success', JSON.stringify(answer));
  assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
});
