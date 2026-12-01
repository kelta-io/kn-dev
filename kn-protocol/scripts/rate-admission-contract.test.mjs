import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
const read = path => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv({ strict: false })
addFormats(ajv)
const schema = read('schemas/internal/rate-admission.v1.schema.json')
ajv.addSchema(schema)
const shape = name => ajv.compile({ $ref: `${schema.$id}#/$defs/${name}` })
const id = '018f0000-0000-7000-8000-000000000001'
const base = { contextId: id, sequence: 1, closedThrough: 0, policyRevision: 'a'.repeat(64), timeoutMs: 250, method: 'GET', surface: 'app', path: '/acme/api/orders' }
const decision = { kind: 'decision', contextId: id, sequence: 1, policyRevision: 'a'.repeat(64), phase: 'postauth', realm: { kind: 'tenant', tenantId: id } }

test('a guest request has a tenant and no user', () => {
  const guest = shape('guest')
  assert.equal(guest({ ...base, kind: 'guest', tenantId: id }), true)
  assert.equal(guest({ ...base, kind: 'guest', tenantId: id, userId: id }), false)
})

test('no request can carry a rate or an exemption', () => {
  const postauth = shape('postauth')
  assert.equal(postauth({ ...base, kind: 'postauth', tenantId: id, userId: id }), true)
  assert.equal(postauth({ ...base, kind: 'postauth', tenantId: id, userId: id, exempt: true }), false)
  assert.equal(postauth({ ...base, kind: 'postauth', tenantId: id, userId: id, rate: 1 }), false)
})

test('a decision is coherent', () => {
  const check = shape('decision')
  const allow = { ...decision, decision: 'allow', limitingKey: 'none', burst: 5, remaining: 4, retryAfterMs: null }
  const deny = { ...decision, decision: 'deny', limitingKey: 'tenant', burst: 5, remaining: 0, retryAfterMs: 1000 }
  const zero = { ...deny, burst: 0, retryAfterMs: null }
  assert.equal(check(allow), true)
  assert.equal(check(deny), true)
  assert.equal(check(zero), true)
  assert.equal(check({ ...allow, burst: 0 }), false)
  assert.equal(check({ ...deny, retryAfterMs: null }), false)
  assert.equal(check({ ...deny, remaining: 1 }), false)
  assert.equal(check({ ...deny, limitingKey: 'generic-ip' }), false)
})

test('every budget seeds unlimited, but the URL client authorize budget', () => {
  const edge = read('modules/kn-edge/package/platform/setting-definitions.json').records
  const identity = read('modules/kn-identity/package/platform/setting-definitions.json').records
  const seeded = key => [...edge, ...identity].find(record => record.key === key)
  for (const key of ['edge.rate-limit.user-share', 'edge.rate-limit.pat-lookup-per-minute', 'identity.rate-limit.login-page-per-minute']) {
    assert.equal(seeded(key).default, null, key)
    assert.ok(seeded(key).schema.type.includes('null'), key)
  }
  // kn-dev spec p8/07 C8: the one seeded rule bounds what an anonymous authorize request from a
  // URL client can make kn-identity fetch (identity.authorize-url-client).
  assert.deepEqual(seeded('edge.rate-limit.ip-path-budgets').default, [
    { surface: 'issuer', pathPrefix: '/oauth2/authorize', urlClient: true, requestsPerMinute: 30, burst: 30 },
  ])
  assert.equal(seeded('edge.rate-limit.ip-path-budgets').schema['x-kn-check'], 'rate-limit-rules')
})

test('an unavailable reply names one closed reason', () => {
  const unavailable = shape('unavailable')
  for (const reason of ['no-authority', 'recovering', 'context', 'fenced', 'stale', 'clock', 'window', 'capacity', 'overflow', 'storage']) {
    assert.equal(unavailable({ reason }), true)
  }
  assert.equal(unavailable({ reason: 'other' }), false)
  assert.equal(unavailable({}), false)
})
