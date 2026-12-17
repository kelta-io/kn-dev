// The org tree (kn-dev spec p9/01): the node type item, the six audit types and their details,
// the codes and constraints a node or type write answers; slices p9/02 and p9/03 add theirs below.
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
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
  // p9/04 R17: the tags decide; no hand-kept list is named any more.
  assert.match(code('ORG_NODE_NOT_ENFORCED').description, /^The operation is `root-only` for this binding \(`x-kn-tree`/)
  assert.doesNotMatch(code('ORG_NODE_NOT_ENFORCED').description, /NON_ROOT_ROUTES/)
  assert.match(code('IN_USE').description, /org-assignments/)
  const constraint = (c) => errors.constraints.find((e) => e.code === c)
  for (const c of ['delegationProfileNotAssignable', 'servicePrincipalAssignment', 'reference', 'immutable']) {
    assert.ok(constraint(c), c)
  }
})

/** An Ajv holding every schema but the published config types (compound documents that embed
 *  their own copies), so the collection definition's `$ref`s resolve. */
function metadataAjv() {
  const own = new Ajv2020({ strict: false })
  addFormats(own)
  const root = new URL('../schemas/', import.meta.url)
  for (const entry of readdirSync(root, { recursive: true })) {
    const path = String(entry)
    if (path.endsWith('.schema.json') && !path.startsWith('config/types/')) own.addSchema(JSON.parse(readFileSync(new URL(path, root), 'utf8')))
  }
  return own
}

// Kn-dev spec p9/03: data-plane enforcement. The codes a record route answers a non-root binding,
// the tree settings of a collection, the unique key's scope and the reconcile step's `UPDATE`.
test('the codes reach, placement and the tree settings answer (p9/03 C16)', () => {
  const code = (c) => errors.codes.find((e) => e.code === c)
  const constraint = (c) => errors.constraints.find((e) => e.code === c)
  const meta = (k) => errors.meta.find((m) => m.key === k)
  assert.equal(code('TREE_SCOPE_IN_USE').status, 409)
  assert.equal(code('TREE_SCOPE_IN_USE').since, 'p9/03')
  assert.equal(code('ORG_NODE_READ_ONLY').status, 403)
  assert.equal(code('ORG_NODE_READ_ONLY').since, 'p9/03')
  for (const c of ['orgNodeNotInReach', 'referenceNotInReach', 'orgNodeFollowsMaster', 'treeScopeMismatch']) {
    assert.ok(constraint(c), c)
    assert.equal(constraint(c).since, 'p9/03', c)
  }
  assert.equal(meta('references').since, 'p9/03')
  assert.match(meta('records').description, /TREE_SCOPE_IN_USE/)
  // the descriptions this slice extends name it
  for (const c of ['IN_USE', 'CASCADE_TOO_LARGE', 'UNIQUE_VIOLATION', 'ORG_NODE_NOT_ENFORCED', 'INVALID_QUERY']) {
    assert.match(code(c).description, /p9\/03/, c)
  }
  for (const c of ['unique', 'reference', 'reserved', 'enum', 'notApplicable', 'immutable']) {
    assert.match(constraint(c).description, /p9\/03/, c)
  }
  assert.match(code('IN_USE').description, /"\/orgNode"/)
})

