import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import formats from 'ajv-formats'
const read = (p) => JSON.parse(readFileSync(new URL('../' + p, import.meta.url)))
const schema = read('schemas/config/config-plan.v1.schema.json')
const ajv = new Ajv({ strict: false })
formats(ajv)
ajv.addSchema(read('schemas/config/bundle.v1.schema.json'))
ajv.addSchema(read('schemas/config/sandbox.v1.schema.json'))
ajv.addSchema(schema)
const validate = (name) => ajv.getSchema(schema.$id + '#/$defs/' + name)
const h = 'a'.repeat(64)
const file = { path: 'collections/k~acc.json', content: '{}\n' }

const canonical = (value) => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`
  if (value !== null && typeof value === 'object') {
    return `{${Object.keys(value).sort().map((k) => `${JSON.stringify(k)}:${canonical(value[k])}`).join(',')}}`
  }
  return JSON.stringify(value)
}
const digest = (domain, value) => createHash('sha256').update(Buffer.from(domain, 'latin1')).update(canonical(value)).digest('hex')

test('requests are closed and an apply names a digest', () => {
  const plan = validate('PlanRequestDocument')
  assert.equal(plan({ data: { type: 'config-plans', attributes: { files: [file], mode: 'full' } } }), true)
  assert.equal(plan({ data: { type: 'config-plans', attributes: { files: [file], tenantId: h } } }), false)
  assert.equal(plan({ data: { type: 'config-plans', attributes: { files: [file], mode: 'skip' } } }), false)
  const apply = validate('ApplyRequestDocument')
  assert.equal(apply({ data: { type: 'config-applies', attributes: { files: [file], planDigest: h } } }), true)
  assert.equal(apply({ data: { type: 'config-applies', attributes: { files: [file] } } }), false)
  assert.equal(validate('ApprovalRequestDocument')({ data: { type: 'config-approvals', attributes: { files: [], planDigest: h } } }), true)
})

test('the items form replaces files, never beside them (kn-dev spec p5/20 C1)', () => {
  const plan = validate('PlanRequestDocument')
  const apply = validate('ApplyRequestDocument')
  const entry = { configType: 'global-picklists', content: { name: 'priority' } }
  const ref = { type: 'global-picklists', key: 'old' }
  const doc = (type, attributes) => ({ data: { type, attributes } })
  assert.equal(plan(doc('config-plans', { items: [entry] })), true)
  assert.equal(plan(doc('config-plans', { deletes: [ref] })), true)
  assert.equal(plan(doc('config-plans', { items: [entry], deletes: [ref], mode: 'merge' })), true)
  assert.equal(plan(doc('config-plans', { items: [entry], files: [file] })), false)
  assert.equal(plan(doc('config-plans', { items: [entry], mode: 'full' })), false)
  assert.equal(plan(doc('config-plans', { mode: 'merge' })), false)
  assert.equal(plan(doc('config-plans', { items: [{ configType: 'x', content: ['no'] }] })), false)
  assert.equal(plan(doc('config-plans', { deletes: [{ type: 'x' }] })), false)
  assert.equal(apply(doc('config-applies', { items: [entry], planDigest: h, allowDestructive: true })), true)
  assert.equal(apply(doc('config-applies', { items: [entry] })), false)
  assert.equal(validate('ApprovalRequestDocument')(doc('config-approvals', { deletes: [ref], planDigest: h })), true)
})

test('a plan is a closed resource whose steps carry their flags', () => {
  const step = { action: 'delete', type: 'fields', key: 'acc:notes', destructive: true, blocked: false, sharedLock: false, ddl: [{ op: 'DropColumn', count: 1 }], cascade: [], changes: [] }
  const attributes = { digest: h, treeDigest: h, baseDigest: h, environment: 'default', mode: 'full', empty: false, destructive: true, touchesAdministrators: false, selfLockout: false, steps: [step], access: [], blocked: [], unwritable: [] }
  const document = validate('PlanDocument')
  assert.equal(document({ data: { type: 'config-plans', id: h, attributes } }), true)
  assert.equal(document({ data: { type: 'config-plans', id: h, attributes: { ...attributes, steps: [{ ...step, action: 'keep' }] } } }), false)
})

test('an unwritable step carries its reason (kn-dev spec p5/15 C8)', () => {
  const attributes = { digest: h, treeDigest: h, baseDigest: h, environment: 'default', mode: 'merge', empty: false, destructive: false, touchesAdministrators: false, selfLockout: false, steps: [], access: [], blocked: [], unwritable: [] }
  const document = validate('PlanDocument')
  const of = (unwritable) => document({ data: { type: 'config-plans', id: h, attributes: { ...attributes, unwritable } } })
  for (const reason of ['setting', 'permission', 'delegated', 'activation-needs-session', 'read-only']) {
    assert.equal(of([{ type: 'flows', key: 'f', reason }]), true, reason)
  }
  assert.equal(of([{ type: 'flows', key: 'f' }]), false)
  assert.equal(of([{ type: 'flows', key: 'f', reason: 'other' }]), false)
})

test('an apply names the install it acted through (kn-dev spec p5/15 C9)', () => {
  const attributes = { environment: 'default', mode: 'merge', treeDigest: h, planDigest: h, baseDigest: h, outcome: 'applied', counts: {}, destructiveCount: 0, startedAt: '2026-11-06T00:00:00Z' }
  const resource = validate('ApplyResource')
  const via = (data) => resource({ type: 'config-applies', id: 'x', attributes, relationships: { actorVia: { data } } })
  assert.equal(via(null), true)
  assert.equal(via({ type: 'users', id: '0190f0a0-0000-7000-8000-000000000001' }), true)
  assert.equal(via({ type: 'module-installs', id: '0190f0a0-0000-7000-8000-000000000001' }), false)
  assert.equal(resource({ type: 'config-applies', id: 'x', attributes, relationships: { other: { data: null } } }), false)
})

test('the apply log holds no file', () => {
  const attributes = { environment: 'default', mode: 'full', treeDigest: h, planDigest: h, baseDigest: h, outcome: 'failed', errorCode: 'PLAN_STALE', counts: {}, destructiveCount: 0, startedAt: '2026-11-06T00:00:00Z' }
  assert.equal(validate('ApplyResource')({ type: 'config-applies', id: 'x', attributes }), true)
  assert.equal(validate('ApplyResource')({ type: 'config-applies', id: 'x', attributes: { ...attributes, files: [] } }), false)
  assert.equal(validate('NoChanges')({ data: null, meta: { outcome: 'no-changes' } }), true)
})

test('the digest vectors follow the framing', () => {
  const vectors = read('schemas/config/31-plan-digest-vectors.json')
  for (const v of vectors.plan) assert.equal(digest('kn-config-plan\0v1\0', v.input), v.digest, v.name)
  for (const v of vectors.base) assert.equal(digest('kn-config-base\0v1\0', v.input), v.digest, v.name)
  assert.notEqual(vectors.plan[0].digest, vectors.plan[2].digest)
})

test('new setting definitions keep their scope rules', () => {
  const { records } = read('packages/core/platform/setting-definitions.json')
  const byKey = new Map(records.map((r) => [r.key, r]))
  assert.equal(byKey.get('config.apply.max-request-bytes').default, 33554432)
  assert.deepEqual(byKey.get('config.apply.destructive-by-pat').allowedScopes, ['tenant'])
  assert.equal(byKey.get('config.apply.destructive-by-pat').guard, true)
  assert.equal(byKey.get('config.managed-by-git').guard, true)
})
