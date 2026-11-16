// kn-dev spec p4/10 C29, C31: the conformance kit's fixtures file and report.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import formats from 'ajv-formats'

const read = (p) => JSON.parse(readFileSync(new URL(`../${p}`, import.meta.url), 'utf8'))
const ajv = new Ajv({ strict: false, allErrors: true })
formats(ajv)
ajv.addSchema(read('schemas/module/manifest.v2.schema.json'))
ajv.addSchema(read('schemas/modules/event-delivery.v1.schema.json'))
const report = ajv.compile(read('schemas/modules/conformance-report.v1.schema.json'))
const fixtures = ajv.compile(read('schemas/modules/conformance-fixtures.v1.schema.json'))
const [reportExample] = read('schemas/modules/conformance-report.v1.schema.json').examples
const [fixturesExample] = read('schemas/modules/conformance-fixtures.v1.schema.json').examples

test('the examples are valid', () => {
  assert.equal(report(reportExample), true, JSON.stringify(report.errors))
  assert.equal(fixtures(fixturesExample), true, JSON.stringify(fixtures.errors))
})

test('a report check has one of four outcomes and an id as --only takes it', () => {
  const withCheck = (check) => ({ ...reportExample, checks: [check] })
  const check = { id: 'auth.valid', outcome: 'passed', detail: '', calls: [] }
  assert.equal(report(withCheck(check)), true)
  assert.equal(report(withCheck({ ...check, outcome: 'ok' })), false)
  assert.equal(report(withCheck({ ...check, id: 'Auth valid' })), false)
  assert.equal(report(withCheck({ ...check, id: 'auth' })), false)
  assert.equal(report(withCheck({ ...check, body: '{}' })), false, 'a check carries no body')
})

test('a report call records method, path, status and time only', () => {
  const call = { method: 'POST', path: '/actions/echo', status: 200, ms: 1 }
  const withCall = (c) => ({ ...reportExample, checks: [{ id: 'auth.valid', outcome: 'passed', detail: '', calls: [c] }] })
  assert.equal(report(withCall(call)), true)
  assert.equal(report(withCall({ ...call, headers: {} })), false)
  assert.equal(report(withCall({ ...call, status: 600 })), false)
})

test('fixtures: only version is required, and unknown members are refused', () => {
  assert.equal(fixtures({ version: 1 }), true)
  assert.equal(fixtures({}), false)
  assert.equal(fixtures({ version: 2 }), false)
  assert.equal(fixtures({ version: 1, hooks: {} }), false)
})

test('fixtures: a route body is text or base64, and a signature names its scheme', () => {
  const route = (r) => ({ version: 1, routes: { hook: r } })
  assert.equal(fixtures(route({ request: { body: { text: 'a' } } })), true)
  assert.equal(fixtures(route({ request: { body: { text: 'a', base64: 'YQ==' } } })), false)
  const sign = { header: 'Stub-Signature', scheme: 'hmac-sha256-hex', secret: 's', payload: 'body' }
  assert.equal(fixtures(route({ sign })), true)
  assert.equal(fixtures(route({ sign: { ...sign, scheme: 'md5' } })), false)
  assert.equal(fixtures(route({ sign: { ...sign, payload: 'headers' } })), false)
})

test('fixtures: a subscription event is a delivered record or catalog event', () => {
  const [delivery] = read('schemas/modules/event-delivery.v1.schema.json').examples ?? []
  if (delivery) assert.equal(fixtures({ version: 1, subscriptions: { s: { event: delivery.event } } }), true, JSON.stringify(fixtures.errors))
  assert.equal(fixtures({ version: 1, subscriptions: { s: { event: { type: 'x' } } } }), false)
})
