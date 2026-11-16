// Module redirect answers, `route.ui`, `moduleRoutes` and `stripe-v1` (kn-dev spec p4/12 → Contracts
// touched). The routes file's vectors (the `answer` member's refusals) run in validate.mjs.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const text = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const read = (path) => (path.endsWith('.json') ? JSON.parse(text(path)) : YAML.parse(text(path)))
const ajv = new Ajv2020({ strict: false, allErrors: true })
addFormats(ajv)

const routes = read('schemas/module/module-routes.v1.schema.json')
const manifest = read('schemas/ui/ui-manifest.v1.schema.json')
const plan = read('schemas/modules/tenant-module-plan.v1.schema.json')
const assertion = read('schemas/modules/module-call-assertion.v1.schema.json')
const fixtures = read('schemas/modules/conformance-fixtures.v1.schema.json')

test('the manifest and the plan state the routes file\'s answer shape', () => {
  const answer = routes.$defs.route.properties.answer
  const shape = ({ type, additionalProperties, required, properties }) => ({ type, additionalProperties, required, properties: { kind: properties.kind, hosts: { ...properties.hosts, description: undefined } } })
  assert.deepEqual(shape(manifest.$defs.moduleRouteEntry.properties.answer), shape(answer))
  assert.deepEqual(shape(plan.$defs.routeCapability.properties.answer), shape(answer))
})

test('a manifest lists module routes, and one without the member is still a manifest', () => {
  const entry = ajv.compile({ ...manifest.$defs.moduleRouteEntry, $defs: manifest.$defs })
  assert.equal(entry({ module: 'acc-billing', key: 'checkout-sessions', path: '/checkout-sessions', methods: ['POST'], answer: { kind: 'redirect', hosts: ['checkout.example.com'] } }), true)
  assert.equal(entry({ module: 'acc-billing', key: 'plans', path: '/plans', methods: ['GET'] }), true)
  assert.equal(entry({ module: 'acc-billing', key: 'plans', path: '/plans', methods: ['GET'], auth: 'public' }), false)
  assert.equal(entry({ module: 'acc-billing', key: 'x', path: '/x', methods: ['POST'], answer: { kind: 'redirect', hosts: ['203.0.113.7'] } }), false)
  const attributes = manifest.$defs.manifest.properties.attributes
  assert.equal(attributes.required.includes('moduleRoutes'), false)
  assert.equal(attributes.properties.moduleRoutes.items.$ref, '#/$defs/moduleRouteEntry')
})

test('the route claim takes ui, and only a URL without query or fragment', () => {
  const route = ajv.compile(assertion.$defs.route)
  const base = { key: 'checkout-sessions', url: 'https://platform.example.com/acme/modules/example/checkout-sessions' }
  assert.equal(route(base), true)
  assert.equal(route({ ...base, ui: 'https://app.example.com/acme' }), true)
  assert.equal(route({ ...base, ui: 'https://app.example.com/acme?next=x' }), false)
  assert.equal(route({ ...base, ui: 'javascript:alert(1)' }), false)
  assert.equal(route({ ...base, settings: { portalReturnPath: '/m/example/account' } }), true)
  assert.equal(route({ ...base, settings: 'x' }), false)
})

test('stripe-v1 signs timestamp.body only', () => {
  const sign = ajv.compile(fixtures.properties.routes.additionalProperties.properties.sign ?? {})
  const base = { header: 'Stripe-Signature', scheme: 'stripe-v1', secret: 'whsec_test' }
  assert.equal(sign({ ...base, payload: 'timestamp.body' }), true)
  assert.equal(sign({ ...base, payload: 'body' }), false)
})

test('the slice\'s errors are catalogued', () => {
  const errors = read('errors.yaml')
  const byCode = Object.fromEntries(errors.codes.map((error) => [error.code, error]))
  assert.equal(byCode.MODULE_ANSWER_REFUSED.status, 502)
  assert.equal(byCode.WRITABLE_BY_IMMUTABLE.status, 400)
  assert.ok(errors.meta.some((meta) => meta.key === 'route'))
  assert.equal(Object.keys(byCode).some((code) => code.startsWith('BILLING_')), false)
})
