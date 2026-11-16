// kn-dev spec p4/13 C4, C18: the entitlement values, the `kn-billing.entitlements` port and the
// codes of the member-quota and one-writer rules.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

import { subsetProblems } from './event-input-schema.mjs'

const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const values = read('schemas/entitlements/values.v1.schema.json')
const vectors = read('schemas/entitlements/values-vectors.json')
const port = read('schemas/ports/kn-billing.entitlements.v1.schema.json')
for (const schema of [values, port, read('schemas/module/manifest.v2.schema.json')]) ajv.addSchema(schema)
const root = ajv.getSchema(values.$id)
const field = ajv.compile({ ...values.$defs.fieldSchema, $defs: undefined })

const LIMIT_BYTES = 16384

/** A test-built value for a `GENERATED:` marker. */
function build(value) {
  if (typeof value !== 'string' || !value.startsWith('GENERATED:')) return value
  const what = value.slice('GENERATED:'.length)
  if (what === 'chars-201') return 'x'.repeat(201)
  if (what === '101') return Array.from({ length: 101 }, (_, i) => `o${i}`)
  if (what === 'keys-201') return Object.fromEntries(Array.from({ length: 201 }, (_, i) => [`k${i}`, i]))
  if (what === 'size') return { options: Array.from({ length: 100 }, (_, i) => `${i}`.padStart(200, 'x')) }
  throw new Error(`unknown generator ${what}`)
}

/** The vector's value with its generated parts built. */
function materialize(vector) {
  const value = build(vector.value)
  if (vector.name === 'a list entry of 201 characters') return { options: [value] }
  if (vector.name === 'a list of 101 strings') return { options: value }
  return value
}

test('values.v1 compiles, its examples pass, and its fieldSchema stays inside kn-core\'s subset (C4)', () => {
  assert.ok(root, 'the schema compiles')
  for (const example of values.examples) assert.ok(root(example), JSON.stringify(root.errors))
  const nested = values.$defs.fieldSchema
  assert.deepEqual(subsetProblems(nested), [])
  assert.deepEqual(subsetProblems(nested.additionalProperties), [])
  assert.equal(values.maxProperties, 200)
  assert.equal(values.$defs.key.pattern, '^[a-z][a-z0-9-]{0,62}(\\.[a-z][a-z0-9-]{0,62}){0,3}$')
})

test('every valid vector passes the schema and the subset, and a value kind each way (C4)', () => {
  for (const vector of vectors.valid) {
    assert.ok(root(vector.value), `${vector.name}: ${JSON.stringify(root.errors)}`)
    assert.ok(field(vector.value), `${vector.name} (fieldSchema): ${JSON.stringify(field.errors)}`)
    assert.ok(Buffer.byteLength(JSON.stringify(vector.value)) <= LIMIT_BYTES, `${vector.name} is within the size limit`)
  }
})

test('every invalid vector fails where its `server` says, never silently (C4)', () => {
  for (const vector of vectors.invalid) {
    const value = materialize(vector)
    if (vector.server === 'size') {
      assert.ok(root(value) && field(value), `${vector.name}: only the server's size limit refuses it`)
      assert.ok(Buffer.byteLength(JSON.stringify(value)) > LIMIT_BYTES, `${vector.name} is over the size limit`)
    } else if (vector.server === 'subset') {
      assert.equal(root(value), false, `${vector.name} fails the root schema`)
      assert.equal(field(value), true, `${vector.name} is admitted by the subset: a server check refuses it`)
    } else {
      assert.equal(root(value), false, `${vector.name} fails the root schema`)
      assert.equal(field(value), false, `${vector.name} fails the subset too`)
    }
  }
  const sizes = vectors.invalid.filter((v) => v.server === 'size')
  assert.equal(sizes.length, 1)
})

test('an array is not a cap and null is no limit: the meanings are written down (C4)', () => {
  for (const sentence of ['`false` is 0', '`true` and `null` are no limit', 'an array is not a cap value', 'An absent key has no value either']) {
    assert.ok(values.description.includes(sentence), sentence)
  }
})

