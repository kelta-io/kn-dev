// Approvals (kn-dev spec p3/11): the process item, the request and assignment resources and
// their update documents, the `approval.submit` tool, the history and event members, the codes.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const subset = read('schemas/settings/definition-schema.v1.schema.json')
const tools = read('schemas/catalogs/flow-tools.v1.schema.json')
const language = read('schemas/flows/flow-definition.v1.schema.json')
const processSchema = read('schemas/approvals/approval-process.v1.schema.json')
const requestSchema = read('schemas/approvals/approval-request.v1.schema.json')
const assignmentSchema = read('schemas/approvals/approval-assignment.v1.schema.json')
const submit = read('schemas/flows/tools/approval.submit.v1.schema.json')
const version = read('schemas/metadata/record-version.v1.schema.json')
const changed = read('schemas/events/record-changed.v1.schema.json')
for (const schema of [subset, language, tools, processSchema, requestSchema, assignmentSchema, version, changed]) ajv.addSchema(schema)
const errors = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))
const def = (schema, name) => ajv.getSchema(`${schema.$id}#/$defs/${name}`)

const checkProcess = ajv.getSchema(processSchema.$id)
const steps = [{ name: 'Review', approvers: [{ user: 'a@example.com' }] }]
const base = { name: 'expense-review', displayName: 'Expense review', collection: 'expenses', steps }

test('a process is one document: steps, approvers and field updates (C1, C2, C9)', () => {
  for (const example of processSchema.examples) assert.ok(checkProcess(example), JSON.stringify(checkProcess.errors))
  assert.ok(checkProcess(base))
  assert.ok(!checkProcess({ ...base, steps: [] }), 'at least one step')
  assert.ok(!checkProcess({ ...base, name: 'Expense' }), 'a lower-case natural key')
  assert.ok(!checkProcess({ ...base, recordEditability: 'OPEN' }), 'LOCKED or ADMIN_ONLY')
  assert.ok(!checkProcess({ ...base, steps: [{ name: 'Review', approvers: [] }] }), 'a step has an approver')
  assert.ok(!checkProcess({ ...base, steps: [{ name: 'Review', approvers: [{ user: 'a@example.com', field: 'manager' }] }] }), 'one source per entry')
  assert.ok(!checkProcess({ ...base, steps: [{ name: 'Review', approvers: [{ queue: 'q' }] }] }), 'no queue approvers (§4)')
  assert.ok(!checkProcess({ ...base, steps: [{ name: 'Review', approvers: [{ submitterManager: false }] }] }))
  assert.ok(checkProcess({ ...base, steps: [{ name: 'Review', approvers: [{ submitterManager: true }], requireAll: true }] }))
  assert.ok(!checkProcess({ ...base, steps: [{ ...steps[0], onApproveAction: 'NEXT_STEP' }] }), 'onApproveAction is gone')
  assert.ok(!checkProcess({ ...base, fieldUpdates: { escalate: [] } }), 'four outcomes')
  assert.ok(!checkProcess({ ...base, fieldUpdates: { approve: [{ field: 'stage' }] } }), 'a field update has a value')
  assert.ok(checkProcess({ ...base, fieldUpdates: { approve: [{ field: 'stage', value: null }] } }), 'null clears')
})

