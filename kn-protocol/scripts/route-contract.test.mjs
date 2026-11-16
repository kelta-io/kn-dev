// Spec p2/33: the shape of a route target, the frame and the codes a route write answers.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import { parse } from 'yaml'

const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const ajv = new Ajv2020({ strict: false })
const target = ajv.compile(read('schemas/ui/ui-route-target.v1.schema.json'))

test('an external target is a url, never a ref', () => {
  assert.equal(target({ kind: 'external', url: 'https://example.com/' }), true)
  assert.equal(target({ kind: 'external', url: 'mailto:team@example.com', newTab: false }), true)
  assert.equal(target({ kind: 'external' }), false)
  assert.equal(target({ kind: 'external', url: 'https://example.com/', ref: 'core.app' }), false)
  assert.equal(target({ kind: 'external', url: 'https://example.com/', params: {} }), false)
})

test('every other kind is a ref, never a url', () => {
  assert.equal(target({ kind: 'redirect', ref: 'core.app.home' }), true)
  assert.equal(target({ kind: 'redirect' }), false)
  assert.equal(target({ kind: 'view', ref: 'core.routes', url: 'https://example.com/' }), false)
  assert.equal(target({ kind: 'component', ref: 'kn.record-list', newTab: true }), false)
})

test('the manifest frame carries nothing but its type', () => {
  const schema = read('schemas/realtime/realtime-server-message.v1.schema.json')
  const frame = ajv.compile({ ...schema, $id: undefined, oneOf: undefined, $ref: '#/$defs/manifestChanged' })
  assert.equal(frame({ type: 'manifest.changed' }), true)
  assert.equal(frame({ type: 'manifest.changed', collection: 'ui-routes' }), false)
})

test('the manifest carries a stamp', () => {
  const schema = read('schemas/ui/ui-manifest.v1.schema.json')
  assert.ok(schema.$defs.manifest.required.includes('attributes'))
  const version = new RegExp(schema.$defs.manifest.properties.attributes.properties.version.pattern)
  assert.ok(version.test('a'.repeat(64)))
  assert.equal(version.test('A'.repeat(64)), false)
})

test('every route code is in the catalog', () => {
  const codes = parse(readFileSync('errors.yaml', 'utf8')).constraints.map((entry) => entry.code)
  for (const code of [
    'routePathReserved',
    'routePathCollision',
    'routeNameReserved',
    'routeTargetUnavailable',
    'routeTargetInvalid',
    'routeParamUnbound',
    'routePermissionUnknown',
    'routeExternalInvalid',
    'routeAreaUnknown',
    'routeSetupCode',
    'routeSetupPermission',
  ]) {
    assert.ok(codes.includes(code), code)
  }
})