test('the kn-billing.entitlements port: a closed input and a closed output (C18)', () => {
  const input = ajv.getSchema(port.$id)
  const output = ajv.getSchema(`${port.$id}#/$defs/output`)
  for (const example of port.examples) assert.ok(input(example), JSON.stringify(input.errors))
  for (const example of port.$defs.output.examples) assert.ok(output(example), JSON.stringify(output.errors))
  const user = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02'
  assert.ok(input({ user }))
  assert.ok(!input({}), 'a user is required')
  assert.ok(!input({ user: 'not-a-uuid' }))
  assert.ok(!input({ user, tenantId: 'x' }), 'the tenant is the assertion\'s, not an input member')
  const good = port.$defs.output.examples[1]
  for (const member of Object.keys(good)) {
    const { [member]: _removed, ...rest } = good
    assert.ok(!output(rest), `${member} is always said`)
  }
  assert.ok(!output({ ...good, extra: 1 }))
  assert.ok(!output({ ...good, source: 'trial' }), 'source is one of four')
  for (const source of ['subscription', 'pass', 'default', 'none']) assert.ok(output({ ...good, source }), source)
  assert.ok(!output({ ...good, values: { 'Bad_Key': 1 } }), 'values follow values.v1')
  assert.ok(!output({ ...good, passes: [{ plan: 'p' }] }), 'a pass says when it ends, or null')
  assert.ok(output({ ...good, passes: [{ plan: 'p', expiresAt: null }] }))
})

test('kn-billing may declare the port in its manifest (C18)', () => {
  const provided = ajv.getSchema(`${read('schemas/module/manifest.v2.schema.json').$id}#/$defs/provided`)
  const declaration = {
    port: 'kn-billing.entitlements',
    version: 1,
    description: "A member's plan, passes and entitlement values",
    operations: [{ op: 'resolve', timeoutMs: 5000 }],
  }
  assert.ok(provided(declaration), JSON.stringify(provided.errors))
})

test('the new codes are catalogued: three 422 member-quota codes, a blocker, the discriminator (C3, C5, C6, C8)', () => {
  const catalog = YAML.parse(readFileSync('errors.yaml', 'utf8'))
  const code = (name) => catalog.codes.find((c) => c.code === name)
  for (const name of ['MEMBER_QUOTA_COLLECTION_INVALID', 'MEMBER_QUOTA_WHERE_INVALID', 'MEMBER_QUOTA_LIMIT']) {
    assert.equal(code(name)?.status, 422, name)
    assert.equal(code(name).since, 'p4/13')
  }
  const blocker = catalog.findings.find((c) => c.code === 'ENTITLEMENTS_WRITER_CONFLICT')
  assert.deepEqual(blocker?.kinds, ['blocker'])
  assert.equal(catalog.codes.some((c) => c.code === 'ENTITLEMENTS_WRITER_CONFLICT'), false, 'a finding is never also a code')
  assert.equal(code('MODULE_ID_RESERVED').status, 422)
  assert.ok(code('MODULE_ID_RESERVED').description.includes('`meta.id`'))
  const quota = code('QUOTA_EXCEEDED')
  for (const sentence of ['`meta.kind` is `member`', '`meta.entitlement`', '`meta.owner`', '`meta.kind: tenant`']) assert.ok(quota.description.includes(sentence), sentence)
  const keys = new Set(catalog.meta.map((m) => m.key))
  for (const key of ['kind', 'quota', 'entitlement', 'owner', 'writer', 'limit', 'used']) assert.ok(keys.has(key), `meta key ${key}`)
  const plan = read('schemas/modules/tenant-module-plan.v1.schema.json')
  assert.ok(JSON.stringify(plan).includes('ENTITLEMENTS_WRITER_CONFLICT'))
})

test("a manifest names a collection as a collection can be named, hyphen included (C19)", () => {
  const manifest = read('schemas/module/manifest.v2.schema.json')
  const definition = read('schemas/metadata/collection-definition.v1.schema.json')
  const name = definition.$defs?.collection?.properties?.name ?? definition.properties?.name
  assert.equal(manifest.$defs.collectionName.pattern, name.pattern, 'one grammar for a collection name')
  assert.equal(manifest.$defs.collectionName.maxLength, name.maxLength)
  const collection = new RegExp(manifest.$defs.collectionName.pattern)
  for (const ok of ['gadgets', 'user-entitlements', 'tenant-modules', 'member_quotas', 'a1-b_2']) assert.ok(collection.test(ok), ok)
  for (const bad of ['', '-x', '_x', '1x', 'User', 'a b', 'a.b', 'a/b']) assert.ok(!collection.test(bad), bad)
  const hook = new RegExp(manifest.$defs.hookCollection.pattern)
  assert.ok(hook.test('*') && hook.test('user-accounts') && !hook.test('**') && !hook.test('-x'))
  assert.equal(manifest.$defs.fieldName.pattern, '^[a-zA-Z][a-zA-Z0-9_]*$', 'a field name is unchanged')
})
