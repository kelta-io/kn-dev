import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
const read = path => JSON.parse(readFileSync(new URL(`../schemas/${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv({ strict: false })
const options = read('metadata/picklist-options.v1.schema.json')
const validate = ajv.compile(options)
test('picklists choose exactly one source, with no global overrides or unknown members', () => {
  for (const config of [{ values: [] }, { global: 'ticket_status' }, { values: [{ value: '🚀', label: 'Launch', active: false, color: '#aBc123' }], restricted: false }]) assert.equal(validate(config), true, JSON.stringify(validate.errors))
  for (const config of [{}, { values: [], global: 'x' }, { global: 'x', restricted: true }, { global: 'x', values: [] }, { values: [], sorted: true }, { values: [{ value: '', default: true }] }]) assert.equal(validate(config), false)
})
test('options enforce scalar lengths, colors, types, and dependency shape', () => {
  assert.equal(validate({ values: [{ value: '🚀'.repeat(255) }] }), true)
  for (const value of ['', '🚀'.repeat(256), 3, null]) assert.equal(validate({ values: [{ value }] }), false)
  for (const option of [{ value: 'x', label: '' }, { value: 'x', color: 'red' }, { value: 'x', active: 'false' }]) assert.equal(validate({ values: [option] }), false)
  assert.equal(validate({ values: [], dependency: { field: 'region', mapping: { EU: ['DE', 'FR'] } } }), true)
  for (const dependency of [{ field: 'region' }, { field: 'region', mapping: { EU: ['DE', 'DE'] } }, { field: 'region', mapping: { EU: [4] } }]) assert.equal(validate({ values: [], dependency }), false)
})
test('controller references scope to the owning field collection attribute', () => {
  const ref = options.properties.dependency.properties.field['x-kn-ref']
  assert.deepEqual(ref, { type: 'fields', by: 'key', scope: 'tenant', onDelete: 'restrict', within: { attribute: 'collectionId' } })
  const meta = read('config/config-type-schema.v1.schema.json')
  const check = ajv.compile({ $defs: meta.$defs, $ref: '#/$defs/ref' })
  assert.equal(check(ref), true)
  assert.equal(check({ ...ref, by: 'id' }), false)
  assert.equal(check({ ...ref, scope: 'platform' }), false)
  assert.equal(check({ ...ref, within: { attribute: 'collectionId', extra: true } }), false)
})
test('a value tone is one of five tones; color stays free (kn-dev spec ops/ui-ledger C5)', () => {
  for (const tone of ['success', 'info', 'warning', 'danger', 'neutral']) assert.equal(validate({ values: [{ value: 'x', tone, color: '#1c6b45' }] }), true, tone)
  for (const tone of ['red', 'Success', '', 4, null]) assert.equal(validate({ values: [{ value: 'x', tone }] }), false, String(tone))
})
