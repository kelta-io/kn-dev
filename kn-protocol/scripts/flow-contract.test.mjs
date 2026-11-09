// Flow definitions and the automation catalogs (kn-dev spec p3/02): the language schema agrees
// with its corpus, every corpus code is a published `FLOW_*` code, and the catalog entry schemas
// accept what packages and tenants write and refuse the rest.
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
const language = read('schemas/flows/flow-definition.v1.schema.json')
const trigger = read('schemas/flows/flow-trigger.v1.schema.json')
const tools = read('schemas/catalogs/flow-tools.v1.schema.json')
const triggerTypes = read('schemas/catalogs/trigger-types.v1.schema.json')
const runTrigger = read('schemas/flows/flow-run-trigger.v1.schema.json')
const runError = read('schemas/flows/flow-run-error.v1.schema.json')
for (const schema of [subset, language, trigger, tools, triggerTypes, runTrigger, runError]) ajv.addSchema(schema)
const checkDefinition = ajv.getSchema(language.$id)
const checkTrigger = ajv.getSchema(trigger.$id)
const checkTool = ajv.getSchema(tools.$id)
const checkTriggerType = ajv.getSchema(triggerTypes.$id)
const checkRunTrigger = ajv.getSchema(runTrigger.$id)
const checkRunError = ajv.getSchema(runError.$id)
const corpus = read('schemas/flows/flow-corpus.v1.json')
const errors = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))

test('the corpus agrees with the language schema', () => {
  for (const item of corpus.cases) {
    assert.equal(checkDefinition(item.definition), item.schemaValid, `${item.name}: ${JSON.stringify(checkDefinition.errors)}`)
    if (!item.schemaValid) assert.ok(item.errors.length > 0, `${item.name}: a schema failure is an error`)
  }
})

test('every corpus code is a published 422 flow code with a pointer', () => {
  const codes = new Map(errors.codes.map((code) => [code.code, code]))
  for (const item of corpus.cases) {
    for (const error of item.errors) {
      const entry = codes.get(error.code)
      assert.ok(entry, `${item.name}: ${error.code}`)
      assert.equal(entry.status, 422, error.code)
      assert.equal(entry.source, 'pointer', error.code)
      assert.ok(error.pointer === '' || error.pointer.startsWith('/'), `${item.name}: ${error.pointer}`)
    }
  }
})

test('the corpus names every flow code a definition alone can cause', () => {
  const used = new Set(corpus.cases.flatMap((item) => item.errors.map((error) => error.code)))
  const definitionOnly = errors.codes
    .filter((code) => code.code.startsWith('FLOW_') && code.since === 'p3/02' && code.code !== 'FLOW_NOT_RUNNABLE')
    .map((code) => code.code)
  for (const code of definitionOnly) assert.ok(used.has(code), `no corpus case answers ${code}`)
})

test('the corpus context tools are catalog entries', () => {
  for (const tool of corpus.context.tools) assert.ok(checkTool(tool), `${tool.key}: ${JSON.stringify(checkTool.errors)}`)
})

test('the slice p3/02 constraint and meta keys are published', () => {
  const constraints = new Set(errors.constraints.map((constraint) => constraint.code))
  for (const code of ['runAsInactive', 'toolKeyReserved', 'toolSchemaFromFlow', 'flowInputSchemaMissing']) {
    assert.ok(constraints.has(code), code)
  }
  const meta = new Set(errors.meta.map((entry) => entry.key))
  for (const key of ['limit', 'setting', 'constraint']) assert.ok(meta.has(key), key)
})

test('a trigger names a type and may carry a config', () => {
  assert.ok(checkTrigger({ type: 'manual', config: {} }))
  assert.ok(checkTrigger({ type: 'manual' }))
  assert.ok(!checkTrigger({ type: 'Manual' }), 'keys are lower case')
  assert.ok(!checkTrigger({ type: 'manual', config: [] }), 'config is an object')
  assert.ok(!checkTrigger({ type: 'manual', flowType: 'AUTOLAUNCHED' }), 'flowType is gone')
})