test('a collection has tree settings, a unique key a scope (p9/03 R13, R14, R31)', () => {
  const check = metadataAjv().getSchema('https://schemas.kelta.io/kn-protocol/schemas/metadata/collection-definition.v1.schema.json')
  const define = (attributes) => ({ data: { type: 'collection-definitions', attributes: { name: 'shared_rates', idPrefix: 'srt', ...attributes } } })
  assert.ok(check(define({})), 'both are optional')
  assert.ok(check(define({ treeScope: 'node', treeReads: 'down-and-up' })))
  assert.ok(check(define({ treeScope: 'tenant', treeReads: null })))
  assert.ok(!check(define({ treeScope: 'root' })), 'root is a system collection\'s only')
  assert.ok(!check(define({ treeReads: 'up' })))
  assert.ok(check(define({ uniqueConstraints: [{ fields: ['code'], scope: 'tenant' }] })))
  assert.ok(!check(define({ uniqueConstraints: [{ fields: ['code'], scope: 'root' }] })))
  const definition = read('schemas/metadata/collection-definition.v1.schema.json').$defs.collection.properties
  assert.equal(definition.treeScope.default, 'node')
  assert.equal(definition.treeReads.default, 'down')
  for (const name of ['orgNode', 'orgNodeId', 'org_node_id']) {
    assert.match(read('schemas/metadata/collection-definition.v1.schema.json').$defs.field.properties.name.description, new RegExp(`\`${name}\``))
  }
  const unique = ajv.compile(read('schemas/metadata/unique-constraints.v1.schema.json'))
  assert.ok(unique([{ fields: ['a'] }, { fields: ['b'], scope: 'node' }, { fields: ['c'], scope: 'tenant' }]))
  assert.ok(!unique([{ fields: ['a'], scope: 'perNode' }]))
  assert.equal(read('schemas/metadata/unique-constraints.v1.schema.json').items.properties.scope.default, 'node')
  const served = read('schemas/metadata/collection-schema.v1.schema.json').properties
  // Kn-dev spec p9/05 R26: `root-write` is served (list-views), never accepted in a definition.
  assert.deepEqual(served.treeScope.enum, ['node', 'tenant', 'root', 'root-write'])
  assert.deepEqual(definition.treeScope.enum, ['node', 'tenant'])
  assert.deepEqual(served.treeReads.enum, ['down', 'down-and-up', null])
})

test('every record serves orgNode, and a move is a write of it (p9/03 R16, R24)', () => {
  const records = YAML.parse(text('openapi/core/records.yaml'))
  const schemas = records.components.schemas
  assert.match(schemas.resource.properties.relationships.description, /`orgNode` \(`#\/components\/schemas\/org-node-relationship`\)/)
  assert.equal(schemas['org-node-relationship'].properties.data.properties.type.const, 'org-nodes')
  assert.equal(schemas['write-relationships'].properties.orgNode.properties.data.oneOf[0].properties.type.const, 'org-nodes')
  for (const op of ['eq', 'neq', 'in']) assert.match(records.components.parameters.filterOperator.description, new RegExp(`\`${op}\``))
})

