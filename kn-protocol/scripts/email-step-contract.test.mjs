// The email step (kn-dev spec p3/10, p4/07 C20): kn-notify's `kn-notify.email` catalog entry, a
// `kind: module` action, the `flow-tools` `owner` member, the native action call that runs it, flow
// mail on the email log, the flow mail cap and the designer's template widgets.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { parse } from 'yaml'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const text = (path) => readFileSync(join(root, path), 'utf8')
const ajv = new Ajv({ strict: false })
addFormats(ajv)
const subset = read('schemas/settings/definition-schema.v1.schema.json')
const language = read('schemas/flows/flow-definition.v1.schema.json')
const catalog = read('schemas/catalogs/flow-tools.v1.schema.json')
const action = read('schemas/modules/action-call.v1.schema.json')
const manifestSchema = read('schemas/module/manifest.v2.schema.json')
const tool = read('schemas/flows/tools/notify.email.v1.schema.json')
const runError = read('schemas/flows/flow-run-error.v1.schema.json')
for (const schema of [subset, language, catalog, manifestSchema, action, runError]) ajv.addSchema(schema)
const checkTool = ajv.getSchema(catalog.$id)
const checkSubset = ajv.getSchema(`${subset.$id}#/$defs/schema`) ?? ajv.compile({ $ref: subset.$id })
const request = ajv.getSchema(action.$id)
const answer = ajv.getSchema(`${action.$id}#/$defs/answer`)
const input = ajv.compile(tool.$defs.input)
const output = ajv.compile(tool.$defs.output)
const notify = 'modules/kn-notify/package'
const errors = parse(text('errors.yaml'))
const manifest = read('modules/kn-notify/kn-module.json')

const entry = () => read(`${notify}/records/flow-tools.json`).records.find((record) => record.key === 'kn-notify.email')

test("kn-notify's package has one flow tool, kn-notify.email, an action it owns (C1, C2; p4/07 C20)", () => {
  const { collection, records } = read(`${notify}/records/flow-tools.json`)
  assert.equal(collection, 'flow-tools')
  assert.deepEqual(records.map((record) => record.key), ['kn-notify.email', 'kn-notify.notify'])
  const email = entry()
  assert.ok(checkTool(email), JSON.stringify(checkTool.errors))
  assert.equal(email.kind, 'module')
  assert.equal(email.owner, 'module:kn-notify')
  assert.equal(email.category, 'messaging')
  assert.equal(email.triggerTypes, undefined, 'usable from every trigger type')
  assert.deepEqual(email.inputSchema, tool.$defs.input, 'the entry carries the tool schema file')
  assert.deepEqual(email.outputSchema, tool.$defs.output)
  assert.deepEqual(email.errors, ['Notify.UnknownTemplate', 'Notify.Invalid', 'Notify.LimitExceeded'])
  assert.deepEqual([email.timeoutSeconds, email.maxTimeoutSeconds, email.idempotent], [10, 30, true])
  assert.deepEqual(email.retry, [{ errorEquals: ['Module.Unavailable', 'States.Timeout'], maxRetries: 2 }])
  const [email_] = manifest.actions
  assert.deepEqual(manifest.actions.map((a) => a.key), ['email', 'notify'])
  assert.equal(email.key, `${manifest.id}.${email_.key}`, "spec p4/04 C1's `<moduleId>.<key>`")
  assert.equal(email_.runtime, 'native')
  assert.ok(email.maxTimeoutSeconds * 1000 <= email_.timeoutMs, 'the row\'s largest timeout fits the action\'s deadline')
})

test('the tool schemas are in the p1/04 subset and take exactly the five members (C1)', () => {
  for (const part of ['input', 'output']) assert.ok(checkSubset(tool.$defs[part]), `${part}: ${JSON.stringify(checkSubset.errors)}`)
  assert.deepEqual([...tool.$defs.input.required].sort(), ['templateKey', 'to'])
  assert.deepEqual(Object.keys(tool.$defs.input.properties).sort(), ['locale', 'record', 'templateKey', 'to', 'variables'])
  const good = { to: 'ada@example.com', templateKey: 'case.opened' }
  assert.ok(input(good), JSON.stringify(input.errors))
  assert.ok(input({ ...good, locale: 'de-CH', variables: { number: 'C-1' }, record: { type: 'acc_cases', id: 'cas_0000000000000000000001' } }))
  assert.ok(input({ ...good, record: null }), 'null links no record')
  assert.ok(!input({ ...good, to: 'Ada <ada@example.com>' }), 'one addr-spec')
  assert.ok(!input({ ...good, templateKey: 'Case.Opened' }), "spec p2/07's key grammar")
  assert.ok(!input({ ...good, record: { type: 'cases', id: '019a4b2c-3d4e-7f50-8a61-000000001005' } }), 'a bare UUID is not a record wire id')
  assert.ok(!input({ ...good, subject: 'inline' }), 'no inline subject or body (C4)')
  assert.equal(tool.$defs.input.properties.templateKey['x-kn-widget'], 'template-key')
  assert.equal(tool.$defs.input.properties.variables['x-kn-widget'], 'template-variables')
  assert.equal(tool.$defs.input.properties.variables['x-kn-template-from'], 'templateKey')
  assert.ok(output({ id: '019a4b2c-3d4e-7f50-8a61-000000001006', status: 'QUEUED', locale: 'en' }))
  assert.ok(output({ id: '019a4b2c-3d4e-7f50-8a61-000000001006', status: 'SUPPRESSED', locale: 'en' }), 'a suppressed send (kn-dev spec p5/13 C27)')
  assert.ok(!output({ id: 'x', status: 'BOUNCED', locale: 'en' }), 'the closed status list')
})

