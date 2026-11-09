// The email step and the module tool port (kn-dev spec p3/10): kn-notify's `notify.email` catalog
// entry, the `flow-tools` `owner` member, the port's request and answers, flow mail on the email
// log, the flow mail cap and the designer's template widgets.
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
const port = read('schemas/internal/flow-tool-call.v1.schema.json')
const tool = read('schemas/flows/tools/notify.email.v1.schema.json')
const runError = read('schemas/flows/flow-run-error.v1.schema.json')
for (const schema of [subset, language, catalog, port, runError]) ajv.addSchema(schema)
const checkTool = ajv.getSchema(catalog.$id)
const checkSubset = ajv.getSchema(`${subset.$id}#/$defs/schema`) ?? ajv.compile({ $ref: subset.$id })
const request = ajv.getSchema(`${port.$id}#/$defs/request`)
const answer = ajv.getSchema(`${port.$id}#/$defs/answer`)
const input = ajv.compile(tool.$defs.input)
const output = ajv.compile(tool.$defs.output)
const notify = 'packages/system-modules/kn-notify'
const errors = parse(text('errors.yaml'))

const entry = () => read(`${notify}/records/flow-tools.json`).records.find((record) => record.key === 'notify.email')

test("kn-notify's package has one flow tool, notify.email, a port it owns (C1, C2)", () => {
  const { collection, records } = read(`${notify}/records/flow-tools.json`)
  assert.equal(collection, 'flow-tools')
  assert.deepEqual(records.map((record) => record.key), ['notify.email'])
  const email = entry()
  assert.ok(checkTool(email), JSON.stringify(checkTool.errors))
  assert.equal(email.kind, 'port')
  assert.equal(email.owner, 'module:kn-notify')
  assert.equal(email.category, 'messaging')
  assert.equal(email.triggerTypes, undefined, 'usable from every trigger type')
  assert.deepEqual(email.inputSchema, tool.$defs.input, 'the entry carries the tool schema file')
  assert.deepEqual(email.outputSchema, tool.$defs.output)
  assert.deepEqual(email.errors, ['Notify.UnknownTemplate', 'Notify.Invalid', 'Notify.LimitExceeded', 'Port.Unavailable'])
  assert.deepEqual([email.timeoutSeconds, email.maxTimeoutSeconds, email.idempotent], [10, 30, true])
  assert.deepEqual(email.retry, [{ errorEquals: ['Port.Unavailable', 'States.Timeout'], maxRetries: 2 }])
})

test('the tool schemas are in the p1/04 subset and take exactly the five members (C1)', () => {
  for (const part of ['input', 'output']) assert.ok(checkSubset(tool.$defs[part]), `${part}: ${JSON.stringify(checkSubset.errors)}`)
  assert.deepEqual([...tool.$defs.input.required].sort(), ['templateKey', 'to'])
  assert.deepEqual(Object.keys(tool.$defs.input.properties).sort(), ['locale', 'record', 'templateKey', 'to', 'variables'])
  const good = { to: 'ada@example.com', templateKey: 'case.opened' }
  assert.ok(input(good), JSON.stringify(input.errors))
  assert.ok(input({ ...good, locale: 'de-CH', variables: { number: 'C-1' }, record: { type: 'acc_cases', id: '019a4b2c-3d4e-7f50-8a61-000000001005' } }))
  assert.ok(input({ ...good, record: null }), 'null links no record')
  assert.ok(!input({ ...good, to: 'Ada <ada@example.com>' }), 'one addr-spec')
  assert.ok(!input({ ...good, templateKey: 'Case.Opened' }), "spec p2/07's key grammar")
  assert.ok(!input({ ...good, record: { type: 'cases', id: 'not-a-uuid' } }), 'a record id is a UUID')
  assert.ok(!input({ ...good, subject: 'inline' }), 'no inline subject or body (C4)')
  assert.equal(tool.$defs.input.properties.templateKey['x-kn-widget'], 'template-key')
  assert.equal(tool.$defs.input.properties.variables['x-kn-widget'], 'template-variables')
  assert.equal(tool.$defs.input.properties.variables['x-kn-template-from'], 'templateKey')
  assert.ok(output({ id: '019a4b2c-3d4e-7f50-8a61-000000001006', status: 'QUEUED', locale: 'en' }))
  assert.ok(!output({ id: 'x', status: 'SUPPRESSED', locale: 'en' }), 'no suppression in Phase 3')
})