test('access attributes and references are marked (C1, C12)', () => {
  const p = processSchema.properties
  for (const name of ['steps', 'submitterField', 'recordEditability', 'allowSelfApproval']) assert.equal(p[name]['x-kn-access'], true, name)
  assert.equal(processSchema.$defs.fieldUpdates['x-kn-access'], true, 'fieldUpdates')
  assert.deepEqual(p.collection['x-kn-ref'], { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' })
  const withinCollection = { type: 'fields', by: 'key', scope: 'tenant', onDelete: 'restrict', within: { attribute: 'collection' } }
  assert.deepEqual(p.submitterField['x-kn-ref'], withinCollection)
  assert.deepEqual(processSchema.$defs.updates.items.properties.field['x-kn-ref'], withinCollection)
  const [user, field] = processSchema.$defs.approver.oneOf
  assert.equal(user.properties.user['x-kn-ref'].type, 'users')
  assert.deepEqual(field.properties.field['x-kn-ref'], withinCollection)
})

test('a request and an assignment serve their attributes, not the pinned process (C4, C5)', () => {
  const request = ajv.getSchema(requestSchema.$id)
  const assignment = ajv.getSchema(assignmentSchema.$id)
  for (const example of requestSchema.examples) assert.ok(request(example), JSON.stringify(request.errors))
  for (const example of assignmentSchema.examples) assert.ok(assignment(example), JSON.stringify(assignment.errors))
  assert.ok(!('steps' in requestSchema.$defs.attributes.properties) && !('fieldUpdates' in requestSchema.$defs.attributes.properties))
  assert.deepEqual(requestSchema.$defs.status.enum, ['PENDING', 'APPROVED', 'REJECTED', 'RECALLED', 'CANCELLED'])
  assert.deepEqual(assignmentSchema.$defs.attributes.properties.status.enum, ['PENDING', 'APPROVED', 'REJECTED', 'CANCELLED'])
})

test('the update documents require a status and allow only a comment (C6, C8)', () => {
  const decide = def(assignmentSchema, 'update')
  const doc = (type, attributes) => ({ data: { type, id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c1201', attributes } })
  assert.ok(decide(doc('approval-assignments', { status: 'APPROVED', comment: 'ok' })))
  assert.ok(decide(doc('approval-assignments', { status: 'REJECTED' })))
  assert.ok(!decide(doc('approval-assignments', { comment: 'ok' })), 'status is required')
  assert.ok(!decide(doc('approval-assignments', { status: 'CANCELLED' })), 'an approver approves or rejects')
  assert.ok(!decide(doc('approval-assignments', { status: 'APPROVED', step: 'Elsewhere' })), 'step is immutable')
  const change = def(requestSchema, 'update')
  assert.ok(change(doc('approval-requests', { status: 'RECALLED' })))
  assert.ok(change(doc('approval-requests', { status: 'CANCELLED', completionComment: 'approver left' })))
  assert.ok(!change(doc('approval-requests', { status: 'APPROVED' })), 'a request is approved by its steps')
  assert.ok(!change(doc('approval-requests', { status: 'RECALLED', comment: 'x' })), 'the submit comment is immutable')
  const create = def(requestSchema, 'create')
  const record = { data: { type: 'expenses', id: 'r1' } }
  assert.ok(create({ data: { type: 'approval-requests', attributes: { comment: 'please' }, relationships: { record } } }))
  assert.ok(!create({ data: { type: 'approval-requests', relationships: {} } }), 'a submit names its record')
  assert.ok(!create({ data: { type: 'approval-requests', relationships: { record, process: { data: { type: 'flows', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c1201' } } } } }))
})

test('approval.submit is a tool in the p1/04 subset, without JSON:API reserved members (C15)', () => {
  const checkSubset = ajv.getSchema(subset.$id)
  const checkTool = ajv.getSchema(tools.$id)
  for (const part of ['input', 'output']) assert.ok(checkSubset(submit.$defs[part]), `${part}: ${JSON.stringify(checkSubset.errors)}`)
  const entry = { key: 'approval.submit', displayName: 'Submit for approval', kind: 'core', owner: 'core', category: 'approvals', inputSchema: submit.$defs.input, outputSchema: submit.$defs.output }
  assert.ok(checkTool(entry), JSON.stringify(checkTool.errors))
  const input = new Ajv2020({ strict: false }).compile(submit.$defs.input)
  assert.ok(input({ collection: 'expenses', id: 'r1', process: 'expense-review', comment: 'from a flow' }))
  assert.ok(!input({ collection: 'expenses' }), 'names its record')
  assert.ok(!input({ collection: 'expenses', id: 'r1', processId: 'p' }), 'processId is gone (§4)')
  assert.equal(submit.$defs.input.properties.process['x-kn-ref'].type, 'approval-processes')
  assert.equal(submit.$defs.input.properties.collection['x-kn-ref'].type, 'collections')
  const text = JSON.stringify(submit)
  assert.ok(!text.includes('"relationships"') && !text.includes('"links"'))
})

test('history and record events name the request (C10)', () => {
  assert.ok(JSON.stringify(version).includes('"APPROVAL"'))
  assert.ok(JSON.stringify(version).includes('"approvalRequest"'))
  assert.equal(changed.properties.approvalRequest.format, 'uuid')
  const example = read('schemas/events/examples/record-changed.approval.json')
  assert.ok(ajv.getSchema(changed.$id)(example.payload), JSON.stringify(example))
})

test('the slice p3/11 codes and constraints are published', () => {
  const codes = new Map(errors.codes.map((entry) => [entry.code, entry]))
  for (const code of ['RECORD_LOCKED', 'APPROVAL_PENDING', 'APPROVAL_NOT_APPLICABLE', 'APPROVER_UNAVAILABLE', 'APPROVAL_NOT_PENDING', 'APPROVAL_OUTCOME_REFUSED']) {
    assert.equal(codes.get(code)?.status, 409, code)
    assert.equal(codes.get(code)?.since, 'p3/11', code)
  }
  const constraints = new Set(errors.constraints.map((entry) => entry.code))
  for (const code of ['fieldUpdateNotPermitted', 'fieldUpdateNotAllowed', 'userFieldRequired', 'userCollectionRequired']) assert.ok(constraints.has(code), code)
  const meta = new Set(errors.meta.map((entry) => entry.key))
  for (const key of ['step', 'outcome', 'code']) assert.ok(meta.has(key), key)
})
