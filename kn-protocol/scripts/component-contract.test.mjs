import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'))
const schema = read('../schemas/ui/component.v1.schema.json')
const ajv = new Ajv2020({ strict: false })
ajv.addSchema(read('../schemas/config/config-type-schema.v1.schema.json'))
ajv.addSchema(schema)
const prop = ajv.compile({ $ref: `${schema.$id}#/$defs/prop` })
const catalog = read('../packages/core/records/components.json')

test('x-kn-field members (kn-dev spec p8/40 R1, R2)', () => {
  const takes = (value) => prop({ type: 'string', 'x-kn-field': value })
  assert.ok(takes({ of: 'record' }))
  assert.ok(takes({ of: { prop: 'collection' }, hops: 3, types: ['PICKLIST'], reference: true, value: true }))
  assert.ok(takes({ of: { target: 'field' }, hops: 0 }))
  for (const refused of [
    {},
    { of: 'collection' },
    { of: { prop: 'a', target: 'b' } },
    { of: {} },
    { of: 'record', hops: 4 },
    { of: 'record', hops: -1 },
    { of: 'record', types: [] },
    { of: 'record', reference: false },
    { of: 'record', value: false },
    { of: 'record', depth: 1 },
  ]) assert.equal(takes(refused), false, JSON.stringify(refused))
})

/** Every prop of `schema`, with the props beside it and the component's own. */
function* fields(node, beside, own) {
  for (const inner of Object.values(node.properties ?? {})) yield* fields(inner, node.properties, own)
  for (const inner of node.anyOf ?? []) yield* fields(inner, beside, own)
  if (node.items) yield* fields(node.items, beside, own)
  if (node['x-kn-field']) yield { node, beside, own }
}

test('a scope names a sibling prop, and a value prop takes field-value.v1', () => {
  const bare = (value) => {
    if (Array.isArray(value)) return value.map(bare)
    if (value === null || typeof value !== 'object') return value
    return Object.fromEntries(Object.entries(value)
      .filter(([name]) => !name.startsWith('x-kn-') && name !== 'title' && name !== 'description' && name !== 'default')
      .map(([name, inner]) => [name, bare(inner)]))
  }
  const value = read('../schemas/ui/field-value.v1.schema.json')
  const format = read('../schemas/ui/value-format.v1.schema.json')
  const { properties, required, type, additionalProperties } = format
  const resolved = JSON.parse(JSON.stringify(value.anyOf), (name, inner) => {
    if (inner?.$ref === '#/$defs/path') return value.$defs.path
    if (inner?.$ref === '#/$defs/label') return value.$defs.label
    if (inner?.$ref === 'value-format.v1.schema.json') return { type, required, additionalProperties, properties }
    return inner
  })
  let seen = 0
  for (const component of catalog.records) {
    const own = component.propsSchema.properties ?? {}
    for (const { node, beside } of fields(component.propsSchema, own, own)) {
      const { of, value: takesValue } = node['x-kn-field']
      const named = typeof of === 'object' ? (of.prop ?? of.target) : undefined
      if (named) assert.ok(beside[named] ?? own[named], `${component.key}: ${named}`)
      if (takesValue) {
        seen += 1
        assert.deepEqual(bare(node).anyOf, bare(resolved), component.key)
      }
    }
  }
  assert.equal(seen, 4)
})
