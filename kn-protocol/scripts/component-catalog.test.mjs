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
const catalog = read('../packages/system-modules/kn-shell/components.json')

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
