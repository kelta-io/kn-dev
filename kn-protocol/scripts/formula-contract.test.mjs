import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
const read = path => JSON.parse(readFileSync(new URL(`../schemas/${path}`, import.meta.url)))
const ajv = new Ajv({ strict: false, allErrors: true })
addFormats(ajv)
for (const file of ['metadata/formula.v1.schema.json', 'metadata/formula-diagnostic.v1.schema.json', 'metadata/formula-environment.v1.schema.json', 'jsonapi/document.schema.json', 'jsonapi/error-document.schema.json', 'metadata/derive.v1.schema.json', 'core/formula-check.v1.schema.json']) ajv.addSchema(read(file))
test('computed entries have no physical storage type; physical entries require one', () => {
  const check = ajv.compile(read('metadata/field-type.v1.schema.json'))
  const formula = { key: 'FORMULA', displayName: 'Formula', computed: true, renderer: 'formula', search: 'none' }
  assert.equal(check(formula), true)
  for (const bad of [{ ...formula, storageType: 'text' }, { ...formula, storageConfig: { many: true } }, { ...formula, unique: true }, { ...formula, companions: [{ suffix: 'x', displayName: 'X', storageType: 'text' }] }, { key: 'CUSTOM_X', displayName: 'X' }, { key: 'CUSTOM_X', displayName: 'X', computed: false, storageType: null }]) assert.equal(check(bad), false)
  assert.equal(check({ key: 'CUSTOM_X', displayName: 'X', storageType: 'text' }), true)
})
test('formula configuration is closed, nonblank and has one immutable declared result type', () => {
  const check = ajv.getSchema(read('metadata/formula.v1.schema.json').$id)
  assert.equal(check({ expression: 'amount * 2', returnType: 'NUMBER' }), true)
  for (const bad of [{ expression: ' ', returnType: 'NUMBER' }, { expression: '1', returnType: 'DATE' }, { expression: '1', returnType: 'NUMBER', default: 1 }]) assert.equal(check(bad), false)
})
test('formula checks have typed diagnostics and explicit environment and budget metadata', () => {
  const id = '0192f1a2-b3c4-7d5e-8f70-8192a3b4c5d6'
  const check = ajv.compile({ $ref: `${read('core/formula-check.v1.schema.json').$id}#/$defs/response` })
  const attributes = { valid: true, inferredType: 'NUMBER', nullable: false, fieldRefs: ['amount'], diagnostics: [], environment: { now: '2026-01-15T12:00:00.000Z', tz: 'UTC' }, engineVersion: '1.0.0', tzdbVersion: '2026e', limits: { maxExpressionBytes: 65536, maxNesting: 512, maxEvaluationSteps: 1000000, maxOutputBytes: 1048576 }, preview: { value: '1234567890123456.12' } }
  const response = { jsonapi: { version: '1.1' }, data: { type: 'formula-checks', id, attributes } }
  assert.equal(check(response), true, JSON.stringify(check.errors))
  const invalid = structuredClone(response)
  invalid.data.attributes.valid = false
  assert.equal(check(invalid), false)
  delete invalid.data.attributes.preview
  invalid.data.attributes.diagnostics = [{ code: 'UNKNOWN_FIELD', message: 'Unknown field', position: 2 }]
  assert.equal(check(invalid), true, JSON.stringify(check.errors))
  const runtime = structuredClone(response)
  runtime.data.attributes.preview = { value: null, error: { code: 'DIVISION_BY_ZERO', message: 'Division by zero' } }
  assert.equal(check(runtime), true)
  runtime.data.attributes.preview.value = '#ERROR'
  assert.equal(check(runtime), false)
})
test('published formula config agrees with the actual Core-generated package definition', () => {
  const generated = read('metadata/package.v1.schema.json')
  const native = ajv.compile({ ...generated.$defs.FormulaSpec, $defs: generated.$defs })
  const published = ajv.getSchema(read('metadata/formula.v1.schema.json').$id)
  for (const value of [
    { expression: 'amount + 1', returnType: 'NUMBER' },
    { expression: 'null', returnType: 'TEXT' },
    { expression: 'true', returnType: 'BOOLEAN' },
    { expression: ' ', returnType: 'NUMBER' },
    { expression: '1', returnType: 'DOUBLE' },
    { expression: '1', returnType: 'NUMBER', hostFunction: 'forbidden' },
    { expression: '1' },
  ]) assert.equal(published(value), native(value), JSON.stringify(value))
  assert.equal(generated.$defs.FormulaSpec.properties.expression.maxLength, 1048576)
  assert.equal(read('metadata/formula.v1.schema.json').properties.expression.maxLength, 1048576)
})
test('a collection schema admits the formula properties kn-core generates (spec p2/16 C4)', () => {
  const meta = new Ajv({ strict: false, allErrors: true })
  addFormats(meta)
  meta.addSchema(read('config/config-type-schema.v1.schema.json'))
  const check = meta.compile(read('metadata/collection-type-schema.v1.schema.json'))
  const computed = (order, returnType, shape) => ({ title: `f${order}`, ...shape, readOnly: true, 'x-kn-computed': true,
    'x-kn-formula-return-type': returnType, 'x-kn-operators': [], 'x-kn-order': order, 'x-kn-field-type': 'FORMULA' })
  const schema = {
    $schema: 'https://json-schema.org/draft/2020-12/schema', title: 'Orders', type: 'object', additionalProperties: false, 'x-kn-type': 'orders',
    properties: {
      label: computed(0, 'TEXT', { type: ['string', 'null'] }),
      paid: computed(1, 'BOOLEAN', { type: ['boolean', 'null'] }),
      doubled: computed(2, 'NUMBER', { anyOf: [{ type: 'number' }, { type: 'string', pattern: '^-?(?:0|[1-9][0-9]*)(?:\\.[0-9]*[1-9])?$' }, { type: 'null' }], 'x-kn-numeric-string': true }),
    },
  }
  assert.equal(check(schema), true, JSON.stringify(check.errors))
  const without = (name, key) => { const copy = structuredClone(schema); delete copy.properties[name][key]; return copy }
  assert.equal(check(without('doubled', 'readOnly')), false, 'a computed field is readOnly')
  assert.equal(check(without('doubled', 'x-kn-computed')), false, 'anyOf is only a formula result')
  assert.equal(check(without('label', 'x-kn-formula-return-type')), false, 'a computed field names its result type')
  const nullOnly = structuredClone(schema)
  nullOnly.properties.label.type = ['null', 'string']
  assert.equal(check(nullOnly), false, 'null comes second')
})
