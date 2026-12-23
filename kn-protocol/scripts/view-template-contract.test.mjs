// kn-dev spec p8/33 R2: the shape of a view template. A template is a view.v1 document with fill
// markers; the seeded rows are the valid fixtures.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'

const schema = JSON.parse(readFileSync('schemas/ui/view-template.v1.schema.json', 'utf8'))
const seeded = JSON.parse(readFileSync('../kn-core/metadata/system/records/ui-view-templates.json', 'utf8'))
const ajv = new Ajv2020({ strict: false })
const valid = ajv.compile(schema)

const node = (members = {}, props = {}) => ({
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [{ kind: 'component', id: 'a', type: 'kn.button', componentVersion: '1.0.0', props, slots: {}, events: {}, ...members }],
})

test('the seeded templates are valid', () => {
  assert.ok(seeded.records.length >= 2)
  for (const row of seeded.records) assert.ok(valid(row.definition), `${row.name}: ${ajv.errorsText(valid.errors)}`)
})

test('the closed selectors are accepted', () => {
  for (const selector of ['collection', 'displayField', 'stageField', 'keyFields', 'listColumns', 'referenceField']) {
    assert.ok(valid(node({ when: selector }, { a: { $fill: selector } })), selector)
  }
  for (const selector of ['fields.key', 'fields.rest', 'fields.audit', 'fields.all', 'relatedTabs']) {
    assert.ok(valid({ ...node(), nodes: [{ $nodes: selector }] }), selector)
  }
  assert.ok(valid(node({ optional: true, unless: 'stageField' })))
})

test('a marker outside the closed lists is refused', () => {
  assert.equal(valid(node({}, { a: { $fill: 'everything' } })), false)
  assert.equal(valid({ ...node(), nodes: [{ $nodes: 'fields.some' }] }), false)
  assert.equal(valid(node({ when: 'maybe' })), false)
  assert.equal(valid(node({ optional: 'yes' })), false)
})
