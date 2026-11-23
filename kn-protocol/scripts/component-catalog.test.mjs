import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import { catalogProblems } from './component-catalog.mjs'
const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'))
const schema = read('../schemas/ui/component.v1.schema.json')
const ajv = new Ajv2020({strict: false})
ajv.addSchema(read('../schemas/config/config-type-schema.v1.schema.json'))
const validate = ajv.compile(schema)
const catalog = read('../packages/core/records/components.json')

test('the shell catalog validates against component.v1', () => {
  assert.deepEqual(catalogProblems(catalog, validate), [])
  assert.ok(catalog.records.length > schema.examples.length)
})
test('duplicate and unsorted keys are refused', () => {
  assert.match(catalogProblems({...catalog, records: [catalog.records[0], catalog.records[0]]}, validate).join('\n'), /duplicate/)
  assert.match(catalogProblems({...catalog, records: catalog.records.toReversed()}, validate).join('\n'), /not sorted/)
})
test('malformed descriptors and record files are refused', () => {
  const broken = structuredClone(catalog.records[0])
  broken.placements = ['unknown']
  assert.match(catalogProblems({...catalog, records: [broken]}, validate).join('\n'), /records\[0\]/)
  assert.match(catalogProblems({collection: 'other', records: []}, validate).join('\n'), /record file/)
})

test('metadata package examples embed the complete canonical catalog and resolve packaged component action references', () => {
  const examples = read('../schemas/metadata/package.v1.schema.json').examples
  const embedded = examples.filter(example => example.collection === 'components')
  assert.equal(embedded.length, 1)
  assert.deepEqual(embedded[0], catalog)
  const actions = new Set(catalog.records.filter(record => record.placements.includes('record-action')).map(record => record.key))
  for (const example of examples.filter(example => example.collection === 'ui-routes')) {
    for (const route of example.records) {
      for (const property of ['actions', 'rowActions']) {
        for (const action of route.target.params?.[property] ?? []) {
          // Bare names are the block's built-in actions; component references use catalog keys.
          if (typeof action === 'string' && action.includes('.')) {
            assert.equal(actions.has(action), true, `${route.name}/${property}/${action}`)
          }
        }
      }
    }
  }
})

test('fixed-collection Setup lists expose editable columns, including lists inside tabs', () => {
  const example = read('../schemas/metadata/package.v1.schema.json').examples.find(e => e.collection === 'ui-views')
  const descriptor = catalog.records.find(entry => entry.key === 'kn.record-list')
  function check(nodes, viewName) {
    for (const node of nodes) {
      if (node.type === descriptor.key && typeof node.props.collection === 'string') {
        const fields = node.props.columnLayout?.map(column => column.field)
        assert.ok(fields?.length, viewName)
        assert.equal(new Set(fields).size, fields.length, viewName)
        assert.equal(node.props.columns, undefined, viewName)
      }
      for (const children of Object.values(node.slots ?? {})) check(children, viewName)
    }
  }
  for (const view of example.records.filter(view => view.area === 'setup')) {
    check(view.definition.nodes, view.name)
  }
})