test('owner is core for a core tool, module:<id> for a port and absent on a flow row (C2)', () => {
  const core = { key: 'record.create', displayName: 'Create', kind: 'core', owner: 'core', inputSchema: { type: 'object' }, outputSchema: { type: 'object' } }
  assert.ok(checkTool(core), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...core, owner: undefined }), 'a core tool names its owner')
  assert.ok(!checkTool({ ...core, owner: 'module:kn-notify' }), 'a core tool is core’s')
  const portTool = { ...core, key: 'notify.email', kind: 'port', owner: 'module:kn-notify' }
  assert.ok(checkTool(portTool), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...portTool, owner: undefined }), 'a port names its module')
  assert.ok(!checkTool({ ...portTool, owner: 'core' }), 'a port is a module’s')
  const subflow = { key: 'tenant.notify-owner', displayName: 'Notify owner', kind: 'flow', flow: 'notify-owner' }
  assert.ok(checkTool(subflow), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...subflow, owner: 'core' }), 'a tenant subflow row has no owner')
  const constraints = new Set(errors.constraints.map((constraint) => constraint.code))
  for (const code of ['toolOwnerInvalid', 'templateUnknown', 'secretVariable', 'undeclaredVariable']) assert.ok(constraints.has(code), code)
})

test('the port request names the call, the run, the actor and the record (C2, C3)', () => {
  const [example, outputExample, errorExample] = port.examples
  assert.ok(request(example), JSON.stringify(request.errors))
  assert.ok(answer(outputExample), JSON.stringify(answer.errors))
  assert.ok(answer(errorExample), JSON.stringify(answer.errors))
  assert.deepEqual([...port.$defs.request.required].sort(), ['actor', 'callId', 'flowId', 'parameters', 'record', 'runId', 'tenantId', 'timeoutMs', 'tool'])
  assert.ok(request({ ...example, actor: null, record: null }), 'a run without an actor or a record')
  assert.ok(!request({ ...example, stepId: example.callId }), 'the call id, not the step id')
  assert.ok(!request({ ...example, timeoutMs: 0 }), 'a deadline is positive')
  assert.ok(!answer({ output: {}, error: { name: 'Notify.Invalid' } }), 'an output or an error, not both')
  assert.ok(!answer({ error: { name: 'Notify.Invalid', cause: 'x', value: 'secret' } }), 'an error holds no value')
  assert.ok(entry().errors.includes('Port.Unavailable'), 'every port lists Port.Unavailable')
  assert.match(runError.description, /`Port\.Unavailable`/)
})

test('the module serves the port on its internal listener', () => {
  const spec = parse(text('openapi/internal/notify.yaml'))
  const operation = spec.paths['/internal/flow-tools/calls'].post
  assert.deepEqual(operation.security, [{ internalToken: [] }])
  assert.deepEqual(Object.keys(operation.responses).sort(), ['200', '400', '401', '404', '503'])
  assert.match(operation.requestBody.content['application/json'].schema.$ref, /flow-tool-call\.v1\.schema\.json#\/\$defs\/request$/)
})

test('flow mail names its run on the log and filters by it (C12)', () => {
  const message = read('schemas/notify/email-message.v1.schema.json')
  const flowRun = message.properties.relationships.properties.flowRun
  assert.ok(flowRun, 'the flowRun relationship')
  assert.ok(message.$defs.complete.properties.relationships.required.includes('flowRun'))
  ajv.addSchema(read('schemas/jsonapi/document.schema.json'))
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