test('the reconcile step reports a rebuilt object as UPDATE (p9/03 C10)', () => {
  const line = read('schemas/metadata/reconcile-report-line.v1.schema.json')
  const check = ajv.compile(line)
  const item = { kind: 'item', step: 'reconcile-collection-tables', tenant: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0601', collection: 'projects', object: 'policy org_node_reach', action: 'UPDATE' }
  assert.ok(check(item), JSON.stringify(check.errors))
  const summary = { kind: 'summary', step: 'reconcile-collection-tables', actions: { CREATE: 0, ORPHANED: 0, FAILED: 0 }, tenants: { reconciled: 1, current: 0, failed: 0 } }
  assert.ok(!check(summary), 'the summary counts UPDATE')
  assert.ok(check({ ...summary, actions: { ...summary.actions, UPDATE: 1 } }))
})

// Kn-dev spec p9/12: node lifecycle (templates, provisions, offboardings, the purge).
const LIFECYCLE_AUDITS = [
  'org-node.provisioned', 'org-node.offboarding-started', 'org-node.offboarding-cancelled', 'org-node.export-ready',
  'org-node.export-failed', 'org-node.export-downloaded', 'org-node.purge-scheduled', 'org-node.purge-blocked',
  'org-node.purged', 'org-node.export-erased', 'user.anonymized',
]

test('lifecycle audit types name ids and counts, never names (p9/12 R54)', () => {
  for (const name of LIFECYCLE_AUDITS) {
    const entry = events.eventTypes.find((e) => e.eventType === name)
    assert.ok(entry, name)
    assert.equal(entry.since, 'p9/12', name)
    const details = ajv.compile(entry.detailsSchema)
    assert.ok(entry.examples.length > 0, name)
    for (const path of entry.examples) {
      const example = read(`schemas/events/${path}`)
      assert.equal(example.eventType, name)
      assert.ok(details(example.payload.details), `${name}: ${JSON.stringify(details.errors)}`)
      for (const member of ['name', 'description', 'externalKey', 'email']) {
        assert.ok(!(member in example.payload.details), `${name} carries no ${member}`)
      }
    }
  }
  const purged = events.eventTypes.find((e) => e.eventType === 'org-node.purged')
  assert.equal(purged.triggerable, true)
  assert.equal(purged.readPermission, 'MANAGE_ORG_TREE')
})

test('records.purged and records.erased name at most 500 ids of one collection (p9/12 R43, R54)', () => {
  for (const kind of ['purged', 'erased']) {
    const entry = events.eventTypes.find((e) => e.eventType === `records.${kind}`)
    assert.ok(entry, kind)
    const check = ajv.compile(read(`schemas/events/records-${kind}.v1.schema.json`))
    const ok = { collection: 'projects', ids: ['019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0601'], offboarding: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0602' }
    assert.ok(check(ok), JSON.stringify(check.errors))
    assert.ok(!check({ ...ok, ids: [] }), 'at least one id')
    assert.ok(!check({ ...ok, ids: Array.from({ length: 501 }, (_, i) => `019a3d6e-5f00-7c3a-9b1e-${String(i).padStart(12, '0')}`) }), 'at most 500')
    assert.ok(!check({ ...ok, name: 'x' }), 'nothing else')
  }
})

test('the codes offboarding and provisioning answer (p9/12 R3–R5, R23, R33, R39, R58)', () => {
  const code = (c) => errors.codes.find((e) => e.code === c)
  for (const [c, status] of [['ORG_NODE_OFFBOARDING', 409], ['ORG_NODE_NOT_SUSPENDED', 409], ['ORG_NODE_PURGE_BLOCKED', 409], ['EXPORT_INCOMPLETE', 409], ['OFFBOARDING_NEEDS_SESSION', 403]]) {
    assert.equal(code(c)?.status, status, c)
  }
  const constraint = (c) => errors.constraints.find((e) => e.code === c)
  for (const c of ['settingNotNodeScoped', 'seedCollectionNotNodeScoped', 'seedReference', 'seedCycle', 'adminProfileMissing', 'exportNotConfirmed']) {
    assert.ok(constraint(c), c)
  }
  for (const key of ['offboarding', 'gaps', 'blockers']) assert.ok(errors.meta.find((m) => m.key === key), key)
})

test('a template seed names its collection and other seeds by key (p9/12 R4)', () => {
  const seed = ajv.compile(read('schemas/config/org-node-template-seed.v1.schema.json'))
  assert.ok(seed([]))
  assert.ok(seed([{ collection: 'projects', key: 'p1', attributes: { name: 'Intro' } }, { collection: 'tasks', key: 't1', references: { project: { collection: 'projects', key: 'p1' } } }]))
  assert.ok(!seed([{ collection: 'projects' }]), 'a key')
  assert.ok(!seed([{ collection: 'projects', key: 'p1', references: { project: { id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0601' } } }]), 'no ids')
  assert.ok(!seed(Array.from({ length: 201 }, (_, i) => ({ collection: 'projects', key: `k${i}` }))), 'at most 200')
})

test('a purge is confirmed with the manifest digest (p9/12 R39)', () => {
  const schema = read('schemas/core/org-node-offboarding.v1.schema.json')
  const update = ajv.compile({ ...schema.$defs.update, $defs: schema.$defs })
  const doc = (attributes) => ({ data: { type: 'org-node-offboardings', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0601', attributes } })
  assert.ok(update(doc({ status: 'PURGE_SCHEDULED', confirmExportSha256: 'a'.repeat(64) })), JSON.stringify(update.errors))
  assert.ok(update(doc({ status: 'CANCELLED' })))
  assert.ok(!update(doc({ status: 'PURGE_SCHEDULED', confirmExportSha256: 'A'.repeat(64) })), 'lower-case hex')
  assert.ok(!update(doc({ status: 'GONE' })))
})