test('the manual trigger type is a catalog entry', () => {
  const manual = {
    key: 'manual',
    displayName: 'Manual',
    description: 'Started by the launch API or a scheduled job.',
    configSchema: { type: 'object', additionalProperties: false, properties: {} },
    requiresRunAs: false,
    runState: { type: 'object', properties: { input: {}, trigger: { type: 'object' } } },
    since: 'p3/02',
  }
  assert.ok(checkTriggerType(manual), JSON.stringify(checkTriggerType.errors))
  assert.ok(!checkTriggerType({ ...manual, requiresRunAs: undefined }), 'requiresRunAs is required')
  assert.ok(!checkTriggerType({ ...manual, configSchema: { allOf: [] } }), 'configSchema is the p1/04 subset')
})

test('a subflow tool names a flow and takes its schemas from it', () => {
  const subflow = { key: 'tenant.notify-owner', displayName: 'Notify owner', kind: 'flow', flow: 'notify-owner' }
  assert.ok(checkTool(subflow), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...subflow, flow: undefined }), 'a flow tool names its flow')
  assert.ok(!checkTool({ ...subflow, inputSchema: { type: 'object' } }), 'its schemas are the flow’s')
  const core = { key: 'record.create', displayName: 'Create a record', kind: 'core', inputSchema: { type: 'object' }, outputSchema: { type: 'object' } }
  assert.ok(checkTool(core), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...core, outputSchema: undefined }), 'a core tool declares both schemas')
  assert.ok(!checkTool({ ...core, flow: 'x' }), 'only a flow tool names a flow')
  assert.ok(!checkTool({ ...core, retry: [{ maxRetries: 1 }] }), 'a default retrier names its errors')
})

// Flow runs (kn-dev spec p3/03).

test('a map item reads its context; itemSelector is gone', () => {
  const map = (each) => ({ startAt: 'Each', states: { Each: { type: 'map', iterator: { startAt: 'A', states: { A: { type: 'pass', end: true } } }, end: true, ...each } } })
  assert.ok(checkDefinition(map({ itemsPath: '$.input.items', itemContext: { 'tag.$': '$.input.tag' }, toleratedFailures: 1 })), JSON.stringify(checkDefinition.errors))
  assert.ok(!checkDefinition(map({ itemSelector: { 'item.$': '$' } })), 'itemSelector is replaced by itemContext')
  assert.ok(!checkDefinition(map({ toleratedFailures: -1 })), 'toleratedFailures is not negative')
})

test('a run names how it started and how it failed', () => {
  for (const type of ['launch', 'schedule', 'retry', 'subflow']) assert.ok(checkRunTrigger({ type }), type)
  assert.ok(checkRunTrigger({ type: 'item', index: 0 }))
  assert.ok(!checkRunTrigger({ type: 'manual' }), 'manual is a trigger type of a flow, not how a run started')
  assert.ok(checkRunError({ name: 'Flow.Failed', cause: 'Acc.Boom: it failed on purpose' }))
  assert.ok(checkRunError({ name: 'States.Timeout' }))
  assert.ok(!checkRunError({ name: 'States Timeout' }), 'a name is one token')
  assert.ok(!checkRunError({ name: 'X', cause: 'x'.repeat(1001) }), 'a cause is at most 1000 characters')
})

test('the slice p3/03 codes are published with their statuses', () => {
  const codes = new Map(errors.codes.map((code) => [code.code, code.status]))
  const expected = { FLOW_INACTIVE: 409, FLOW_RUN_FINAL: 409, FLOW_RUN_NOT_RETRYABLE: 409, FLOW_HAS_ACTIVE_RUNS: 409, RUN_AS_NOT_PERMITTED: 403 }
  for (const [code, status] of Object.entries(expected)) assert.equal(codes.get(code), status, code)
  assert.ok(errors.meta.some((entry) => entry.key === 'activeRuns'), 'meta.activeRuns')
})
