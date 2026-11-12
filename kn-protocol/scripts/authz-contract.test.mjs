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
  const policy = `permit(principal is User, action == Action::"read", resource) when {
    principal.tenant == Tenant::"example-tenant" && principal.profile.tenant == principal.tenant &&
    resource.tenant == principal.tenant &&
    (principal.profile.readCollections.contains(resource.id) ||
      (principal.platformAdmin && principal.profile.adminReadCollections.contains(resource.id)))
  };`;
  const answer = cedar.validate({ schema, policies: { staticPolicies: policy }, validationSettings: { mode: 'strict' } });
  assert.equal(answer.type, 'success', JSON.stringify(answer));
  assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
});

// P2/24: the three constant field policies, over the schema's generated shape.
const fieldPolicies = `permit(principal, action in [Action::"field.read", Action::"field.write"], resource is Field) when {
    principal.tenant == Tenant::"example-tenant" && resource.tenant == principal.tenant
  };
  forbid(principal, action == Action::"field.read", resource is Field) when {
    principal.profile.hiddenFields.contains(resource.id)
  };
  forbid(principal, action == Action::"field.write", resource is Field) when {
    principal.profile.hiddenFields.contains(resource.id) || principal.profile.readOnlyFields.contains(resource.id)
  };`;

test('field policies validate strictly and carry identities, never record values', async () => {
  const schema = await readFile(new URL('../cedar/record.cedarschema', import.meta.url), 'utf8');
  const answer = cedar.validate({ schema, policies: { staticPolicies: fieldPolicies }, validationSettings: { mode: 'strict' } });
  assert.equal(answer.type, 'success', JSON.stringify(answer));
  assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
  assert.match(schema, /No record field\s+\/\/ attributes are exposed/);
});

test('field policies decide hidden, read-only and default visible', async () => {
  const schema = await readFile(new URL('../cedar/record.cedarschema', import.meta.url), 'utf8');
  const uid = (type, id) => ({ type, id });
  const entities = [
    { uid: uid('Tenant', 'example-tenant'), attrs: {}, parents: [] },
    { uid: uid('Profile', 'p'), attrs: {
      tenant: { __entity: uid('Tenant', 'example-tenant') },
      readCollections: [], createCollections: [], editCollections: [], deleteCollections: [],
      adminReadCollections: [], adminCreateCollections: [], adminEditCollections: [], adminDeleteCollections: [],
      hiddenFields: ['hidden'], readOnlyFields: ['fixed'],
      ownerExemptCreate: false, ownerExemptRead: false, ownerExemptEdit: false, ownerExemptDelete: false,
      absentRead: [], absentCreate: [], absentEdit: [], absentDelete: [],
    }, parents: [] },
    { uid: uid('User', 'u'), attrs: {
      tenant: { __entity: uid('Tenant', 'example-tenant') }, profile: { __entity: uid('Profile', 'p') }, platformAdmin: true,
      callerType: 'INTERNAL',
    }, parents: [] },
    ...['hidden', 'fixed', 'open'].map((id) => ({
      uid: uid('Field', id), attrs: { tenant: { __entity: uid('Tenant', 'example-tenant') }, id }, parents: [],
    })),
  ];
  const decide = (action, field) => {
    const answer = cedar.isAuthorized({
      principal: uid('User', 'u'), action: uid('Action', action), resource: uid('Field', field), context: {},
      schema, validateRequest: true, policies: { staticPolicies: fieldPolicies }, entities,
    });
    assert.equal(answer.type, 'success', JSON.stringify(answer));
    return answer.response.decision;
  };
  assert.equal(decide('field.read', 'hidden'), 'deny');
  assert.equal(decide('field.write', 'hidden'), 'deny');
  assert.equal(decide('field.read', 'fixed'), 'allow');
  assert.equal(decide('field.write', 'fixed'), 'deny');
  assert.equal(decide('field.read', 'open'), 'allow');
  assert.equal(decide('field.write', 'open'), 'allow');
});

test('field security errors are catalogued', async () => {
  const errors = await readFile(new URL('../errors.yaml', import.meta.url), 'utf8');
  assert.match(errors, /- code: fieldGrantsClosed\n\s+since: p2\/24/);
  assert.match(errors, /`source\.header` `If-Match`/);
  assert.match(errors, /null or equal to the stored value included, by any caller/);
});

// P2/25: the record permits, the guest permits and the owner template, in the generated shape.
const ownerPolicies = `permit(principal is User, action == Action::"read", resource) when {
    principal.tenant == Tenant::"example-tenant" && resource.tenant == principal.tenant &&
    (principal.profile.readCollections.contains(resource.id) ||
      (principal.callerType != "PORTAL" && principal.profile.absentRead.contains(resource.id)) ||
      (principal.platformAdmin && principal.profile.adminReadCollections.contains(resource.id)))
  };
  permit(principal is Guest, action == Action::"read", resource) when {
    principal.tenant == Tenant::"example-tenant" && resource.tenant == principal.tenant &&
    principal.profile.readCollections.contains(resource.id)
  };
  forbid(principal is User, action == Action::"edit", resource) when {
    principal.callerType == "PORTAL" && resource.config
  };
  forbid(principal is User, action == Action::"read", resource is c_6974656d73) when {
    principal.callerType == "PORTAL" || !principal.profile.ownerExemptRead
  } unless { resource has owner && resource.owner == principal };
  forbid(principal is Guest, action == Action::"read", resource is c_6974656d73);`;

test('owner, guest and portal policies validate strictly against the record schema', async () => {
  const schema = await readFile(new URL('../cedar/record.cedarschema', import.meta.url), 'utf8');
  const answer = cedar.validate({ schema, policies: { staticPolicies: ownerPolicies }, validationSettings: { mode: 'strict' } });
  assert.equal(answer.type, 'success', JSON.stringify(answer));
  assert.deepEqual(answer.validationErrors, [], JSON.stringify(answer));
});

test('guest route policy document field is optional, closed and names a profile', async () => {
  const doc = JSON.parse(await readFile(new URL('../schemas/internal/tenant-edge-route-policies.v1.schema.json', import.meta.url)));
  // `moduleRoutes` (kn-dev spec p4/06 C8) names the edge route schema, so that schema is loaded
  // and the document is compiled without its `$id` through the absolute reference.
  const edgeRoute = JSON.parse(await readFile(new URL('../schemas/internal/edge-route.v1.schema.json', import.meta.url)));
  if (!ajv.getSchema(edgeRoute.$id)) ajv.addSchema(edgeRoute);
  const anonymous = JSON.stringify({ ...doc, $id: undefined, examples: undefined }).replaceAll('"edge-route.v1.schema.json#', `"${edgeRoute.$id}#`);
  const check = ajv.compile(JSON.parse(anonymous));
  const { moduleRoutes, ...example } = doc.examples[0];
  assert.equal(check(example), true, 'an old document without guest or moduleRoutes stays valid');
  assert.equal(check({ ...example, moduleRoutes }), true);
  const guest = { enabled: true, profileId: example.tenantId };
  assert.equal(check({ ...example, guest }), true);
  assert.equal(check({ ...example, guest: { enabled: true } }), false);
  assert.equal(check({ ...example, guest: { ...guest, budget: 1 } }), false);
});
