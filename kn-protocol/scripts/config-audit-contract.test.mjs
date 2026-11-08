// The setup audit trail's documents satisfy the base JSON:API schema they are composed with
// (kn-dev spec p2/19 R7, p2/40 rules 4 and 10): every entry has `links.self`, the list has the
// whole pagination link set, and its keyset `meta.page` is the base schema's `keysetPageMeta`.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const root = join(import.meta.dirname, '..')
const load = (file) => JSON.parse(readFileSync(join(root, file), 'utf8'))
const files = [
  'schemas/jsonapi/document.schema.json',
  'schemas/jsonapi/error-document.schema.json',
  'schemas/config/config-graph.v1.schema.json',
  'schemas/config/config-audit.v1.schema.json',
]
const ajv = new Ajv({ strict: false, allErrors: true })
addFormats(ajv)
for (const file of files) ajv.addSchema(load(file))
const base = load('schemas/jsonapi/document.schema.json').$id
const audit = load('schemas/config/config-audit.v1.schema.json')
const list = audit.examples[0]
const one = { jsonapi: list.jsonapi, data: list.data[0] }

function valid(id, document) {
  const validate = ajv.getSchema(id)
  assert.ok(validate, id)
  assert.ok(validate(document), `${id}: ${JSON.stringify(validate.errors)}`)
}

test('the audit list satisfies both schemas of its operation', () => {
  valid(`${base}#/$defs/collectionDocument`, list)
  valid(`${audit.$id}#/$defs/collectionDocument`, list)
})

test('one audit entry satisfies both schemas of its operation', () => {
  valid(`${base}#/$defs/resourceDocument`, one)
  valid(`${audit.$id}#/$defs/document`, one)
})

test('an audit entry without links.self is refused', () => {
  const entry = structuredClone(list.data[0])
  delete entry.links.self
  assert.equal(ajv.getSchema(`${audit.$id}#/$defs/entry`)(entry), false)
})
