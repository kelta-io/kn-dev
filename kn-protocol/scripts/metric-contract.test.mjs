// Kn-dev spec p8/09: the metric contracts. `schemas/ui/value-format.v1` is the blocks' `format`
// prop (`@kn/blocks` `descriptors/format-prop.ts`, served in the component catalog), so a metric's
// format and a tile's cannot drift (R3); a metric's format has no `style` (ops/ui-portability R15);
// the measure and filter refuse what R2 and R4 refuse; and every reference of a metric carries
// `x-kn-ref` (R6).
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'))
const valueFormat = read('../schemas/ui/value-format.v1.schema.json')
const metric = read('../schemas/metadata/metric-definition.v1.schema.json')
const catalog = read('../packages/core/records/components.json')

/** A schema without its annotations: `title`, `description`, `examples`, `$schema`, `$id`, `x-kn-*`. */
const ANNOTATIONS = new Set(['title', 'description', 'examples', '$schema', '$id', '$comment'])
const bare = (node) => {
  if (Array.isArray(node)) return node.map(bare)
  if (node === null || typeof node !== 'object') return node
  return Object.fromEntries(
    Object.entries(node)
      .filter(([k]) => !ANNOTATIONS.has(k) && !k.startsWith('x-kn-'))
      .map(([k, v]) => [k, bare(v)]),
  )
}

/** Every `format` prop of the catalog's descriptors whose title is the shared `Format`. */
const formatProps = () => {
  const found = []
  const walk = (node, path) => {
    if (Array.isArray(node)) return node.forEach((v, i) => walk(v, `${path}/${i}`))
    if (node === null || typeof node !== 'object') return
    for (const [k, v] of Object.entries(node)) {
      if (k === 'format' && v && typeof v === 'object' && v.properties?.kind) found.push([`${path}/format`, v])
      walk(v, `${path}/${k}`)
    }
  }
  for (const record of catalog.records) walk(record.propsSchema, record.key)
  return found
}

test('value-format.v1 equals the blocks format prop, annotations aside', () => {
  const props = formatProps()
  assert.ok(props.some(([path]) => path.startsWith('kn.stat/')), 'kn.stat has a format prop')
  for (const [path, prop] of props) assert.deepEqual(bare(prop), bare(valueFormat), path)
})

test("a metric's format is value-format.v1 and takes no style", () => {
  assert.equal(metric.$defs.format.$ref, valueFormat.$id)
  const ajv = new Ajv2020({ strict: false })
  ajv.addSchema(valueFormat)
  const validate = ajv.compile(valueFormat)
  assert.equal(validate({ kind: 'percent', digits: 1 }), true)
  assert.equal(validate({ kind: 'number', style: 'percent' }), false)
  assert.equal(validate({ kind: 'currency', currency: { $state: 'currency' } }), false)
})

test('the measure and filter refuse a nested ratio, a field-less sum and a binding', () => {
  const ajv = new Ajv2020({ strict: false })
  ajv.addSchema(valueFormat)
  const validate = ajv.compile(metric)
  const item = (extra) => ({ name: 'm', displayName: 'M', collection: 'tickets', measure: { kind: 'count' }, ...extra })
  assert.equal(validate(item({})), true)
  assert.equal(validate(item({ measure: { kind: 'sum' } })), false)
  assert.equal(validate(item({ measure: { kind: 'count', field: 'a' } })), false)
  const ratio = (side) => ({ kind: 'ratio', numerator: side, denominator: { kind: 'count' } })
  assert.equal(validate(item({ measure: ratio({ kind: 'count', filter: { status: { eq: 'won' } } }) })), true)
  assert.equal(validate(item({ measure: ratio(ratio({ kind: 'count' })) })), false)
  assert.equal(validate(item({ filter: { status: { eq: { $state: 'status' } } } })), false)
  assert.equal(validate(item({ filter: { status: { eq: { $me: true } } } })), false)
  assert.equal(validate(item({ dimensions: Array.from({ length: 21 }, (_, i) => ({ field: `f${i}` })) })), false)
})

test("every reference of a metric carries x-kn-ref, field names within the item's collection", () => {
  const fieldRef = { type: 'fields', by: 'key', scope: 'tenant', onDelete: 'restrict', within: { attribute: 'collection' } }
  assert.deepEqual(metric.properties.collection['x-kn-ref'], { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' })
  assert.deepEqual(metric.$defs.field['x-kn-ref'], fieldRef)
  const field = { $ref: '#/$defs/field' }
  assert.deepEqual(metric.$defs.simpleMeasure.properties.field, field)
  assert.deepEqual(metric.$defs.ratioSide.properties.field, field)
  assert.deepEqual(metric.$defs.dimension.properties.field, field)
  assert.deepEqual(metric.$defs.filter.propertyNames, field)
  assert.equal(metric.properties.timeField.$ref, '#/$defs/field')
})