test('owner is core for a core tool, module:<id> for a module action and absent on a flow row; no port kind (C2; p4/07 C30)', () => {
  const core = { key: 'record.create', displayName: 'Create', kind: 'core', owner: 'core', inputSchema: { type: 'object' }, outputSchema: { type: 'object' } }
  assert.ok(checkTool(core), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...core, owner: undefined }), 'a core tool names its owner')
  assert.ok(!checkTool({ ...core, owner: 'module:kn-notify' }), 'a core tool is core’s')
  const moduleTool = { ...core, key: 'kn-notify.email', kind: 'module', owner: 'module:kn-notify' }
  assert.ok(checkTool(moduleTool), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...moduleTool, owner: undefined }), 'an action names its module')
  assert.ok(!checkTool({ ...moduleTool, owner: 'core' }), 'an action is a module’s')
  assert.ok(!checkTool({ ...moduleTool, kind: 'port' }), 'the port kind is gone')
  const subflow = { key: 'tenant.notify-owner', displayName: 'Notify owner', kind: 'flow', flow: 'notify-owner' }
  assert.ok(checkTool(subflow), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...subflow, owner: 'core' }), 'a tenant subflow row has no owner')
  const constraints = new Set(errors.constraints.map((constraint) => constraint.code))
  for (const code of ['toolOwnerInvalid', 'templateUnknown', 'secretVariable', 'undeclaredVariable']) assert.ok(constraints.has(code), code)
})

test('the native action call carries the visit, not the tenant or the actor (p4/07 C20)', () => {
  const [example] = action.examples
  const call = { ...example, action: 'email', parameters: { to: 'ada@example.com', templateKey: 'case.opened' }, settings: {} }
  delete call.task
  assert.ok(request(call), JSON.stringify(request.errors))
  const { visitId: _, ...noVisit } = call
  assert.ok(!request(noVisit), 'every call names its visit: the send dedupes on flow:<visitId>')
  assert.ok(!request({ ...call, visitId: 'visit-1' }), 'a visit id is a UUID')
  assert.ok(!request({ ...call, tenantId: '7d3c3a5e-1f2b-4c6d-8e9f-0a1b2c3d4e5f' }), 'the tenant is the assertion\'s')
  assert.ok(!request({ ...call, actor: null }), 'the actor is the assertion\'s caller')
  assert.ok(answer({ output: { id: '019a4b2c-3d4e-7f50-8a61-000000001006', status: 'QUEUED', locale: 'en' } }), JSON.stringify(answer.errors))
  assert.ok(answer({ error: { name: 'Notify.LimitExceeded', cause: '1180' } }), JSON.stringify(answer.errors))
  assert.ok(!answer({ output: {}, error: { name: 'Notify.Invalid' } }), 'an output or an error, not both')
  assert.ok(!/`Port\.Unavailable`/.test(runError.description), 'the port error name is gone')
  assert.match(runError.description, /`Module\.Unavailable`/)
})

test('kn-notify serves no flow tool or job route on the internal listener (p4/07 C30)', () => {
  const spec = parse(text('openapi/internal/notify.yaml'))
  assert.deepEqual(Object.keys(spec.paths), ['/internal/message-templates/{tenantId}/{key}'], "only core's template read")
  for (const path of ['/internal/flow-tools/calls', '/internal/jobs/runs', '/internal/notify/send', '/internal/notify/credential-tests']) {
    assert.equal(spec.paths[path], undefined, path)
  }
})

test('flow mail names its run on the log and filters by it (C12)', () => {
  const message = read('schemas/notify/email-message.v1.schema.json')
  const flowRun = message.properties.relationships.properties.flowRun
  assert.ok(flowRun, 'the flowRun relationship')
  assert.ok(message.$defs.complete.properties.relationships.required.includes('flowRun'))
  ajv.addSchema(read('schemas/jsonapi/document.schema.json'))
  ajv.addSchema(read('schemas/notify/message-body.v1.schema.json'))
  ajv.addSchema(read('schemas/notify/message-template.v1.schema.json'))
  ajv.addSchema(message)
  const check = ajv.getSchema(message.$id)
  for (const example of message.examples) assert.ok(check(example), JSON.stringify(check.errors))
  const flowMail = message.examples.find((example) => example.attributes.source === 'flow')
  assert.equal(flowMail.relationships.flowRun.data.type, 'flow-runs')
  const api = parse(text('openapi/notify/email-messages.yaml'))
  const names = api.paths['/api/notify/email-messages'].get.parameters.map((parameter) => parameter.name)
  assert.ok(names.includes('filter[flowRun]'))
})

test('flow mail has its own hourly cap, which a tenant may only lower (C13)', () => {
  const settings = read(`${notify}/platform/setting-definitions.json`).records
  const cap = settings.find((setting) => setting.key === 'notify.flows.max-sends-per-hour')
  assert.ok(cap)
  assert.deepEqual(cap.schema, { type: 'integer', minimum: 0, maximum: 100000, 'x-kn-check': 'at-most-inherited' })
  assert.equal(cap.default, 1000)
  assert.deepEqual(cap.allowedScopes, ['platform', 'tier', 'tenant'])
  assert.equal(cap.exposure, 'admin')
})

test('the designer widgets are in the config keyword table (C15)', () => {
  const table = text('schemas/config/README.md')
  for (const word of ['`template-key`', '`template-variables`', '`x-kn-template-from`']) assert.ok(table.includes(word), word)
})
