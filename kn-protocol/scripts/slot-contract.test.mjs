// Spec p2/34: the shape of a slot target and the codes a slot write answers.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import { parse } from 'yaml'

const schema = JSON.parse(readFileSync('schemas/ui/ui-slot-target.v1.schema.json', 'utf8'))
const ajv = new Ajv2020({ strict: false })
const valid = ajv.compile(schema)

test('a target is a view without params or a component with them', () => {
  assert.equal(valid({ kind: 'view', ref: 'tenant.page' }), true)
  assert.equal(valid({ kind: 'component', ref: 'kn.action-button', params: { label: 'Go' } }), true)
  assert.equal(valid({ kind: 'view', ref: 'tenant.page', params: { a: 'b' } }), false)
  assert.equal(valid({ kind: 'redirect', ref: 'core.app' }), false)
})

test('a route binding is the only object with a $route member', () => {
  const target = (value) => ({ kind: 'component', ref: 'kn.action-button', params: { value } })
  assert.equal(valid(target({ $route: 'id' })), true)
  assert.equal(valid(target({ $route: 'id', extra: 1 })), false)
})

test('both refs are restrict edges', () => {
  const refs = schema.allOf.map((rule) => rule.then.properties.ref['x-kn-ref'])
  assert.deepEqual(refs.map((ref) => ref.type), ['ui-views', 'components'])
  assert.ok(refs.every((ref) => ref.onDelete === 'restrict'))
})

test('the catalog lists every slot code and diagnostic', () => {
  const codes = parse(readFileSync('errors.yaml', 'utf8')).constraints.map((entry) => entry.code)
  for (const code of ['slotViewMismatch', 'slotScope', 'slotSetupCode', 'slotDuplicate', 'slotTargetInactive']) {
    assert.ok(codes.includes(code), code)
  }
  const validation = JSON.parse(readFileSync('schemas/ui/view-validation.v1.schema.json', 'utf8'))
  for (const code of ['VIEW_FIELD_DUPLICATE', 'VIEW_FIELD_UNKNOWN', 'VIEW_FORM_REQUIRED_FIELD_MISSING']) {
    assert.ok(validation.$defs.code.enum.includes(code), code)
  }
})
