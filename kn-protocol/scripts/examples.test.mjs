// The shipped example items (kn-dev spec p10/14 R31): each is documentation and a test fixture, and
// must satisfy the contracts a tenant's write would be checked against.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const language = read('schemas/flows/flow-definition.v1.schema.json')
const trigger = read('schemas/flows/flow-trigger.v1.schema.json')
const query = read('schemas/flows/tools/record.query.v1.schema.json')
const update = read('schemas/flows/tools/record.update.v1.schema.json')
for (const schema of [language, trigger, query, update]) ajv.addSchema(schema)

const example = read('examples/flows/directory-deprovision.json')

test('directory-deprovision: the definition is a valid flow', () => {
  const check = ajv.getSchema(language.$id)
  assert.ok(check(example.definition), JSON.stringify(check.errors))
})

test('directory-deprovision: a webhook trigger naming a secret', () => {
  const check = ajv.getSchema(trigger.$id)
  assert.ok(check(example.trigger), JSON.stringify(check.errors))
  assert.equal(example.trigger.type, 'webhook')
})

test('directory-deprovision: the two steps only read by email and set INACTIVE', () => {
  const states = example.definition.states
  const find = states.FindUser
  const deactivate = states.Deactivate
  assert.equal(find.tool, 'record.query')
  assert.equal(deactivate.tool, 'record.update')
  assert.deepEqual(deactivate.parameters.attributes, { status: 'INACTIVE' })
  assert.equal(find.parameters.filter.email['ieq.$'], '$.input.email')
  const input = (schema) => ajv.compile({ $ref: `${schema.$id}#/$defs/input` })
  assert.ok(input(query)({ ...find.parameters, filter: { email: { ieq: 'a@example.com' } } }))
  const { 'id.$': _path, ...rest } = deactivate.parameters
  assert.ok(input(update)({ ...rest, id: 'x' }))
})

test('directory-deprovision: holds nothing tenant-specific', () => {
  const text = JSON.stringify(example)
  assert.ok(!/@(?!example\.)/.test(text.replace(/\$\.input\.email/g, '')))
})
