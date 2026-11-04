import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const read = name => JSON.parse(readFileSync(new URL(`../schemas/${name}`, import.meta.url), 'utf8'))
const schema = read('config/config-record.v1.schema.json')
// Shared JSON:API schemas use allOf-inherited required members (the repository validator's mode).
const ajv = new Ajv2020({strict: true, strictTypes: false, strictRequired: false})
addFormats(ajv)
for (const name of ['jsonapi/error-document.schema.json', 'jsonapi/document.schema.json', 'config/config-field-change.v1.schema.json', 'config/config-graph.v1.schema.json', 'config/config-type-schema.v1.schema.json']) ajv.addSchema(read(name))
ajv.addSchema(schema)
const validate = name => ajv.getSchema(`${schema.$id}#/$defs/${name}`)
const example = () => structuredClone(schema.examples[0])
const id = example().data.id
const create = content => ({data: {type: 'config-records', attributes: {content}}})

test('a current projection carries stable qualified identity and distinct content domains', () => {
  const check = validate('resourceDocument')
  const wire = example()
  assert.equal(check(wire), true, JSON.stringify(check.errors))
  wire.data.attributes.content = {}
  wire.data.attributes.readOnlyContent = {name: 'operations', description: 'Readable without UPDATE'}
  assert.equal(check(wire), true, JSON.stringify(check.errors))
  // Shape validity alone does NOT prove path/attribute equality, current field access or disjointness.
})
test('projection UUID identities refuse bare, nil, uppercase and malformed values', () => {
  const check = validate('resourceDocument')
  for (const invalid of ['018f5432-3456-7890-abcd-123456789abc', 'profiles/00000000-0000-0000-0000-000000000000', 'profiles/018F5432-3456-7890-abcd-123456789abc', 'profiles/a/b', 'Profiles/018f5432-3456-7890-abcd-123456789abc']) {
    const wire = example()
    wire.data.id = invalid
    assert.equal(check(wire), false, invalid)
  }
  const renamed = example()
  renamed.data.attributes.key = 'a different natural/key'
  renamed.data.attributes.content.name = 'a different natural/key'
  assert.equal(check(renamed), true)
  assert.equal(renamed.data.id, id)
})
test('projection decoration remains closed and requires the complete effective hash', () => {
  const check = validate('resourceDocument')
  for (const value of ['', 'A'.repeat(64), 'a'.repeat(63), 'a'.repeat(65), null]) {
    const wire = example()
    wire.data.attributes.schemaHash = value
    assert.equal(check(wire), false)
  }
  const wire = example()
  wire.data.attributes.rawSnapshot = {hidden: 'extra'}
  assert.equal(check(wire), false)
})
test('creates omit id while editable domain replacement requires qualified id', () => {
  const make = validate('createDocument')
  const replace = validate('patchDocument')
  for (const content of [{name: 'operations'}, {}, {nested: {value: null}, list: [false, 0, '']}]) {
    const wire = create(content)
    assert.equal(make(wire), true, JSON.stringify(make.errors))
    assert.equal(replace(wire), false)
    wire.data.id = id
    assert.equal(make(wire), false)
    assert.equal(replace(wire), true, JSON.stringify(replace.errors))
  }
})
test('writes reject readonly decorations and alternate tenant/type selectors', () => {
  for (const [name, decoration] of [['schemaHash', 'a'.repeat(64)], ['readOnlyContent', {}], ['recordId', '018f5432-3456-7890-abcd-123456789abc'], ['tenantId', '018f5432-3456-7890-abcd-123456789abc'], ['configType', 'users'], ['capabilities', {update: true}]]) {
    const wire = create({name: 'operations'})
    wire.data.attributes[name] = decoration
    assert.equal(validate('createDocument')(wire), false, name)
    wire.data.id = id
    assert.equal(validate('patchDocument')(wire), false, name)
  }
  const wrongType = create({name: 'operations'})
  wrongType.data.type = 'profiles'
  assert.equal(validate('createDocument')(wrongType), false)
})
test('projection-only names do not rename the existing08 natural-key resources', () => {
  const old = read('config/config-graph.v1.schema.json')
  assert.equal(old.$defs.configItemResource.properties.type.const, 'config-items')
  const wire = example()
  wire.data.type = 'config-items'
  assert.equal(validate('resourceDocument')(wire), false)
})
