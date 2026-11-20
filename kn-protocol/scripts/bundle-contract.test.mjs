import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createHash } from 'node:crypto'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import formats from 'ajv-formats'
import { bundleDigest, seedId, tar, SEED_NAMESPACE } from './bundle.mjs'

const read = (p) => JSON.parse(readFileSync(new URL('../' + p, import.meta.url)))
const bundle = read('schemas/config/bundle.v1.schema.json')
const plan = read('schemas/config/config-plan.v1.schema.json')
const ajv = new Ajv({ strict: false })
formats(ajv)
ajv.addSchema(bundle)
ajv.addSchema(read('schemas/config/sandbox.v1.schema.json'))
ajv.addSchema(plan)
const of = (schema, name) => ajv.getSchema(schema.$id + '#/$defs/' + name)
const h = 'a'.repeat(64)
const manifest = { formatVersion: 1, name: 'crm', version: '1.0.0', title: 'CRM', requires: {} }
const file = { path: 'tree/collections/k~accounts.json', content: '{}\n' }

test('the manifest is closed', () => {
  const valid = of(bundle, 'Manifest')
  assert.equal(valid(manifest), true)
  assert.equal(valid({ ...manifest, extra: 1 }), false)
  assert.equal(valid({ ...manifest, name: 'CRM' }), false)
  assert.equal(valid({ ...manifest, version: '1.0' }), false)
  assert.equal(valid({ ...manifest, formatVersion: 2 }), false)
  assert.equal(valid({ ...manifest, requires: { platform: '>=0.36.0', bundles: [{ name: 'base', version: '1.0.0' }] } }), true)
  assert.equal(valid({ ...manifest, requires: { modules: [] } }), false)
})

test('seed records name seed keys, never ids', () => {
  const valid = of(bundle, 'SeedRecord')
  assert.equal(valid({ collection: 'contacts', key: 'jane', attributes: {}, relationships: { account: { collection: 'accounts', key: 'acme' } } }), true)
  assert.equal(valid({ collection: 'contacts', key: 'jane', attributes: {}, relationships: { account: { id: h } } }), false)
  assert.equal(valid({ collection: 'contacts', key: 'Jane', attributes: {} }), false)
  assert.equal(of(bundle, 'SeedFile')({ key: 'jane', attributes: {} }), true)
})

test('plan, apply and approval take a bundle, never an archive', () => {
  const planRequest = of(plan, 'PlanRequestDocument')
  assert.equal(planRequest({ data: { type: 'config-plans', attributes: { files: [file], bundle: { manifest, seed: [] } } } }), true)
  assert.equal(planRequest({ data: { type: 'config-plans', attributes: { files: [file], archive: 'H4sI' } } }), false)
  assert.equal(of(plan, 'ApplyRequestDocument')({ data: { type: 'config-applies', attributes: { files: [file], planDigest: h, bundle: { manifest } } } }), true)
  assert.equal(of(plan, 'ApprovalRequestDocument')({ data: { type: 'config-approvals', attributes: { files: [file], planDigest: h, bundle: { manifest } } } }), true)
})

test('a bundle plan lists provenance decisions and seed counts', () => {
  const step = (action) => ({ action, type: 'collections', key: 'accounts', destructive: false, blocked: false, sharedLock: false, ddl: [], cascade: [], changes: [] })
  const attributes = {
    digest: h, treeDigest: h, baseDigest: h, environment: 'default', mode: 'merge', empty: false, destructive: false,
    touchesAdministrators: false, selfLockout: false, steps: ['adopt', 'keep-modified', 'keep-deleted', 'orphan'].map(step),
    access: [], blocked: [], unwritable: [],
    bundle: { name: 'crm', version: '1.1.0', installedVersion: '1.0.0', digest: h, install: true, seed: { create: 2, keep: 1, keepDeleted: 1, record: 0 } },
  }
  assert.equal(of(plan, 'PlanDocument')({ data: { type: 'config-plans', id: h, attributes } }), true)
  assert.equal(of(plan, 'PlanDocument')({ data: { type: 'config-plans', id: h, attributes: { ...attributes, bundle: { ...attributes.bundle, seed: { create: 1, values: [] } } } } }), false)
})

test('a bundle apply records partial and says why', () => {
  const attributes = { environment: 'default', mode: 'merge', treeDigest: h, planDigest: h, baseDigest: h, outcome: 'partial', counts: { create: 1, adopt: 1 }, destructiveCount: 0, startedAt: '2026-11-07T00:00:00Z', bundle: { name: 'crm', version: '1.0.0' } }
  const document = of(plan, 'ApplyDocument')
  assert.equal(document({ data: { type: 'config-applies', id: 'x', attributes }, meta: { outcome: 'seed-failed', seed: { created: 0, recorded: 0 }, error: { code: 'VALIDATION_FAILED', detail: 'x' } } }), true)
  assert.equal(document({ data: { type: 'config-applies', id: 'x', attributes }, meta: { outcome: 'half' } }), false)
})

test('the config state is a singleton', () => {
  const valid = of(plan, 'ConfigStateDocument')
  assert.equal(valid({ data: { type: 'config-states', id: 'current', attributes: { mode: 'off', lastApply: null, changesSinceApply: null } } }), true)
  assert.equal(valid({ data: { type: 'config-states', id: 'current', attributes: { mode: 'block', lastApply: { id: '019a3d6e-1111-7c3a-9b1e-4d2f8a6c0001', finishedAt: '2026-11-07T00:00:00Z' }, changesSinceApply: 3 } } }), true)
  assert.equal(valid({ data: { type: 'config-states', id: 'current', attributes: { mode: 'strict', lastApply: null, changesSinceApply: null } } }), false)
})

test('the bundle vectors follow the rules', () => {
  const vectors = read('schemas/config/36-bundle-vectors.json')
  assert.equal(vectors.seedNamespace, SEED_NAMESPACE)
  for (const v of vectors.digests) assert.equal(bundleDigest(v.manifest, v.seed), v.digest, v.name)
  for (const v of vectors.seedIds) assert.equal(seedId(v.bundle, v.collection, v.key), v.id)
  assert.notEqual(vectors.seedIds[0].id, vectors.seedIds[2].id)
  for (const v of vectors.tars) {
    const bytes = tar(v.files)
    assert.equal(bytes.length, v.bytes, v.name)
    assert.equal(createHash('sha256').update(bytes).digest('hex'), v.sha256, v.name)
    assert.deepEqual(bytes.subarray(bytes.length - 1024), Buffer.alloc(1024))
  }
})

test('bundle settings bound clients, and the git mode is a guard', () => {
  const { records } = read('packages/core/platform/setting-definitions.json')
  const byKey = new Map(records.map((r) => [r.key, r]))
  assert.equal(byKey.get('bundle.max-unpacked-bytes').default, 33554432)
  assert.equal(byKey.get('bundle.max-files').default, 40000)
  assert.equal(byKey.get('bundle.max-files').exposure, 'client')
  const git = byKey.get('config.managed-by-git')
  assert.deepEqual(git.allowedScopes, ['tenant'])
  assert.equal(git.guard, true)
  assert.equal(git.exposure, 'client')
})
