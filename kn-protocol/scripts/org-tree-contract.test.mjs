// The org tree (kn-dev spec p9/01): the node type item, the six audit types and their details,
// the codes and constraints a node or type write answers.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const text = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const read = (path) => JSON.parse(text(path))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const parents = read('schemas/config/org-node-type-parents.v1.schema.json')
const type = read('schemas/config/types/org-node-types.v1.schema.json')
const errors = YAML.parse(text('errors.yaml'))
const events = YAML.parse(text('schemas/events/event-types.v1.yaml'))
const AUDITS = ['created', 'moved', 'retyped', 'status-changed', 'updated', 'deleted'].map((n) => `org-node.${n}`)

test('a node type names its parents by key (R2)', () => {
  const check = ajv.compile(type)
  assert.ok(check({ name: 'root', displayName: 'Root', allowedParents: [] }), 'the root lists none')
  assert.ok(check({ name: 'region', displayName: 'Region', allowedParents: ['root'] }))
  assert.ok(check({ name: 'unit', displayName: 'Unit', allowedParents: ['root', 'unit'] }), 'a type may list itself')
  assert.ok(!check({ name: 'region', displayName: 'Region', allowedParents: ['Root'] }), 'a type name')
  assert.ok(!check({ name: 'region', displayName: 'Region', allowedParents: Array(51).fill('root') }), 'at most 50')
  assert.deepEqual(parents.items['x-kn-ref'], { type: 'org-node-types', by: 'key', scope: 'tenant', onDelete: 'restrict' })
})

test('six audit types, each with its example and no provider text (R22)', () => {
  for (const name of AUDITS) {
    const entry = events.eventTypes.find((e) => e.eventType === name)
    assert.ok(entry, name)
    assert.equal(entry.scope, 'tenant', name)
    assert.equal(entry.since, 'p9/01', name)
    const details = ajv.compile(entry.detailsSchema)
    for (const path of entry.examples) {
      const example = read(`schemas/events/${path}`)
      assert.equal(example.eventType, name)
      assert.equal(example.payload.target.type, 'org-node')
      assert.ok(details(example.payload.details), `${name}: ${JSON.stringify(details.errors)}`)
      for (const member of ['name', 'description', 'externalKey']) {
        assert.ok(!(member in example.payload.details), `${name} carries no ${member}`)
      }
    }
  }
  const updated = events.eventTypes.find((e) => e.eventType === 'org-node.updated')
  assert.deepEqual(updated.detailsSchema.properties.fields.items.enum, ['name', 'description', 'externalKey'])
})

test('the codes and constraints a node or type write answers (R9–R16)', () => {
  const code = (c) => errors.codes.find((e) => e.code === c)
  assert.equal(code('ORG_NODE_ROOT').status, 409)
  assert.equal(code('ORG_NODE_HAS_CHILDREN').status, 409)
  for (const c of ['HIERARCHY_CYCLE', 'QUOTA_EXCEEDED', 'DATABASE_BUSY', 'IN_USE']) {
    assert.ok(code(c), c)
  }
  assert.match(code('HIERARCHY_CYCLE').description, /p9\/01/)
  const constraint = (c) => errors.constraints.find((e) => e.code === c)
  for (const c of ['rootTypeReserved', 'rootTypeHasNoParents', 'parentTypeNotAllowed', 'childTypeNotAllowed', 'required']) {
    assert.ok(constraint(c), c)
  }
  for (const key of ['children', 'parentType', 'child']) assert.ok(errors.meta.find((m) => m.key === key), key)
})

// Kn-dev spec p9/02: the assignments' audit types, the switch's, and the codes they answer.
const ASSIGNMENT_AUDITS = ['org-assignment.created', 'org-assignment.updated', 'org-assignment.deleted', 'session.assignment-switched']

test('assignment audit types name ids, never names (p9/02 R9, R22)', () => {
  for (const name of ASSIGNMENT_AUDITS) {
    const entry = events.eventTypes.find((e) => e.eventType === name)
    assert.ok(entry, name)
    assert.equal(entry.scope, 'tenant', name)
    assert.equal(entry.since, 'p9/02', name)
    const details = ajv.compile(entry.detailsSchema)
    for (const path of entry.examples) {
      const example = read(`schemas/events/${path}`)
      assert.equal(example.eventType, name)
      assert.equal(example.payload.target.type, name.startsWith('session.') ? 'grant' : 'org-assignment')
      assert.ok(details(example.payload.details), `${name}: ${JSON.stringify(details.errors)}`)
      for (const member of Object.keys(example.payload.details)) {
        assert.ok(!/name/i.test(member), `${name} carries no ${member}`)
      }
    }
  }
  const updated = events.eventTypes.find((e) => e.eventType === 'org-assignment.updated')
  assert.deepEqual(updated.detailsSchema.properties.fields.items.enum, ['profile', 'status'])
})

test('the codes an assignment write and a non-root binding answer (p9/02 R2, R6, R28)', () => {
  const code = (c) => errors.codes.find((e) => e.code === c)
  assert.equal(code('ORG_NODE_NOT_ENFORCED').status, 403)
  assert.match(code('IN_USE').description, /org-assignments/)
  const constraint = (c) => errors.constraints.find((e) => e.code === c)
  for (const c of ['delegationProfileNotAssignable', 'servicePrincipalAssignment', 'reference', 'immutable']) {
    assert.ok(constraint(c), c)
  }
})
