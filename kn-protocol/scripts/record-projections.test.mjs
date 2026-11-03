import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import { recordAttributes } from './record-projections.mjs'

test('record projection accepts omitted/null optional attributes and retains required constraints', () => {
  const source = { $id: 'https://example.test/input', required: ['name'], properties: {
    name: { type: 'string', minLength: 1 }, description: { type: 'string' },
  } }
  const validate = new Ajv2020().compile(recordAttributes(source, 'https://example.test/read'))
  assert.equal(validate({ name: 'One' }), true)
  assert.equal(validate({ name: 'One', description: null }), true)
  assert.equal(validate({ name: null }), false)
  assert.equal(validate({ name: '' }), false)
  assert.equal(validate({ name: 'One', description: 123 }), false)
  assert.equal(validate({ name: 'One', surprise: true }), false)
  assert.deepEqual(source.properties.description, { type: 'string' })
})

test('manifest types retain generated fields without retired record aliases', () => {
  const generated = readFileSync(new URL('../packages/protocol/src/index.ts', import.meta.url), 'utf8')
  assert.doesNotMatch(generated, /export type (UiRoute|UiSetupCategory|SettingValue) =/)
  const route = generated.split('export type UiManifestRoute =')[1]?.split('\nexport type ')[0]
  assert.match(route, /target: UiRouteTarget/)
  assert.match(route, /description\?:.*null/)
  assert.match(generated, /export type AdminSettingValue =/)
})
